//! Pluggable HTTP client abstraction + dynamic `libcurl.so.4` FFI backend with
//! connection pooling (keep-alive), automatic poisoning eviction on HTTP 4xx/5xx,
//! low-speed stall detection, and TLS certificate verification (Mozilla CA bundle).

use crate::error::{Error, Result};
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::os::raw::{c_char, c_int, c_long, c_ulong};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};

static CURL_GLOBAL_INIT_ONCE: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod { Get, Post }

pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout_ms: u64,
    pub max_response_bytes: usize,
    pub cancel: Option<Arc<AtomicBool>>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Get,
            url: url.into(),
            headers: Vec::new(),
            body: None,
            timeout_ms: 15_000,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            cancel: None,
        }
    }
    pub fn get_range(url: impl Into<String>, start: u64, end: u64) -> Self {
        Self::get(url).with_header("Range", format!("bytes={}-{}", start, end))
    }
    pub fn post_form(url: impl Into<String>, body: String) -> Self {
        Self {
            method: HttpMethod::Post,
            url: url.into(),
            headers: vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())],
            body: Some(body.into_bytes()),
            timeout_ms: 15_000,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            cancel: None,
        }
    }
    pub fn post_json(url: impl Into<String>, body: String) -> Self {
        Self {
            method: HttpMethod::Post,
            url: url.into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: Some(body.into_bytes()),
            timeout_ms: 15_000,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            cancel: None,
        }
    }
    pub fn with_header(mut self, k: impl Into<String>, v: impl Into<String>) -> Self {
        let key = k.into();
        let val = v.into();
        if let Some((_, existing)) = self.headers.iter_mut().find(|(ek, _)| ek.eq_ignore_ascii_case(&key)) {
            *existing = val;
        } else {
            self.headers.push((key, val));
        }
        self
    }
    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }
    pub fn with_max_response_bytes(mut self, max_bytes: usize) -> Self {
        self.max_response_bytes = max_bytes;
        self
    }
    pub fn with_cancel_flag(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }
}

pub fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

pub fn validate_http_header(name: &str, value: &str) -> Result<CString> {
    if name.is_empty()
        || name.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0 | b':'))
        || value.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0))
    {
        return Err(Error::Network("Invalid control characters in HTTP header".into()));
    }
    CString::new(format!("{}: {}", name, value))
        .map_err(|_| Error::Network("NUL byte in HTTP header".into()))
}

#[derive(Debug, Clone)]
pub struct HttpResponse { pub status: u16, pub body: Vec<u8> }

impl HttpResponse {
    pub fn text(&self) -> Result<String> {
        String::from_utf8(self.body.clone()).map_err(|e| Error::Network(e.to_string()))
    }

    /// Consumes the response and converts `body` to `String` without cloning (zero-copy).
    pub fn into_text(self) -> Result<String> {
        String::from_utf8(self.body).map_err(|e| Error::Network(e.to_string()))
    }
}

/// Returns true only for healthy HTTP status codes whose keep-alive/TLS handle is safe to reuse.
/// Handles that saw 403/429/4xx/5xx or 0 are discarded so throttled or poisoned connections
/// are never recycled across subsequent YouTube / googlevideo requests.
#[inline]
pub fn should_recycle_handle_for_status(status: u16) -> bool {
    status >= 200 && status < 400
}

pub trait HttpClient: Send + Sync {
    fn execute(&self, req: &HttpRequest) -> Result<HttpResponse>;
    /// Drops all cached keep-alive/TLS connections (used during HTTP 403 recovery).
    fn reset_connections(&self) {}
}

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[derive(Default)]
pub struct MockHttpClient {
    routes: Mutex<HashMap<String, HttpResponse>>,
    reset_count: Mutex<usize>,
}

impl MockHttpClient {
    pub fn new() -> Self { Self::default() }
    pub fn stub(&self, url_substring: impl Into<String>, status: u16, body: impl Into<Vec<u8>>) {
        self.routes.lock().unwrap().insert(url_substring.into(), HttpResponse { status, body: body.into() });
    }
    pub fn reset_count(&self) -> usize {
        *self.reset_count.lock().unwrap()
    }
}

