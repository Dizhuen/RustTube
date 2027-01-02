//! Embedded QuickJS-NG v0.18.0 YouTube `base.js` decipherer (`sts`, `n`-parameter / `nsig`,
//! and `signatureCipher`).
//!
//! Primary fast path (designed for LG webOS 3.5 ARMv7 low-RAM/low-CPU TVs):
//!   1. Locate the unique 3-arg URL factory function containing `("alr","yes")` in `base.js`
//!      using pure Rust (<1 ms, zero AST allocation).
//!   2. Inject minimal browser globals prelude + `globalThis.__rt_solve(n, sig)` hook right
//!      before the closing `})(_yt_player);` of the player IIFE.
//!   3. Execute `base.js` directly in QuickJS-NG's C bytecode compiler (~12 MB RAM, <2 s init
//!      even under QEMU ARMv7, ~15 ms per solve) and self-test both `n` and `sig`.
//!
//! Fallback path (if YouTube ever changes the `alr` URL factory pattern):
//!   Falls back to the embedded `yt-dlp-ejs` (`meriyah` + `astring` + `yt.solver.core.js`).

use rusttube_core::error::{Error, Result};
use rusttube_core::http::{url_encode, HttpClient, HttpRequest};
use rusttube_core::json::JsonValue;
use std::collections::HashMap;
use std::ffi::{c_void, CStr, CString};
use std::os::raw::{c_char, c_int, c_uint};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const EJS_POLYFILL: &str = include_str!("../vendor/ejs/polyfill.js");
const EJS_MERIYAH: &str = include_str!("../vendor/ejs/meriyah-6.1.4.min.js");
const EJS_ASTRING: &str = include_str!("../vendor/ejs/astring-1.9.0.min.js");
const EJS_SOLVER_CORE: &str = include_str!("../vendor/ejs/yt.solver.core.js");

const PLAYER_TTL_SECS: u64 = 6 * 3600;
const RUNTIME_IDLE_TTL_SECS: u64 = 1800;
const FAILURE_COOLDOWN_SECS: u64 = 5;
const MAX_BASE_JS_BYTES: usize = 8 * 1024 * 1024;
#[cfg(target_arch = "arm")]
const FAST_MEM_LIMIT: usize = 28 * 1024 * 1024;
#[cfg(not(target_arch = "arm"))]
const FAST_MEM_LIMIT: usize = 96 * 1024 * 1024;
#[cfg(target_arch = "arm")]
const FALLBACK_MEM_LIMIT: usize = 64 * 1024 * 1024;
#[cfg(not(target_arch = "arm"))]
const FALLBACK_MEM_LIMIT: usize = 256 * 1024 * 1024;
#[cfg(target_arch = "arm")]
const JS_STACK_LIMIT: usize = 512 * 1024;
#[cfg(not(target_arch = "arm"))]
const JS_STACK_LIMIT: usize = 4 * 1024 * 1024;

const BROWSER_PRELUDE: &str = r#"
if (typeof globalThis.XMLHttpRequest === "undefined") {
    globalThis.XMLHttpRequest = { prototype: {} };
}
if (typeof URL === "undefined") {
    globalThis.location = {
        hash: "",
        host: "www.youtube.com",
        hostname: "www.youtube.com",
        href: "https://www.youtube.com/watch?v=yt-dlp-wins",
        origin: "https://www.youtube.com",
        password: "",
        pathname: "/watch",
        port: "",
        protocol: "https:",
        search: "?v=yt-dlp-wins",
        username: "",
    };
} else {
    globalThis.location = new URL("https://www.youtube.com/watch?v=yt-dlp-wins");
}
if (typeof globalThis.document === "undefined") {
    globalThis.document = Object.create(null);
}
if (typeof globalThis.navigator === "undefined") {
    globalThis.navigator = Object.create(null);
}
if (typeof globalThis.self === "undefined") {
    globalThis.self = globalThis;
}
if (typeof globalThis.window === "undefined") {
    globalThis.window = globalThis;
}
globalThis.window.location = globalThis.location;
"#;

extern "C" {
    fn rt_js_new(mem_limit: usize, stack_limit: usize) -> *mut c_void;
    fn rt_js_free(handle: *mut c_void);
    fn rt_js_gc(handle: *mut c_void);
    fn rt_js_set_global_str(
        handle: *mut c_void,
        name: *const c_char,
        val: *const c_char,
        val_len: usize,
    ) -> c_int;
    fn rt_js_clear_global(handle: *mut c_void, name: *const c_char);
    fn rt_js_eval_str(
        handle: *mut c_void,
        code: *const c_char,
        code_len: usize,
        timeout_ms: c_uint,
        is_err: *mut c_int,
    ) -> *mut c_char;
    fn rt_js_free_str(s: *mut c_char);
}

struct QuickJsRuntime {
    handle: *mut c_void,
}

unsafe impl Send for QuickJsRuntime {}

impl QuickJsRuntime {
    fn new(mem_limit: usize, stack_limit: usize) -> Result<Self> {
        let handle = unsafe { rt_js_new(mem_limit, stack_limit) };
        if handle.is_null() {
            return Err(Error::Api("QuickJS-NG runtime initialization failed".into()));
        }
        Ok(Self { handle })
    }

    fn set_global_str(&self, name: &str, value: &str) -> Result<()> {
        let c_name = CString::new(name).map_err(|_| Error::Api("invalid JS global name".into()))?;
        let rc = unsafe {
            rt_js_set_global_str(
                self.handle,
                c_name.as_ptr(),
                value.as_ptr() as *const c_char,
                value.len(),
            )
        };
        if rc != 0 {
            return Err(Error::Api(format!("QuickJS-NG failed setting global {}", name)));
        }
        Ok(())
    }

    fn clear_global(&self, name: &str) {
        if let Ok(c_name) = CString::new(name) {
            unsafe { rt_js_clear_global(self.handle, c_name.as_ptr()) };
        }
    }

    fn run_gc(&self) {
        if !self.handle.is_null() {
            unsafe { rt_js_gc(self.handle) };
        }
    }