impl HttpClient for MockHttpClient {
    fn execute(&self, req: &HttpRequest) -> Result<HttpResponse> {
        if req.cancel.as_ref().map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
            return Err(Error::Network("HTTP request cancelled".into()));
        }
        for (needle, resp) in self.routes.lock().unwrap().iter() {
            if req.url.contains(needle.as_str()) { return Ok(resp.clone()); }
        }
        Err(Error::NotFound(format!("No mock route for {}", req.url)))
    }
    fn reset_connections(&self) {
        if let Ok(mut g) = self.reset_count.lock() {
            *g += 1;
        }
    }
}

struct PooledHandle(*mut c_void);
unsafe impl Send for PooledHandle {}

#[repr(C)]
union CurlMsgData {
    whatever: *mut c_void,
    result: c_int,
}

#[repr(C)]
struct CurlMsg {
    msg: c_int,
    easy_handle: *mut c_void,
    data: CurlMsgData,
}

struct CurlMultiApi {
    init: unsafe extern "C" fn() -> *mut c_void,
    cleanup: unsafe extern "C" fn(*mut c_void) -> c_int,
    add_handle: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    remove_handle: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    perform: unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int,
    wait: unsafe extern "C" fn(*mut c_void, *mut c_void, u32, c_int, *mut c_int) -> c_int,
    info_read: unsafe extern "C" fn(*mut c_void, *mut c_int) -> *mut CurlMsg,
}

pub struct CurlHttpClient {
    _lib: *mut c_void,
    easy_init: unsafe extern "C" fn() -> *mut c_void,
    easy_reset: Option<unsafe extern "C" fn(*mut c_void)>,
    easy_cleanup: unsafe extern "C" fn(*mut c_void),
    easy_setopt: unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int,
    easy_perform: unsafe extern "C" fn(*mut c_void) -> c_int,
    easy_getinfo: unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int,
    slist_append: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    slist_free_all: unsafe extern "C" fn(*mut c_void),
    multi: Option<CurlMultiApi>,
    pool: Mutex<Vec<PooledHandle>>,
    multi_pool: Mutex<Vec<PooledHandle>>,
    pool_gen: AtomicU64,
    ca_bundle: Option<CString>,
}

unsafe impl Send for CurlHttpClient {}
unsafe impl Sync for CurlHttpClient {}

#[cfg(unix)]
extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

struct WriteState {
    buf: Vec<u8>,
    max_bytes: usize,
    overflowed: bool,
    cancel: *const AtomicBool,
    cancelled: bool,
}

unsafe extern "C" fn curl_write_cb(ptr: *const u8, size: usize, nmemb: usize, userdata: *mut c_void) -> usize {
    let total = match size.checked_mul(nmemb) {
        Some(n) => n,
        None => return 0,
    };
    if total == 0 {
        return 0;
    }
    if ptr.is_null() || userdata.is_null() {
        return 0;
    }
    let state = &mut *(userdata as *mut WriteState);
    if !state.cancel.is_null() && (*state.cancel).load(Ordering::Relaxed) {
        state.cancelled = true;
        return 0;
    }
    if state.buf.len().saturating_add(total) > state.max_bytes {
        state.overflowed = true;
        return 0;
    }
    state.buf.extend_from_slice(std::slice::from_raw_parts(ptr, total));
    total
}

unsafe extern "C" fn curl_xferinfo_cb(
    clientp: *mut c_void,
    _dltotal: i64,
    _dlnow: i64,
    _ultotal: i64,
    _ulnow: i64,
) -> c_int {
    if !clientp.is_null() && (*(clientp as *const AtomicBool)).load(Ordering::Relaxed) {
        return 1;
    }
    0
}

unsafe extern "C" fn curl_progress_cb(
    clientp: *mut c_void,
    _dltotal: f64,
    _dlnow: f64,
    _ultotal: f64,
    _ulnow: f64,
) -> c_int {
    if !clientp.is_null() && (*(clientp as *const AtomicBool)).load(Ordering::Relaxed) {
        return 1;
    }
    0
}

fn find_ca_bundle() -> Option<CString> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("cacert.pem"));
        }
    }
    for p in [
        "cacert.pem",
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/ssl/cert.pem",
        "/usr/share/ca-certificates/cacert.pem",
    ] {
        candidates.push(Path::new(p).to_path_buf());
    }
    for c in candidates {
        if c.is_file() {
            if let Some(s) = c.to_str() {
                if let Ok(cs) = CString::new(s) {
                    return Some(cs);
                }
            }
        }
    }
    None
}

pub fn sanitize_url_for_log(url: &str) -> String {
    let base = match url.find('?') {
        Some(q) => &url[..q],
        None => url,
    };
    if base.len() > 110 {
        let end = floor_char_boundary(base, 107);
        format!("{}...", &base[..end])
    } else {
        base.to_string()
    }
}

impl CurlHttpClient {
    #[cfg(unix)]
    pub fn try_load() -> Result<Self> {
        unsafe {
            let mut handle = std::ptr::null_mut();
            for name in ["libcurl.so.4", "libcurl.so"] {
                let c_name = CString::new(name).unwrap();
                handle = dlopen(c_name.as_ptr(), 1);
                if !handle.is_null() { break; }
            }
            if handle.is_null() { return Err(Error::Platform("Failed to dlopen libcurl.so.4".into())); }
            macro_rules! load_sym {
                ($sym:expr, $ty:ty) => {{
                    let cs = CString::new($sym).unwrap();
                    let p = dlsym(handle, cs.as_ptr());
                    if p.is_null() { return Err(Error::Platform(format!("Missing {}", $sym))); }
                    std::mem::transmute::<*mut c_void, $ty>(p)
                }};
            }
            let global_init = load_sym!("curl_global_init", unsafe extern "C" fn(c_long) -> c_int);
            CURL_GLOBAL_INIT_ONCE.call_once(|| {
                let _ = global_init(3); // CURL_GLOBAL_ALL
            });
            let reset_sym = CString::new("curl_easy_reset").unwrap();
            let reset_ptr = dlsym(handle, reset_sym.as_ptr());
            let easy_reset = if reset_ptr.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void)>(reset_ptr))
            };
            macro_rules! load_opt_sym {
                ($sym:expr, $ty:ty) => {{
                    let cs = CString::new($sym).unwrap();
                    let p = dlsym(handle, cs.as_ptr());
                    if p.is_null() {
                        None
                    } else {
                        Some(std::mem::transmute::<*mut c_void, $ty>(p))
                    }
                }};
            }
            let multi = match (
                load_opt_sym!("curl_multi_init", unsafe extern "C" fn() -> *mut c_void),
                load_opt_sym!("curl_multi_cleanup", unsafe extern "C" fn(*mut c_void) -> c_int),
                load_opt_sym!("curl_multi_add_handle", unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int),
                load_opt_sym!("curl_multi_remove_handle", unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int),
                load_opt_sym!("curl_multi_perform", unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int),
                load_opt_sym!("curl_multi_wait", unsafe extern "C" fn(*mut c_void, *mut c_void, u32, c_int, *mut c_int) -> c_int),
                load_opt_sym!("curl_multi_info_read", unsafe extern "C" fn(*mut c_void, *mut c_int) -> *mut CurlMsg),
            ) {
                (Some(init), Some(cleanup), Some(add_handle), Some(remove_handle), Some(perform), Some(wait), Some(info_read)) => {
                    Some(CurlMultiApi { init, cleanup, add_handle, remove_handle, perform, wait, info_read })
                }
                _ => None,
            };
            Ok(Self {
                _lib: handle,
                easy_init: load_sym!("curl_easy_init", unsafe extern "C" fn() -> *mut c_void),
                easy_reset,
                easy_cleanup: load_sym!("curl_easy_cleanup", unsafe extern "C" fn(*mut c_void)),
                easy_setopt: load_sym!("curl_easy_setopt", unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int),
                easy_perform: load_sym!("curl_easy_perform", unsafe extern "C" fn(*mut c_void) -> c_int),
                easy_getinfo: load_sym!("curl_easy_getinfo", unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int),
                slist_append: load_sym!("curl_slist_append", unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void),
                slist_free_all: load_sym!("curl_slist_free_all", unsafe extern "C" fn(*mut c_void)),
                multi,
                pool: Mutex::new(Vec::new()),
                multi_pool: Mutex::new(Vec::new()),
                pool_gen: AtomicU64::new(0),
                ca_bundle: find_ca_bundle(),
            })
        }
    }

    fn acquire_handle(&self) -> Result<(*mut c_void, u64)> {
        let gen = self.pool_gen.load(Ordering::Acquire);
        if let Ok(mut guard) = self.pool.lock() {
            if let Some(h) = guard.pop() {
                if let Some(reset) = self.easy_reset {
                    unsafe { reset(h.0); }
                }
                return Ok((h.0, gen));
            }
        }
        let h = unsafe { (self.easy_init)() };
        if h.is_null() { Err(Error::Network("curl_easy_init null".into())) } else { Ok((h, gen)) }
    }

    fn release_handle(&self, h: *mut c_void, gen: u64) {
        if self.easy_reset.is_some() && self.pool_gen.load(Ordering::Acquire) == gen {
            if let Ok(mut guard) = self.pool.lock() {
                if self.pool_gen.load(Ordering::Acquire) == gen && guard.len() < 8 {
                    guard.push(PooledHandle(h));
                    return;
                }
            }
        }
        unsafe { (self.easy_cleanup)(h); }
    }

    /// Drive a cancellable easy handle via `curl_multi_wait` (30ms poll) so
    /// cancellation aborts even a 100% stalled TCP socket in < 50ms across all
    /// libcurl versions (7.28..8.x), instead of waiting for `curl_easy_perform`'s
    /// 1-second progress callback tick.
    unsafe fn acquire_multi(&self, multi: &CurlMultiApi) -> (*mut c_void, u64) {
        let gen = self.pool_gen.load(Ordering::Acquire);
        if let Ok(mut guard) = self.multi_pool.lock() {
            if let Some(mh) = guard.pop() {
                return (mh.0, gen);
            }
        }
        ((multi.init)(), gen)
    }

    unsafe fn release_multi(&self, multi: &CurlMultiApi, mh: *mut c_void, gen: u64, reusable: bool) {
        if reusable && self.pool_gen.load(Ordering::Acquire) == gen {
            if let Ok(mut guard) = self.multi_pool.lock() {
                if self.pool_gen.load(Ordering::Acquire) == gen && guard.len() < 4 {
                    guard.push(PooledHandle(mh));
                    return;
                }
            }
        }
        let _ = (multi.cleanup)(mh);
    }

    unsafe fn perform_with_multi(
        &self,
        multi: &CurlMultiApi,
        curl: *mut c_void,
        cancel_ptr: *const AtomicBool,
    ) -> c_int {
        let (mh, m_gen) = self.acquire_multi(multi);
        if mh.is_null() {
            return (self.easy_perform)(curl);
        }
        if (multi.add_handle)(mh, curl) != 0 {
            let _ = (multi.cleanup)(mh);
            return (self.easy_perform)(curl);
        }
        let mut cancelled = false;
        let mut multi_err: c_int = 0;
        loop {
            if (*cancel_ptr).load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let mut running: c_int = 0;
            let mc = (multi.perform)(mh, &mut running);
            if mc != 0 {
                multi_err = mc;
                break;
            }
            if running == 0 {
                break;
            }
            if (*cancel_ptr).load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let t_wait = std::time::Instant::now();
            let mut numfds: c_int = 0;
            let _ = (multi.wait)(mh, std::ptr::null_mut(), 0, 30, &mut numfds);
            if numfds == 0 && t_wait.elapsed() < std::time::Duration::from_millis(5) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let mut code: c_int = if cancelled {
            42 // CURLE_ABORTED_BY_CALLBACK
        } else if multi_err != 0 {
            multi_err
        } else {
            0
        };
        if !cancelled && multi_err == 0 {
            let mut msgs_left: c_int = 0;
            loop {
                let msg = (multi.info_read)(mh, &mut msgs_left);
                if msg.is_null() {
                    break;
                }
                if (*msg).msg == 1 {
                    // CURLMSG_DONE
                    code = (*msg).data.result;
                }
            }
        }
        let _ = (multi.remove_handle)(mh, curl);
        // Keep the CURLM connection/TLS cache alive on clean transfers so consecutive
        // DASH segment fetches reuse warm HTTP keep-alive TLS sockets on webOS 3.5.
        let reusable = !cancelled && multi_err == 0 && code == 0;
        self.release_multi(multi, mh, m_gen, reusable);
        code
    }
}