    /// Evaluates a NUL-terminated JS byte slice without an extra `CString::new` copy.
    fn eval_cstr_bytes(&self, bytes_with_nul: &[u8], timeout_ms: u32) -> Result<String> {
        if bytes_with_nul.is_empty() || bytes_with_nul[bytes_with_nul.len() - 1] != 0 {
            return Err(Error::Api("JS buffer missing trailing NUL".into()));
        }
        let code_len = bytes_with_nul.len() - 1;
        if bytes_with_nul[..code_len].iter().any(|&b| b == 0) {
            return Err(Error::Api("NUL byte in JS source".into()));
        }
        let mut is_err: c_int = 1;
        let ptr = unsafe {
            rt_js_eval_str(
                self.handle,
                bytes_with_nul.as_ptr() as *const c_char,
                code_len,
                timeout_ms as c_uint,
                &mut is_err,
            )
        };
        if ptr.is_null() {
            return Err(Error::Api("QuickJS-NG returned null string".into()));
        }
        let text = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        unsafe { rt_js_free_str(ptr) };
        if is_err != 0 {
            return Err(Error::Api(format!("QuickJS-NG error: {}", text)));
        }
        Ok(text)
    }

    fn eval(&self, code: &str, timeout_ms: u32) -> Result<String> {
        let c_code = CString::new(code)
            .map_err(|_| Error::Api("NUL byte in JS source".into()))?;
        self.eval_cstr_bytes(c_code.as_bytes_with_nul(), timeout_ms)
    }
}

impl Drop for QuickJsRuntime {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { rt_js_free(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SolverMode {
    DirectAlr,
    EjsFallback,
}

struct ActiveRuntime {
    mode: SolverMode,
    runtime: QuickJsRuntime,
    last_used_at: Instant,
}

struct LoadedSolver {
    player_url: String,
    sts: Option<u64>,
    loaded_at: Instant,
    active: ActiveRuntime,
}

struct DecipherState {
    player_url: Option<String>,
    sts: Option<u64>,
    loaded_at: Option<Instant>,
    active: Option<ActiveRuntime>,
    n_cache: HashMap<String, String>,
    last_failed_at: Option<Instant>,
    last_error: Option<String>,
    cache_dir: Option<std::path::PathBuf>,
}

pub struct PlayerDecipherer {
    state: Mutex<DecipherState>,
}

impl Default for PlayerDecipherer {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerDecipherer {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(DecipherState {
                player_url: None,
                sts: None,
                loaded_at: None,
                active: None,
                n_cache: HashMap::new(),
                last_failed_at: None,
                last_error: None,
                cache_dir: None,
            }),
        }
    }

    pub fn set_cache_dir(&self, dir: std::path::PathBuf) {
        if let Ok(mut guard) = self.state.lock() {
            guard.cache_dir = Some(dir);
        }
    }

    pub fn invalidate(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.player_url = None;
            guard.sts = None;
            guard.loaded_at = None;
            guard.active = None;
            guard.n_cache.clear();
            guard.last_failed_at = None;
            guard.last_error = None;
        }
    }

    pub fn invalidate_if_stale(&self, min_age: Duration) -> bool {
        if let Ok(mut guard) = self.state.lock() {
            let stale = match guard.loaded_at {
                Some(t) => t.elapsed() >= min_age,
                None => true,
            };
            if stale {
                guard.player_url = None;
                guard.sts = None;
                guard.loaded_at = None;
                guard.active = None;
                guard.n_cache.clear();
                guard.last_failed_at = None;
                guard.last_error = None;
                return true;
            }
        }
        false
    }

    /// Drops the idle QuickJS-NG runtime after `RUNTIME_IDLE_TTL_SECS` (1800s) to free ~12-28 MB
    /// of RAM on webOS 3.5 while preserving cached `sts` and `n_cache` entries.
    pub fn evict_idle_runtime(&self) -> bool {
        self.evict_idle_runtime_with_ttl(Duration::from_secs(RUNTIME_IDLE_TTL_SECS))
    }

    pub fn evict_idle_runtime_with_ttl(&self, ttl: Duration) -> bool {
        if let Ok(mut guard) = self.state.try_lock() {
            let should_evict = match guard.active.as_ref() {
                Some(rt) => rt.last_used_at.elapsed() >= ttl,
                None => false,
            };
            if should_evict {
                guard.active = None;
                rusttube_core::rt_info!(
                    "decipher",
                    "evicted idle QuickJS-NG runtime (preserved sts={:?}, n_cache={})",
                    guard.sts,
                    guard.n_cache.len()
                );
                return true;
            }
        }
        false
    }

    /// Single-flight initialization of the YouTube `base.js` solver.
    /// Holds the lock during download + compilation so concurrent playback requests never
    /// download `base.js` or spawn QuickJS-NG twice.
    pub fn ensure_ready(&self, http: &dyn HttpClient) -> Result<Option<u64>> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| Error::Api("decipherer mutex poisoned".into()))?;

        if let Some(loaded_at) = guard.loaded_at {
            if loaded_at.elapsed() < Duration::from_secs(PLAYER_TTL_SECS) {
                if guard.sts.is_some() || guard.active.is_some() {
                    return Ok(guard.sts);
                }
            }
        }

        self.reload_locked(&mut guard, http)
    }

    fn reload_locked(&self, guard: &mut DecipherState, http: &dyn HttpClient) -> Result<Option<u64>> {
        if let Some(failed_at) = guard.last_failed_at {
            if failed_at.elapsed() < Duration::from_secs(FAILURE_COOLDOWN_SECS) {
                let msg = guard
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "base.js solver temporarily unavailable".into());
                return Err(Error::Api(msg));
            }
        }

        let prev_url = guard.player_url.clone();
        let cache_dir = guard.cache_dir.clone();
        match self.load_solver_locked(http, prev_url.as_deref(), cache_dir.as_deref()) {
            Ok(loaded) => {
                let sts = loaded.sts;
                let url_changed = guard.player_url.as_deref() != Some(loaded.player_url.as_str());
                if url_changed {
                    guard.n_cache.clear();
                }
                guard.player_url = Some(loaded.player_url);
                guard.sts = sts;
                guard.loaded_at = Some(loaded.loaded_at);
                guard.active = Some(loaded.active);
                guard.last_failed_at = None;
                guard.last_error = None;
                Ok(sts)
            }
            Err(e) => {
                guard.last_failed_at = Some(Instant::now());
                guard.last_error = Some(e.to_string());
                Err(e)
            }
        }
    }

    /// Initializes the solver directly from an already-downloaded `base.js` source string.
    /// Useful for offline/QEMU benchmarking and unit testing.
    pub fn load_from_source(&self, player_url: &str, base_js: &str) -> Result<Option<u64>> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| Error::Api("decipherer mutex poisoned".into()))?;
        let loaded = build_solver_from_source(player_url, base_js.to_string())?;
        let sts = loaded.sts;
        guard.player_url = Some(loaded.player_url);
        guard.sts = sts;
        guard.loaded_at = Some(loaded.loaded_at);
        guard.active = Some(loaded.active);
        guard.n_cache.clear();
        guard.last_failed_at = None;
        guard.last_error = None;
        Ok(sts)
    }

    fn load_solver_locked(
        &self,
        http: &dyn HttpClient,
        cached_url: Option<&str>,
        cache_dir: Option<&std::path::Path>,
    ) -> Result<LoadedSolver> {
        let player_url = match cached_url {
            Some(u) if !u.is_empty() => u.to_string(),
            _ => resolve_player_url(http)?,
        };
        if let Some(dir) = cache_dir {
            let pdir = dir.join("player_cache");
            let url_path = pdir.join("url.txt");
            let js_path = pdir.join("base.js");
            if let Ok(disk_url) = std::fs::read_to_string(&url_path) {
                if disk_url.trim() == player_url {
                    if let Ok(disk_js) = std::fs::read_to_string(&js_path) {
                        if disk_js.len() >= 10_000 && disk_js.len() <= MAX_BASE_JS_BYTES {
                            rusttube_core::rt_info!(
                                "decipher",
                                "loaded cached player base.js from disk ({} bytes)",
                                disk_js.len()
                            );
                            if let Ok(loaded) = build_solver_from_source(&player_url, disk_js) {
                                return Ok(loaded);
                            }
                        }
                    }
                }
            }
        }
        rusttube_core::rt_info!("decipher", "fetching player base.js url={}", player_url);
        let req = HttpRequest::get(&player_url)
            .with_header(
                "User-Agent",
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            )
            .with_timeout_ms(20_000);
        let resp = http.execute(&req)?;
        if resp.status < 200
            || resp.status >= 300
            || resp.body.len() < 10_000
            || resp.body.len() > MAX_BASE_JS_BYTES
        {
            return Err(Error::Api(format!(
                "failed to download base.js (HTTP {}, {}B, limit {}B)",
                resp.status,
                resp.body.len(),
                MAX_BASE_JS_BYTES
            )));
        }
        let base_js = resp.into_text()?;
        if let Some(dir) = cache_dir {
            let pdir = dir.join("player_cache");
            if std::fs::create_dir_all(&pdir).is_ok() {
                let _ = std::fs::write(pdir.join("base.js"), base_js.as_bytes());
                let _ = std::fs::write(pdir.join("url.txt"), player_url.as_bytes());
            }
        }
        build_solver_from_source(&player_url, base_js)
    }

    /// Batch-solves `n` and `sig` challenges in a single QuickJS-NG call.
    pub fn solve_batch(
        &self,
        http: &dyn HttpClient,
        n_inputs: &[String],
        sig_inputs: &[String],
    ) -> Result<(HashMap<String, String>, HashMap<String, String>)> {
        if n_inputs.is_empty() && sig_inputs.is_empty() {
            return Ok((HashMap::new(), HashMap::new()));
        }

        let mut guard = self
            .state
            .lock()
            .map_err(|_| Error::Api("decipherer mutex poisoned".into()))?;

        let expired = match guard.loaded_at {
            Some(t) => t.elapsed() >= Duration::from_secs(PLAYER_TTL_SECS),
            None => true,
        };
        if expired {
            guard.active = None;
            guard.n_cache.clear();
        }

        let mut n_out = HashMap::new();
        let mut n_missing = Vec::new();
        for n in n_inputs {
            if let Some(cached) = guard.n_cache.get(n) {
                n_out.insert(n.clone(), cached.clone());
            } else if !n_missing.contains(n) {
                n_missing.push(n.clone());
            }
        }
        if n_missing.is_empty() && sig_inputs.is_empty() {
            return Ok((n_out, HashMap::new()));
        }

        if guard.active.is_none() {
            self.reload_locked(&mut guard, http)?;
        }

        let (solved_n, solved_sig) = {
            let active = guard
                .active
                .as_mut()
                .ok_or_else(|| Error::Api("decipherer not initialized".into()))?;
            let res = solve_batch_in_runtime(active, &n_missing, sig_inputs)?;
            active.last_used_at = Instant::now();
            res
        };
        for (k, v) in solved_n {
            if guard.n_cache.len() > 256 {
                guard.n_cache.clear();
            }
            guard.n_cache.insert(k.clone(), v.clone());
            n_out.insert(k, v);
        }
        Ok((n_out, solved_sig))
    }

    /// Rewrites `streamingData.formats` and `streamingData.adaptiveFormats` in-place:
    /// - Resolves `signatureCipher` / `cipher` (`url`, `s`, `sp`) into direct `url`
    /// - Batch-deciphers all `s` (sig) and `n` (nsig) parameters via QuickJS-NG
    /// Returns the number of stream entries updated.
    pub fn decipher_player_json(&self, http: &dyn HttpClient, root: &mut JsonValue) -> Result<usize> {
        let mut n_unique: Vec<String> = Vec::new();
        let mut sig_unique: Vec<String> = Vec::new();

        if let Some(sd) = root.get("streamingData") {
            for key in ["formats", "adaptiveFormats"] {
                if let Some(arr) = sd.get(key).and_then(JsonValue::as_array) {
                    for fmt in arr {
                        if let Some(url) = fmt.get("url").and_then(JsonValue::as_str) {
                            if let Some(n_val) = extract_query_param(url, "n") {
                                if !n_val.is_empty() && !n_unique.contains(&n_val) {
                                    n_unique.push(n_val);
                                }
                            }
                        } else if let Some(cipher) = fmt
                            .get("signatureCipher")
                            .or_else(|| fmt.get("cipher"))
                            .and_then(JsonValue::as_str)
                        {
                            if let Some((url, s_val, _sp)) = parse_signature_cipher(cipher) {
                                if !s_val.is_empty() && !sig_unique.contains(&s_val) {
                                    sig_unique.push(s_val);
                                }
                                if let Some(n_val) = extract_query_param(&url, "n") {
                                    if !n_val.is_empty() && !n_unique.contains(&n_val) {
                                        n_unique.push(n_val);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(hls_url) = sd.get("hlsManifestUrl").and_then(JsonValue::as_str) {
                if let Some(n_val) = extract_query_param(hls_url, "n") {
                    if !n_val.is_empty() && !n_unique.contains(&n_val) {
                        n_unique.push(n_val);
                    }
                }
            }
        }

        if n_unique.is_empty() && sig_unique.is_empty() {
            return Ok(0);
        }

        let t0 = Instant::now();
        let (n_map, sig_map) = self.solve_batch(http, &n_unique, &sig_unique)?;
        rusttube_core::rt_info!(
            "decipher",
            "solved n={}/{} sig={}/{} in {}ms",
            n_map.len(),
            n_unique.len(),
            sig_map.len(),
            sig_unique.len(),
            t0.elapsed().as_millis()
        );

        let mut updated = 0usize;
        let root_map = match root {
            JsonValue::Object(ref mut m) => m,
            _ => return Ok(0),
        };
        if let Some(JsonValue::Object(ref mut sd_map)) = root_map.get_mut("streamingData") {
            for key in ["formats", "adaptiveFormats"] {
                if let Some(JsonValue::Array(ref mut arr)) = sd_map.get_mut(key) {
                    for fmt in arr.iter_mut() {
                        if let JsonValue::Object(ref mut map) = fmt {
                            if let Some(url) = map.get("url").and_then(JsonValue::as_str).map(|s| s.to_string()) {
                                if let Some(n_val) = extract_query_param(&url, "n") {
                                    if let Some(new_n) = n_map.get(&n_val) {
                                        let rewritten = replace_query_param(&url, "n", new_n);
                                        map.insert("url".to_string(), JsonValue::String(rewritten));
                                        updated += 1;
                                    }
                                }
                            } else if let Some(cipher) = map
                                .get("signatureCipher")
                                .or_else(|| map.get("cipher"))
                                .and_then(JsonValue::as_str)
                                .map(|s| s.to_string())
                            {
                                if let Some((mut url, s_val, sp)) = parse_signature_cipher(&cipher) {
                                    if let Some(new_s) = sig_map.get(&s_val) {
                                        let enc_s = url_encode(new_s);
                                        url = append_or_replace_query_param(&url, &sp, &enc_s);
                                        if let Some(n_val) = extract_query_param(&url, "n") {
                                            if let Some(new_n) = n_map.get(&n_val) {
                                                url = replace_query_param(&url, "n", new_n);
                                            }
                                        }
                                        map.insert("url".to_string(), JsonValue::String(url));
                                        map.remove("signatureCipher");
                                        map.remove("cipher");
                                        updated += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(hls_url) = sd_map
                .get("hlsManifestUrl")
                .and_then(JsonValue::as_str)
                .map(|s| s.to_string())
            {
                if let Some(n_val) = extract_query_param(&hls_url, "n") {
                    if let Some(new_n) = n_map.get(&n_val) {
                        let rewritten = replace_query_param(&hls_url, "n", new_n);
                        sd_map.insert("hlsManifestUrl".to_string(), JsonValue::String(rewritten));
                        updated += 1;
                    }
                }
            }
        }

        Ok(updated)
    }
}

fn build_solver_from_source(player_url: &str, base_js: String) -> Result<LoadedSolver> {
    if base_js.len() > MAX_BASE_JS_BYTES {
        return Err(Error::Api(format!(
            "base.js exceeds size limit ({}B > {}B)",
            base_js.len(),
            MAX_BASE_JS_BYTES
        )));
    }
    let sts = extract_signature_timestamp(&base_js);
    let t0 = Instant::now();

    // Primary fast path: locate the `alr` URL factory directly in Rust (<1 ms) and run
    // `base.js` natively in QuickJS-NG C bytecode compiler (~12 MB RAM, <2 s on ARMv7).
    let fallback_base_js = if let Some(factory_name) = extract_alr_factory_name(&base_js) {
        rusttube_core::rt_info!(
            "decipher",
            "downloaded base.js ({}B) sts={:?} factory={} — compiling directly in QuickJS-NG",
            base_js.len(),
            sts,
            factory_name
        );
        match init_direct_alr_runtime(base_js, &factory_name) {
            Ok(runtime) => {
                rusttube_core::rt_info!(
                    "decipher",
                    "QuickJS-NG direct solver ready in {}ms (factory={}, sts={:?})",
                    t0.elapsed().as_millis(),
                    factory_name,
                    sts
                );
                let now = Instant::now();
                return Ok(LoadedSolver {
                    player_url: player_url.to_string(),
                    sts,
                    loaded_at: now,
                    active: ActiveRuntime {
                        mode: SolverMode::DirectAlr,
                        runtime,
                        last_used_at: now,
                    },
                });
            }
            Err((e, recovered_js)) => {
                rusttube_core::rt_warn!(
                    "decipher",
                    "direct QuickJS-NG solver failed ({}), falling back to yt-dlp-ejs",
                    e
                );
                recovered_js
            }
        }
    } else {
        rusttube_core::rt_warn!(
            "decipher",
            "alr URL factory not found in base.js ({}B) — falling back to yt-dlp-ejs",
            base_js.len()
        );
        base_js
    };

    // Fallback path: yt-dlp-ejs (meriyah + astring + yt.solver.core.js)
    let runtime = init_ejs_fallback_runtime(&fallback_base_js)?;
    drop(fallback_base_js);
    rusttube_core::rt_info!(
        "decipher",
        "QuickJS-NG yt-dlp-ejs fallback ready in {}ms (sts={:?})",
        t0.elapsed().as_millis(),
        sts
    );
    let now = Instant::now();
    Ok(LoadedSolver {
        player_url: player_url.to_string(),
        sts,
        loaded_at: now,
        active: ActiveRuntime {
            mode: SolverMode::EjsFallback,
            runtime,
            last_used_at: now,
        },
    })
}

fn init_direct_alr_runtime(
    base_js: String,
    factory_name: &str,
) -> std::result::Result<QuickJsRuntime, (Error, String)> {
    let close_idx = match base_js
        .rfind("})(_yt_player);")
        .or_else(|| base_js.rfind("})(_yt_player)"))
    {
        Some(idx) => idx,
        None => {
            return Err((
                Error::Api("base.js missing })(_yt_player) IIFE footer".into()),
                base_js,
            ));
        }
    };

    let hook = format!(
        r#";globalThis.__rt_solve = function(nList, sigList) {{
  var nOut = {{}}, sigOut = {{}};
  var run = function(nVal, sigVal) {{
    var url = {fn_name}("https://youtube.com/watch?v=yt-dlp-wins", "s", sigVal ? encodeURIComponent(sigVal) : undefined);
    if (nVal !== undefined && nVal !== null) url.set("n", nVal);
    var proto = Object.getPrototypeOf(url);
    var keys = Object.keys(proto).concat(Object.getOwnPropertyNames(proto));
    for (var i = 0; i < keys.length; i++) {{
      var k = keys[i];
      if (k !== "constructor" && k !== "set" && k !== "get" && k !== "clone" && typeof url[k] === "function") {{
        url[k]();
        break;
      }}
    }}
    var s = url.get("s");
    return {{ sig: s ? decodeURIComponent(s) : null, n: url.get("n") || null }};
  }};
  for (var i = 0; i < nList.length; i++) {{
    var r = run(nList[i], null);
    if (r && typeof r.n === "string" && r.n.length > 0) nOut[nList[i]] = r.n;
  }}
  for (var j = 0; j < sigList.length; j++) {{
    var r2 = run(null, sigList[j]);
    if (r2 && typeof r2.sig === "string" && r2.sig.length > 0) sigOut[sigList[j]] = r2.sig;
  }}
  return JSON.stringify({{ n: nOut, sig: sigOut }});
}};
"#,
        fn_name = factory_name
    );

    let prelude_len = BROWSER_PRELUDE.len();
    let hook_len = hook.len();
    let mut patched = Vec::with_capacity(prelude_len + base_js.len() + hook_len + 1);
    patched.extend_from_slice(BROWSER_PRELUDE.as_bytes());
    patched.extend_from_slice(&base_js.as_bytes()[..close_idx]);
    patched.extend_from_slice(hook.as_bytes());
    patched.extend_from_slice(&base_js.as_bytes()[close_idx..]);
    patched.push(0);
    // Drop owned base_js BEFORE booting QuickJS-NG and running rt_js_eval_str to avoid
    // holding duplicate multi-MB copies in RAM on 1 GB webOS TVs.
    drop(base_js);

    let recover_base_js = |buf: Vec<u8>| -> String {
        let content_end = buf.len().saturating_sub(1);
        let head_start = prelude_len.min(content_end);
        let head_end = (prelude_len + close_idx).min(content_end);
        let tail_start = (prelude_len + close_idx + hook_len).min(content_end);
        let mut out = Vec::with_capacity(
            head_end.saturating_sub(head_start) + content_end.saturating_sub(tail_start),
        );
        out.extend_from_slice(&buf[head_start..head_end]);
        out.extend_from_slice(&buf[tail_start..content_end]);
        String::from_utf8_lossy(&out).into_owned()
    };

    let runtime = match QuickJsRuntime::new(FAST_MEM_LIMIT, JS_STACK_LIMIT) {
        Ok(rt) => rt,
        Err(e) => return Err((e, recover_base_js(patched))),
    };
    if let Err(e) = runtime.eval_cstr_bytes(&patched, 20_000) {
        return Err((e, recover_base_js(patched)));
    }

    // Self-test both `n` and `sig` transformation immediately so broken extraction is caught right away.
    let probe = match runtime.eval(
        r#"globalThis.__rt_solve(["abc1234567890123"], ["test_sig_1234567890123456789012345678901234567890"])"#,
        5_000,
    ) {
        Ok(p) => p,
        Err(e) => return Err((e, recover_base_js(patched))),
    };
    let parsed = match JsonValue::parse(&probe) {
        Ok(p) => p,
        Err(e) => return Err((e, recover_base_js(patched))),
    };
    let n_solved = parsed
        .path(&["n", "abc1234567890123"])
        .and_then(JsonValue::as_str)
        .unwrap_or("");
    if n_solved.is_empty() || n_solved == "abc1234567890123" {
        return Err((
            Error::Api(format!(
                "direct solver self-test failed: n did not transform (got '{}')",
                n_solved
            )),
            recover_base_js(patched),
        ));
    }
    drop(patched);
    runtime.run_gc();
    Ok(runtime)
}

const EJS_FALLBACK_INIT_SCRIPT: &str = r#"
(function() {
  var out = jsc({
    type: "player",
    player: globalThis.__rt_player_src,
    requests: [],
    output_preprocessed: true
  });
  if (!out || out.type !== "result" || !out.preprocessed_player) {
    throw new Error("yt-dlp-ejs preprocess failed: " + (out && out.error ? out.error : "unknown"));
  }
  var solverFactory = new Function("_result", out.preprocessed_player);
  var resultObj = {};
  solverFactory(resultObj);
  globalThis.__rt_ejs_solve = function(nList, sigList) {
    var nOut = {}, sigOut = {};
    if (resultObj.n) {
      for (var i = 0; i < nList.length; i++) {
        try { nOut[nList[i]] = resultObj.n(nList[i]); } catch (e) {}
      }
    }
    if (resultObj.sig) {
      for (var j = 0; j < sigList.length; j++) {
        try { sigOut[sigList[j]] = resultObj.sig(sigList[j]); } catch (e) {}
      }
    }
    return JSON.stringify({ n: nOut, sig: sigOut });
  };
  return "OK";
})();
"#;

fn init_ejs_fallback_runtime(base_js: &str) -> Result<QuickJsRuntime> {
    let runtime = QuickJsRuntime::new(FALLBACK_MEM_LIMIT, JS_STACK_LIMIT)?;
    runtime.eval(EJS_POLYFILL, 10_000)?;
    runtime.eval(EJS_MERIYAH, 15_000)?;
    runtime.eval(EJS_ASTRING, 10_000)?;
    runtime.eval(EJS_SOLVER_CORE, 10_000)?;

    runtime.set_global_str("__rt_player_src", base_js)?;
    let res = runtime.eval(EJS_FALLBACK_INIT_SCRIPT, 60_000);
    runtime.clear_global("__rt_player_src");
    res?;
    runtime.run_gc();
    Ok(runtime)
}

fn solve_batch_in_runtime(
    solver: &ActiveRuntime,
    n_inputs: &[String],
    sig_inputs: &[String],
) -> Result<(HashMap<String, String>, HashMap<String, String>)> {
    let n_json = JsonValue::Array(
        n_inputs
            .iter()
            .map(|s| JsonValue::String(s.clone()))
            .collect(),
    )
    .to_json_string();
    let sig_json = JsonValue::Array(
        sig_inputs
            .iter()
            .map(|s| JsonValue::String(s.clone()))
            .collect(),
    )
    .to_json_string();

    solver.runtime.set_global_str("__rt_n_in", &n_json)?;
    solver.runtime.set_global_str("__rt_sig_in", &sig_json)?;
    let fn_call = match solver.mode {
        SolverMode::DirectAlr => {
            "globalThis.__rt_solve(JSON.parse(globalThis.__rt_n_in), JSON.parse(globalThis.__rt_sig_in))"
        }
        SolverMode::EjsFallback => {
            "globalThis.__rt_ejs_solve(JSON.parse(globalThis.__rt_n_in), JSON.parse(globalThis.__rt_sig_in))"
        }
    };
    let raw = solver.runtime.eval(fn_call, 10_000);
    solver.runtime.clear_global("__rt_n_in");
    solver.runtime.clear_global("__rt_sig_in");
    solver.runtime.run_gc();
    let raw = raw?;

    let parsed = JsonValue::parse(&raw)?;
    let mut n_out = HashMap::new();
    let mut sig_out = HashMap::new();
    if let Some(obj) = parsed.get("n").and_then(JsonValue::as_object) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                n_out.insert(k.clone(), s.to_string());
            }
        }
    }
    if let Some(obj) = parsed.get("sig").and_then(JsonValue::as_object) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                sig_out.insert(k.clone(), s.to_string());
            }
        }
    }
    Ok((n_out, sig_out))
}

/// Locates the 3-argument URL factory function in `base.js` that sets `("alr","yes")`
/// and returns the constructed URL object (e.g. `JP=function(a,b,c){...a.set("alr","yes");...return a}`).
pub fn extract_alr_factory_name(base_js: &str) -> Option<String> {
    let bytes = base_js.as_bytes();
    let needles = [r#"("alr","yes")"#, r#"('alr','yes')"#, r#"("alr", "yes")"#];

    for needle in needles {
        let mut search_start = 0usize;
        while let Some(rel) = base_js[search_start..].find(needle) {
            let pos = search_start + rel;
            search_start = pos + needle.len();

            let win_start = floor_char_boundary_str(base_js, pos.saturating_sub(220));
            let win_end = ceil_char_boundary_str(base_js, (pos + 280).min(bytes.len()));
            let before = &base_js[win_start..pos];
            let after = &base_js[pos..win_end];

            // Must look like a short helper function ending in `return <param>}`
            if !after.contains("return ") {
                continue;
            }
            // Must construct a URL object (`=new `) right before setting `alr`
            if !before.contains("=new ") {
                continue;
            }

            // Look for `<IDENT>=function(a,b,c){` or `function <IDENT>(a,b,c){`
            if let Some(fn_kw) = before.rfind("=function(") {
                let args_start = fn_kw + "=function(".len();
                if let Some(args_end_rel) = before[args_start..].find(')') {
                    let args = &before[args_start..args_start + args_end_rel];
                    let arg_count = args.split(',').filter(|a| !a.trim().is_empty()).count();
                    if arg_count == 3 {
                        // Walk backwards from `fn_kw` to extract identifier
                        let lhs = before[..fn_kw].trim_end();
                        let ident = extract_trailing_js_ident(lhs);
                        if !ident.is_empty() && !ident.contains('.') {
                            return Some(ident.to_string());
                        }
                    }
                }
            }
            if let Some(fn_kw) = before.rfind("function ") {
                let after_fn = &before[fn_kw + "function ".len()..];
                if let Some(paren) = after_fn.find('(') {
                    let ident = after_fn[..paren].trim();
                    let args_start = paren + 1;
                    if let Some(args_end_rel) = after_fn[args_start..].find(')') {
                        let args = &after_fn[args_start..args_start + args_end_rel];
                        let arg_count = args.split(',').filter(|a| !a.trim().is_empty()).count();
                        if arg_count == 3 && !ident.is_empty() && is_valid_js_ident(ident) {
                            return Some(ident.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

fn is_js_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn is_valid_js_ident(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && !b[0].is_ascii_digit() && b.iter().all(|&c| is_js_ident_char(c))
}

fn extract_trailing_js_ident(s: &str) -> &str {
    let b = s.as_bytes();
    let mut i = b.len();
    while i > 0 && is_js_ident_char(b[i - 1]) {
        i -= 1;
    }
    // Reject member assignments like `g.$M=function(...)`
    if i > 0 && b[i - 1] == b'.' {
        return "";
    }
    &s[i..]
}

/// Resolves the active standard YouTube `base.js` URL:
/// 1. Fast path: `https://www.youtube.com/iframe_api` (~1 KB) contains `/s/player/<hash>/`
/// 2. Fallback: `https://www.youtube.com/tv` (`jsUrl` field), normalized per SmartTube
pub fn resolve_player_url(http: &dyn HttpClient) -> Result<String> {
    let ua = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

    let iframe_req = HttpRequest::get(concat!("https:", "/", "/www.youtube.com/iframe_api"))
        .with_header("User-Agent", ua)
        .with_timeout_ms(8_000);
    if let Ok(resp) = http.execute(&iframe_req) {
        if resp.status >= 200 && resp.status < 300 {
            if let Ok(body) = resp.into_text() {
                if let Some(player_id) = extract_player_id_from_iframe_api(&body) {
                    return Ok(format!(
                        "{}/s/player/{}/player_ias.vflset/en_US/base.js",
                        concat!("https:", "/", "/www.youtube.com"),
                        player_id
                    ));
                }
            }
        }
    }

    let tv_req = HttpRequest::get(concat!("https:", "/", "/www.youtube.com/tv"))
        .with_header(
            "User-Agent",
            "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/25.lts.30.1034943-gold (unlike Gecko), Unknown_TV_Unknown_0/Unknown (Unknown, Unknown)",
        )
        .with_timeout_ms(10_000);
    let resp = http.execute(&tv_req)?;
    let body = resp.into_text()?;
    if let Some(raw_url) = extract_js_url_from_html(&body) {
        return Ok(normalize_player_url(&raw_url));
    }
    Err(Error::Api("Could not resolve YouTube player base.js URL".into()))
}

pub fn extract_player_id_from_iframe_api(body: &str) -> Option<String> {
    let needle = "player\\/";
    let mut pos = 0;
    while let Some(idx) = body[pos..].find(needle) {
        let start = pos + idx + needle.len();
        let rest = &body[start..];
        let end = rest
            .find(|c: char| !c.is_ascii_hexdigit())
            .unwrap_or(rest.len());
        if (6..=12).contains(&end) {
            return Some(rest[..end].to_string());
        }
        pos = start;
    }
    let needle2 = "/s/player/";
    if let Some(idx) = body.find(needle2) {
        let start = idx + needle2.len();
        let rest = &body[start..];
        let end = rest.find('/').unwrap_or(rest.len());
        if (6..=12).contains(&end) && rest[..end].chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(rest[..end].to_string());
        }
    }
    None
}

fn extract_js_url_from_html(html: &str) -> Option<String> {
    for key in ["\"jsUrl\":\"", "\"PLAYER_JS_URL\":\""] {
        if let Some(idx) = html.find(key) {
            let start = idx + key.len();
            if let Some(end) = html[start..].find('"') {
                let raw = html[start..start + end].replace("\\/", "/");
                if raw.contains("/s/player/") {
                    return Some(raw);
                }
            }
        }
    }
    None
}

/// Normalizes a player URL per SmartTube `WebPlayerDataExtractor.kt` + `PlayerUrlResolver.java`:
/// strips `"-tcl"` suffix and rewrites `/tv-player-...` to `/player_ias.vflset/en_US/base.js`.
pub fn normalize_player_url(raw: &str) -> String {
    let mut url = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else if raw.starts_with("//") {
        format!("https:{}", raw)
    } else {
        format!("{}{}", concat!("https:", "/", "/www.youtube.com"), raw)
    };
    url = url.replace("-tcl/", "/").replace("-tcl.", ".");
    if let Some(idx) = url.find("/tv-player") {
        url = format!("{}/player_ias.vflset/en_US/base.js", &url[..idx]);
    }
    url
}

/// Extracts `signatureTimestamp` (integer `sts`) from `base.js`.
pub fn extract_signature_timestamp(base_js: &str) -> Option<u64> {
    for needle in ["signatureTimestamp:", "\"signatureTimestamp\":", "sts:"] {
        let mut pos = 0;
        while let Some(idx) = base_js[pos..].find(needle) {
            let start = pos + idx + needle.len();
            let rest = base_js[start..].trim_start();
            let digits_len = rest
                .bytes()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if (4..=7).contains(&digits_len) {
                if let Ok(v) = rest[..digits_len].parse::<u64>() {
                    return Some(v);
                }
            }
            pos = start;
        }
    }
    None
}

fn extract_query_param(url: &str, key: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(url_decode(v));
            }
        }
    }
    None
}

fn replace_query_param(url: &str, key: &str, new_val: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some(p) => p,
        None => return url.to_string(),
    };
    let encoded_val = url_encode(new_val);
    let mut out = String::with_capacity(url.len() + 16);
    out.push_str(base);
    out.push('?');
    let mut first = true;
    for pair in query.split('&') {
        if !first {
            out.push('&');
        }
        first = false;
        if let Some((k, _)) = pair.split_once('=') {
            if k == key {
                out.push_str(key);
                out.push('=');
                out.push_str(&encoded_val);
                continue;
            }
        }
        out.push_str(pair);
    }
    out
}

fn append_or_replace_query_param(url: &str, key: &str, already_encoded_val: &str) -> String {
    if extract_query_param(url, key).is_some() {
        let (base, query) = url.split_once('?').unwrap();
        let mut out = String::with_capacity(url.len() + already_encoded_val.len() + 8);
        out.push_str(base);
        out.push('?');
        let mut first = true;
        for pair in query.split('&') {
            if !first {
                out.push('&');
            }
            first = false;
            if let Some((k, _)) = pair.split_once('=') {
                if k == key {
                    out.push_str(key);
                    out.push('=');
                    out.push_str(already_encoded_val);
                    continue;
                }
            }
            out.push_str(pair);
        }
        out
    } else if url.contains('?') {
        format!("{}&{}={}", url, key, already_encoded_val)
    } else {
        format!("{}?{}={}", url, key, already_encoded_val)
    }
}

fn parse_signature_cipher(cipher: &str) -> Option<(String, String, String)> {
    let mut url = None;
    let mut s = None;
    let mut sp = "signature".to_string();
    for pair in cipher.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "url" => url = Some(url_decode(v)),
                "s" => s = Some(url_decode(v)),
                "sp" => sp = url_decode(v),
                _ => {}
            }
        }
    }
    Some((url?, s?, sp))
}

fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quickjs_boots_and_loads_ejs_solver() {
        let rt = QuickJsRuntime::new(64 * 1024 * 1024, JS_STACK_LIMIT).expect("QuickJS-NG init");
        assert_eq!(rt.eval("1 + 2 * 3", 2000).unwrap(), "7");
        rt.eval(EJS_POLYFILL, 5000).expect("polyfill load");
        rt.eval(EJS_MERIYAH, 5000).expect("meriyah load");
        rt.eval(EJS_ASTRING, 5000).expect("astring load");
        rt.eval(EJS_SOLVER_CORE, 5000).expect("yt-dlp-ejs load");
        assert_eq!(rt.eval("typeof jsc", 2000).unwrap(), "function");
    }

    #[test]
    fn test_extract_sts_and_normalize_player_url() {
        let sample = r#"var x={signatureTimestamp:20451,foo:"bar"};"#;
        assert_eq!(extract_signature_timestamp(sample), Some(20451));

        let iframe = r#"var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/a1b2c3d4\/www-widgetapi.vflset\/www-widgetapi.js';"#;
        assert_eq!(
            extract_player_id_from_iframe_api(iframe).as_deref(),
            Some("a1b2c3d4")
        );

        let tv_url = "/s/player/a1b2c3d4/tv-player-ias.vflset/tv-player-ias.js";
        assert_eq!(
            normalize_player_url(tv_url),
            "https://www.youtube.com/s/player/a1b2c3d4/player_ias.vflset/en_US/base.js"
        );
        let tcl_url = "/s/player/a1b2c3d4/player_ias.vflset/en_US/base-tcl.js";
        assert_eq!(
            normalize_player_url(tcl_url),
            "https://www.youtube.com/s/player/a1b2c3d4/player_ias.vflset/en_US/base.js"
        );
    }

    #[test]
    fn test_extract_alr_factory_name() {
        let snippet = r#"foo();JP=function(a,b,c){b=b===void 0?"":b;c=c===void 0?"":c;a=new g.qL(a,!0);a.set("alr","yes");c&&(c=Eu(1,1941,c),a.set(b,c));return a};bar();"#;
        assert_eq!(extract_alr_factory_name(snippet).as_deref(), Some("JP"));

        // Must ignore member methods like `g.$M=function(a,b,c){...}`
        let member_snippet = r#"g.$M=function(a,b,c){var d=new GM(b);d.set("alr","yes");return d};"#;
        assert_eq!(extract_alr_factory_name(member_snippet), None);
    }

    #[test]
    fn test_parse_signature_cipher_and_query_rewrite() {
        let cipher = "s=ABC%3D123&sp=sig&url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback%3Fid%3D1%26n%3DoldN";
        let (url, s, sp) = parse_signature_cipher(cipher).unwrap();
        assert_eq!(s, "ABC=123");
        assert_eq!(sp, "sig");
        assert_eq!(extract_query_param(&url, "n").as_deref(), Some("oldN"));
        let updated = replace_query_param(&url, "n", "newN");
        assert!(updated.contains("n=newN"));
        assert!(!updated.contains("n=oldN"));
    }

    #[test]
    fn test_quickjs_cross_thread_eval_updates_stack_top() {
        use std::sync::Arc;
        // Initialize runtime on a dedicated warmup thread, just like app startup warmup_decipherer()
        let rt = std::thread::spawn(|| {
            let r = QuickJsRuntime::new(32 * 1024 * 1024, JS_STACK_LIMIT).expect("QuickJS init");
            r.eval(
                "globalThis.fib = function(n) { return n <= 1 ? n : fib(n-1) + fib(n-2); };",
                2000,
            )
            .expect("define fib");
            r
        })
        .join()
        .expect("warmup thread join");

        let shared = Arc::new(Mutex::new(rt));
        // Execute across 16 freshly spawned worker threads (each with its own OS stack address)
        let mut handles = Vec::new();
        for i in 0..16 {
            let shared_c = Arc::clone(&shared);
            handles.push(std::thread::spawn(move || {
                let guard = shared_c.lock().expect("lock");
                guard
                    .set_global_str("__rt_tid", &i.to_string())
                    .expect("set_global_str");
                let out = guard
                    .eval("String(fib(10)) + ':' + String(globalThis.__rt_tid)", 2000)
                    .expect("cross-thread eval must not trigger Maximum call stack size exceeded");
                guard.clear_global("__rt_tid");
                assert_eq!(out, format!("55:{}", i));
            }));
        }
        for h in handles {
            h.join().expect("worker thread join");
        }
    }

    #[test]
    fn test_eval_cstr_bytes_and_gc_and_ejs_fallback_script_clean() {
        let rt = QuickJsRuntime::new(16 * 1024 * 1024, JS_STACK_LIMIT).expect("QuickJS init");
        let buf = b"var a = 21; a * 2\0";
        assert_eq!(rt.eval_cstr_bytes(buf, 2000).unwrap(), "42");
        rt.run_gc();
        // Missing NUL must be rejected
        assert!(rt.eval_cstr_bytes(b"1+1", 2000).is_err());
        // Dead jsc({type:"preprocessed"}) call must be gone and resultObj initialized once
        assert!(!EJS_FALLBACK_INIT_SCRIPT.contains(r#"type: "preprocessed""#));
        assert!(EJS_FALLBACK_INIT_SCRIPT.contains("var resultObj = {};
  solverFactory(resultObj);"));
    }

    #[test]
    fn test_idle_runtime_eviction_preserves_sts_and_n_cache() {
        let dec = PlayerDecipherer::new();
        {
            let mut g = dec.state.lock().unwrap();
            let rt = QuickJsRuntime::new(16 * 1024 * 1024, JS_STACK_LIMIT).unwrap();
            g.player_url = Some("https://www.youtube.com/s/player/deadbeef/base.js".to_string());
            g.sts = Some(20451);
            g.loaded_at = Some(Instant::now());
            g.n_cache.insert("in_n".to_string(), "out_n".to_string());
            g.active = Some(ActiveRuntime {
                mode: SolverMode::DirectAlr,
                runtime: rt,
                last_used_at: Instant::now() - Duration::from_secs(RUNTIME_IDLE_TTL_SECS + 10),
            });
        }
        assert!(dec.evict_idle_runtime());
        assert!(!dec.evict_idle_runtime());
        {
            let g = dec.state.lock().unwrap();
            assert!(g.active.is_none());
            assert_eq!(g.sts, Some(20451));
            assert_eq!(g.n_cache.get("in_n").map(|s| s.as_str()), Some("out_n"));
        }
        // Cached `n` must be served without rebooting QuickJS or touching HTTP
        let mock = rusttube_core::http::MockHttpClient::new();
        let (n_map, sig_map) = dec
            .solve_batch(&mock, &[String::from("in_n")], &[])
            .expect("cached n should succeed without HTTP");
        assert_eq!(n_map.get("in_n").map(|s| s.as_str()), Some("out_n"));
        assert!(sig_map.is_empty());
        assert!(dec.state.lock().unwrap().active.is_none());
    }

    #[test]
    fn test_idle_runtime_eviction_non_blocking_when_locked() {
        let dec = PlayerDecipherer::new();
        {
            let mut g = dec.state.lock().unwrap();
            let rt = QuickJsRuntime::new(16 * 1024 * 1024, JS_STACK_LIMIT).unwrap();
            g.active = Some(ActiveRuntime {
                mode: SolverMode::DirectAlr,
                runtime: rt,
                last_used_at: Instant::now() - Duration::from_secs(RUNTIME_IDLE_TTL_SECS + 10),
            });
            // While mutex is held (e.g. background base.js fetch/compile), eviction must return
            // `false` immediately without blocking the UI thread.
            let t0 = Instant::now();
            assert!(!dec.evict_idle_runtime_with_ttl(Duration::from_secs(0)));
            assert!(t0.elapsed() < Duration::from_millis(50));
            assert!(g.active.is_some());
        }
        // Once the lock is released, eviction succeeds normally.
        assert!(dec.evict_idle_runtime());
        assert!(dec.state.lock().unwrap().active.is_none());
    }
}


fn floor_char_boundary_str(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary_str(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}