impl Drop for CurlHttpClient {
    fn drop(&mut self) {
        self.reset_connections();
    }
}

impl HttpClient for CurlHttpClient {
    fn reset_connections(&self) {
        let new_gen = self.pool_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let mut dropped = 0usize;
        if let Ok(mut guard) = self.pool.lock() {
            for h in guard.drain(..) {
                unsafe { (self.easy_cleanup)(h.0); }
                dropped += 1;
            }
        }
        let mut dropped_multi = 0usize;
        if let Some(ref multi) = self.multi {
            if let Ok(mut guard) = self.multi_pool.lock() {
                for mh in guard.drain(..) {
                    unsafe { let _ = (multi.cleanup)(mh.0); }
                    dropped_multi += 1;
                }
            }
        }
        crate::rt_info!("http", "reset_connections: flushed {} easy + {} multi curl handles (gen={})", dropped, dropped_multi, new_gen);
    }

    fn execute(&self, req: &HttpRequest) -> Result<HttpResponse> {
        if req.cancel.as_ref().map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
            return Err(Error::Network("HTTP request cancelled".into()));
        }
        let t0 = std::time::Instant::now();
        let method_s = match req.method { HttpMethod::Get => "GET", HttpMethod::Post => "POST" };
        let url_log = sanitize_url_for_log(&req.url);
        unsafe {
            let (curl, pool_gen) = self.acquire_handle()?;
            let c_url = match CString::new(req.url.as_str()) {
                Ok(u) => u,
                Err(_) => { self.release_handle(curl, pool_gen); return Err(Error::Network("NUL in URL".into())); }
            };
            let mut err_buf = [0u8; 256];
            (self.easy_setopt)(curl, 10010, err_buf.as_mut_ptr() as *const c_void); // CURLOPT_ERRORBUFFER
            let has_custom_ua = req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("User-Agent"));
            let c_ua = CString::new("Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/114.0.0.0 Safari/537.36 Cobalt/24.lts.13").unwrap();
            (self.easy_setopt)(curl, 10002, c_url.as_ptr() as *const c_void); // CURLOPT_URL
            if !has_custom_ua {
                (self.easy_setopt)(curl, 10018, c_ua.as_ptr() as *const c_void); // CURLOPT_USERAGENT
            }
            (self.easy_setopt)(curl, 52, 1 as c_long);                             // CURLOPT_FOLLOWLOCATION
            (self.easy_setopt)(curl, 68, 10 as c_long);                            // CURLOPT_MAXREDIRS
            let c_enc = CString::new("").unwrap();
            (self.easy_setopt)(curl, 10102, c_enc.as_ptr() as *const c_void); // CURLOPT_ACCEPT_ENCODING
            (self.easy_setopt)(curl, 99, 1 as c_long);                             // CURLOPT_NOSIGNAL
            (self.easy_setopt)(curl, 213, 1 as c_long);                            // CURLOPT_TCP_KEEPALIVE
            // Only apply low-speed abort on longer transfers; tiny probes (<= 5s) rely on CURLOPT_TIMEOUT_MS.
            if req.timeout_ms >= 8_000 {
                (self.easy_setopt)(curl, 19, 1_024 as c_long);                     // CURLOPT_LOW_SPEED_LIMIT (1 KB/s)
                (self.easy_setopt)(curl, 20, 8 as c_long);                         // CURLOPT_LOW_SPEED_TIME (8 s)
            }
            if let Some(ref ca) = self.ca_bundle {
                (self.easy_setopt)(curl, 10065, ca.as_ptr() as *const c_void); // CURLOPT_CAINFO
                (self.easy_setopt)(curl, 64, 1 as c_long);                         // CURLOPT_SSL_VERIFYPEER
                (self.easy_setopt)(curl, 81, 2 as c_long);                         // CURLOPT_SSL_VERIFYHOST
            } else {
                (self.easy_setopt)(curl, 64, 1 as c_long);
                (self.easy_setopt)(curl, 81, 2 as c_long);
            }
            let max_long = c_long::MAX as u64;
            let timeout_clamped = req.timeout_ms.min(max_long) as c_long;
            (self.easy_setopt)(curl, 155, timeout_clamped);                        // CURLOPT_TIMEOUT_MS
            let connect_ms = req.timeout_ms.min(8_000).min(max_long) as c_long;
            (self.easy_setopt)(curl, 156, connect_ms);                             // CURLOPT_CONNECTTIMEOUT_MS
            let mut slist: *mut c_void = std::ptr::null_mut();
            let mut has_expect = false;
            for (k, v) in &req.headers {
                if k.eq_ignore_ascii_case("Expect") {
                    has_expect = true;
                }
                let line = match validate_http_header(k, v) {
                    Ok(l) => l,
                    Err(e) => {
                        if !slist.is_null() { (self.slist_free_all)(slist); }
                        self.release_handle(curl, pool_gen);
                        return Err(e);
                    }
                };
                let next = (self.slist_append)(slist, line.as_ptr());
                if next.is_null() {
                    if !slist.is_null() { (self.slist_free_all)(slist); }
                    self.release_handle(curl, pool_gen);
                    return Err(Error::Network("curl_slist_append returned NULL".into()));
                }
                slist = next;
            }
            if req.method == HttpMethod::Post && !has_expect {
                let c_no_expect = CString::new("Expect:").unwrap();
                let next = (self.slist_append)(slist, c_no_expect.as_ptr());
                if next.is_null() {
                    if !slist.is_null() { (self.slist_free_all)(slist); }
                    self.release_handle(curl, pool_gen);
                    return Err(Error::Network("curl_slist_append returned NULL".into()));
                }
                slist = next;
            }
            if !slist.is_null() { (self.easy_setopt)(curl, 10023, slist as *const c_void); }
            if req.method == HttpMethod::Post {
                (self.easy_setopt)(curl, 47, 1 as c_long);
                if let Some(body) = &req.body {
                    let body_len = (body.len() as u64).min(max_long) as c_long;
                    (self.easy_setopt)(curl, 10015, body.as_ptr() as *const c_void);
                    (self.easy_setopt)(curl, 60, body_len);
                }
            }
            let cancel_ptr: *const AtomicBool = match req.cancel {
                Some(ref flag) => Arc::as_ptr(flag),
                None => std::ptr::null(),
            };
            if !cancel_ptr.is_null() {
                (self.easy_setopt)(curl, 43, 0 as c_long); // CURLOPT_NOPROGRESS = 0
                (self.easy_setopt)(curl, 10057, cancel_ptr as *const c_void); // CURLOPT_XFERINFODATA / CURLOPT_PROGRESSDATA
                let rc_xfer = (self.easy_setopt)(curl, 20219, curl_xferinfo_cb as *const c_void); // CURLOPT_XFERINFOFUNCTION
                if rc_xfer != 0 {
                    (self.easy_setopt)(curl, 20056, curl_progress_cb as *const c_void); // CURLOPT_PROGRESSFUNCTION fallback
                }
            }
            let mut write_state = WriteState {
                buf: Vec::new(),
                max_bytes: req.max_response_bytes,
                overflowed: false,
                cancel: cancel_ptr,
                cancelled: false,
            };
            (self.easy_setopt)(curl, 20011, curl_write_cb as *const c_void);
            (self.easy_setopt)(curl, 10001, (&mut write_state as *mut WriteState) as *const c_void);
            let code = if !cancel_ptr.is_null() {
                if let Some(ref multi) = self.multi {
                    self.perform_with_multi(multi, curl, cancel_ptr)
                } else {
                    (self.easy_perform)(curl)
                }
            } else {
                (self.easy_perform)(curl)
            };
            let mut status: c_long = 0;
            let _ = (self.easy_getinfo)(curl, 0x200002, &mut status as *mut c_long);
            if !slist.is_null() { (self.slist_free_all)(slist); }
            let elapsed_ms = t0.elapsed().as_millis();
            if code == 0 {
                let response_body = write_state.buf;
                let status_u16 = status as u16;
                if should_recycle_handle_for_status(status_u16) {
                    self.release_handle(curl, pool_gen);
                    if elapsed_ms >= 1500 {
                        crate::rt_warn!("http", "slow {} {} -> {} ({}B, {}ms)", method_s, url_log, status_u16, response_body.len(), elapsed_ms);
                    } else {
                        crate::rt_debug!("http", "{} {} -> {} ({}B, {}ms)", method_s, url_log, status_u16, response_body.len(), elapsed_ms);
                    }
                } else {
                    (self.easy_cleanup)(curl);
                    if status_u16 == 428 && req.url.contains("oauth2.googleapis.com/token") {
                        crate::rt_debug!("http", "{} {} -> HTTP 428 authorization_pending ({}B, {}ms)", method_s, url_log, response_body.len(), elapsed_ms);
                    } else {
                        crate::rt_warn!("http", "{} {} -> HTTP {} ({}B, {}ms) [handle evicted]", method_s, url_log, status_u16, response_body.len(), elapsed_ms);
                    }
                }
                Ok(HttpResponse { status: status_u16, body: response_body })
            } else if write_state.cancelled
                || (code == 42 && !cancel_ptr.is_null() && (*cancel_ptr).load(Ordering::Relaxed))
            {
                (self.easy_cleanup)(curl);
                crate::rt_debug!("http", "{} {} -> cancelled ({}ms)", method_s, url_log, elapsed_ms);
                Err(Error::Network("HTTP request cancelled".into()))
            } else if write_state.overflowed {
                (self.easy_cleanup)(curl);
                crate::rt_warn!("http", "{} {} -> aborted: response exceeded {}B limit ({}ms)", method_s, url_log, req.max_response_bytes, elapsed_ms);
                Err(Error::Network(format!("Response too large (limit {} bytes)", req.max_response_bytes)))
            } else {
                (self.easy_cleanup)(curl);
                let detail = err_buf
                    .iter()
                    .position(|&b| b == 0)
                    .map(|n| String::from_utf8_lossy(&err_buf[..n]).into_owned())
                    .unwrap_or_default();
                if detail.is_empty() {
                    crate::rt_error!("http", "{} {} -> libcurl err={} ({}ms)", method_s, url_log, code as c_ulong, elapsed_ms);
                    Err(Error::Network(format!("libcurl error {}", code as c_ulong)))
                } else {
                    crate::rt_error!("http", "{} {} -> libcurl err={} ({}) ({}ms)", method_s, url_log, code as c_ulong, detail, elapsed_ms);
                    Err(Error::Network(format!("libcurl error {}: {}", code as c_ulong, detail)))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_handle_recycling_policy_discards_403_and_5xx() {
        assert!(should_recycle_handle_for_status(200));
        assert!(should_recycle_handle_for_status(206));
        assert!(should_recycle_handle_for_status(302));
        assert!(!should_recycle_handle_for_status(0));
        assert!(!should_recycle_handle_for_status(403));
        assert!(!should_recycle_handle_for_status(429));
        assert!(!should_recycle_handle_for_status(500));
        assert!(!should_recycle_handle_for_status(503));
    }

    #[test]
    fn test_with_header_deduplicates_case_insensitively() {
        let req = HttpRequest::get("https://example.com")
            .with_header("User-Agent", "UA1")
            .with_header("user-agent", "UA2")
            .with_header("Accept", "*/*");
        assert_eq!(req.headers.len(), 2);
        assert_eq!(req.headers[0].1, "UA2");
    }

    #[test]
    fn test_http_response_into_text_zero_copy() {
        let resp = HttpResponse { status: 200, body: b"hello rusttube".to_vec() };
        assert_eq!(resp.into_text().unwrap(), "hello rusttube");
    }

    #[test]
    fn test_mock_http_cancel_flag() {
        let mock = MockHttpClient::new();
        mock.stub("example.com", 200, b"ok".to_vec());
        let cancel = Arc::new(AtomicBool::new(false));
        let req = HttpRequest::get("https://example.com/a").with_cancel_flag(Arc::clone(&cancel));
        assert!(mock.execute(&req).is_ok());
        cancel.store(true, Ordering::Relaxed);
        let err = mock.execute(&req).unwrap_err();
        assert!(err.to_string().contains("cancelled"));
    }

    #[test]
    fn test_curl_http_cancel_aborts_stalled_tcp_under_300ms() {
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let client = match CurlHttpClient::try_load() {
            Ok(c) => c,
            Err(_) => return, // libcurl not installed on host
        };
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local TcpListener");
        let addr = listener.local_addr().unwrap();
        let hold_flag = Arc::new(AtomicBool::new(true));
        let hold_c = Arc::clone(&hold_flag);
        let srv = std::thread::spawn(move || {
            if let Ok((_stream, _)) = listener.accept() {
                while hold_c.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        });

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_trigger = Arc::clone(&cancel);
        let trigger_thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            cancel_trigger.store(true, Ordering::Relaxed);
        });

        let url = format!("http://{}/stall", addr);
        let req = HttpRequest::get(url)
            .with_timeout_ms(10_000)
            .with_cancel_flag(Arc::clone(&cancel));
        let t0 = Instant::now();
        let res = client.execute(&req);
        let elapsed = t0.elapsed();

        hold_flag.store(false, Ordering::Relaxed);
        let _ = trigger_thread.join();
        let _ = srv.join();

        assert!(res.is_err(), "cancelled stalled HTTP request must return Err");
        assert!(
            elapsed < Duration::from_millis(300),
            "cancel took too long: {:?} (expected < 300ms)",
            elapsed
        );
    }
}
