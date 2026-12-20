//! Embedded QuickJS-NG + yt-dlp-ejs solver for YouTube `base.js` `n`-parameter (`nsig`)
//! and `signatureCipher` (`s`) deciphering, aligned with SmartTube (`V8ChallengeProvider.kt`
//! & `WebPlayerDataExtractor.kt`) and `yt-dlp`.

use rusttube_core::error::{Error, Result};
use rusttube_core::http::{url_encode, HttpClient, HttpRequest};
use rusttube_core::json::JsonValue;
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_uint, c_void};
use std::sync::Mutex;

const EJS_POLYFILL: &str = include_str!("../vendor/ejs/polyfill.js");
const EJS_MERIYAH: &str = include_str!("../vendor/ejs/meriyah-6.1.4.min.js");
const EJS_ASTRING: &str = include_str!("../vendor/ejs/astring-1.9.0.min.js");
const EJS_CORE: &str = include_str!("../vendor/ejs/yt.solver.core.js");

const SOLVE_FUNCTION_SCRIPT: &str = r#"
var webSolveLoaded = function (requests) {
    var solvers = { n: null, sig: null };
    webSolverFactory(solvers);
    var responses = requests.map(function (request) {
        if (request.type !== 'n' && request.type !== 'sig') {
            return { type: 'error', error: 'Unknown request type: ' + request.type };
        }
        var solver = solvers[request.type];
        if (!solver) {
            return { type: 'error', error: 'Failed to extract ' + request.type + ' function' };
        }
        try {
            var data = {};
            for (var i = 0; i < request.challenges.length; i++) {
                data[request.challenges[i]] = solver(request.challenges[i]);
            }
            return { type: 'result', data: data };
        } catch (error) {
            return { type: 'error', error: error instanceof Error ? error.message + '\n' + error.stack : '' + error };
        }
    });
    return { type: 'result', responses: responses };
};
"ok";
"#;

extern "C" {
    fn rt_js_new(mem_limit: usize, stack_limit: usize) -> *mut c_void;
    fn rt_js_free(handle: *mut c_void);
    fn rt_js_set_global_str(handle: *mut c_void, name: *const c_char, val: *const c_char, val_len: usize) -> c_int;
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

// Guarded by a Mutex inside PlayerDecipherer; never shared concurrently across threads.
unsafe impl Send for QuickJsRuntime {}

impl QuickJsRuntime {
    fn new() -> Result<Self> {
        // 48 MB cap allows meriyah AST parsing of ~2 MB YouTube base.js on ARMv7,
        // and drops to a few MB right after preprocessing & GC.
        let handle = unsafe { rt_js_new(48 * 1024 * 1024, 2 * 1024 * 1024) };
        if handle.is_null() {
            return Err(Error::Api("QuickJS-NG runtime init failed".into()));
        }
        Ok(Self { handle })
    }

    fn set_global_str(&mut self, name: &str, val: &str) -> Result<()> {
        let cname = CString::new(name).map_err(|_| Error::Api("Invalid JS global name".into()))?;
        let rc = unsafe {
            rt_js_set_global_str(self.handle, cname.as_ptr(), val.as_ptr() as *const c_char, val.len())
        };
        if rc != 0 {
            return Err(Error::Api(format!("Failed to set JS global {}", name)));
        }
        Ok(())
    }

    fn clear_global(&mut self, name: &str) {
        if let Ok(cname) = CString::new(name) {
            unsafe { rt_js_clear_global(self.handle, cname.as_ptr()) };
        }
    }

    fn eval(&mut self, code: &str, timeout_ms: u32) -> Result<String> {
        let mut is_err: c_int = 1;
        let ptr = unsafe {
            rt_js_eval_str(
                self.handle,
                code.as_ptr() as *const c_char,
                code.len(),
                timeout_ms as c_uint,
                &mut is_err,
            )
        };
        if ptr.is_null() {
            return Err(Error::Api("QuickJS-NG eval returned NULL".into()));
        }
        let s = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        unsafe { rt_js_free_str(ptr) };
        if is_err != 0 {
            return Err(Error::Api(format!("QuickJS-NG error: {}", s)));
        }
        Ok(s)
    }

    fn load_ejs_bundle(&mut self) -> Result<()> {
        self.eval(EJS_POLYFILL, 5000)?;
        self.eval(EJS_MERIYAH, 10000)?;
        self.eval(EJS_ASTRING, 5000)?;
        self.eval(EJS_CORE, 5000)?;
        Ok(())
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

struct SolverState {
    rt: Option<QuickJsRuntime>,
    player_url: Option<String>,
    sts: Option<u64>,
    loaded: bool,
}

pub struct PlayerDecipherer {
    state: Mutex<SolverState>,
}

impl PlayerDecipherer {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(SolverState {
                rt: None,
                player_url: None,
                sts: None,
                loaded: false,
            }),
        }
    }

    pub fn invalidate(&self) {
        if let Ok(mut g) = self.state.lock() {
            g.rt = None;
            g.player_url = None;
            g.sts = None;
            g.loaded = false;
        }
    }

    /// Ensures the current YouTube `base.js` player script is fetched, preprocessed via
    /// `yt-dlp-ejs` in QuickJS-NG, and returns its `signatureTimestamp` (`sts`).
    pub fn ensure_ready(&self, http: &dyn HttpClient) -> Result<Option<u64>> {
        {
            let g = self.state.lock().map_err(|_| Error::Api("Decipher lock poisoned".into()))?;
            if g.loaded && g.rt.is_some() {
                return Ok(g.sts);
            }
        }

        let player_url = resolve_player_url(http)?;
        rusttube_core::rt_info!("decipher", "fetching player base.js url={}", player_url);
        let req = HttpRequest::get(&player_url)
            .with_header(
                "User-Agent",
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            )
            .with_timeout_ms(15000);
        let resp = http.execute(&req)?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(Error::HttpStatus {
                status: resp.status,
                body: format!("Failed to fetch base.js ({})", resp.status),
            });
        }
        let js_source = resp.text()?;
        let sts = extract_signature_timestamp(&js_source);
        rusttube_core::rt_info!(
            "decipher",
            "downloaded base.js ({}B) sts={:?}, initializing QuickJS-NG + yt-dlp-ejs",
            js_source.len(),
            sts
        );

        let mut rt = QuickJsRuntime::new()?;
        rt.load_ejs_bundle()?;
        rt.set_global_str("webPlayerSource", &js_source)?;
        let preprocess_script = r#"
            var webPreprocessedPlayer;
            (function () {
                var output = jsc({ type: "player", player: webPlayerSource, requests: [], output_preprocessed: true });
                webPreprocessedPlayer = output.preprocessed_player;
                delete output.preprocessed_player;
                return JSON.stringify(output);
            })();
        "#;
        let pre_res = rt.eval(preprocess_script, 25000);
        rt.clear_global("webPlayerSource");
        let pre_json = pre_res?;
        rusttube_core::rt_debug!("decipher", "ejs preprocess output={}", pre_json);

        let load_script = format!(
            "if (typeof webPreprocessedPlayer !== 'string' || !webPreprocessedPlayer.length) {{ throw new Error('empty preprocessed player'); }}\n\
             var webSolverFactory = new Function('_result', webPreprocessedPlayer);\n{}",
            SOLVE_FUNCTION_SCRIPT
        );
        let load_res = rt.eval(&load_script, 10000);
        rt.clear_global("webPreprocessedPlayer");
        load_res?;

        rusttube_core::rt_info!("decipher", "QuickJS-NG solver ready (sts={:?})", sts);
        let mut g = self.state.lock().map_err(|_| Error::Api("Decipher lock poisoned".into()))?;
        g.rt = Some(rt);
        g.player_url = Some(player_url);
        g.sts = sts;
        g.loaded = true;
        Ok(sts)
    }

    /// Batch-solves unique `n` and `sig` challenges in a single QuickJS-NG invocation.
    pub fn solve_batch(
        &self,
        http: &dyn HttpClient,
        n_challenges: &[String],
        sig_challenges: &[String],
    ) -> Result<(HashMap<String, String>, HashMap<String, String>)> {
        if n_challenges.is_empty() && sig_challenges.is_empty() {
            return Ok((HashMap::new(), HashMap::new()));
        }
        self.ensure_ready(http)?;

        let mut req_arr = Vec::new();
        if !n_challenges.is_empty() {
            let arr: Vec<JsonValue> = n_challenges.iter().map(|s| JsonValue::String(s.clone())).collect();
            req_arr.push(JsonValue::object(vec![
                ("type", JsonValue::String("n".into())),
                ("challenges", JsonValue::Array(arr)),
            ]));
        }
        if !sig_challenges.is_empty() {
            let arr: Vec<JsonValue> = sig_challenges.iter().map(|s| JsonValue::String(s.clone())).collect();
            req_arr.push(JsonValue::object(vec![
                ("type", JsonValue::String("sig".into())),
                ("challenges", JsonValue::Array(arr)),
            ]));
        }
        let req_json = JsonValue::Array(req_arr).to_json_string();
        let script = format!("JSON.stringify(webSolveLoaded({}));", req_json);

        let raw_out = {
            let mut g = self.state.lock().map_err(|_| Error::Api("Decipher lock poisoned".into()))?;
            let rt = g.rt.as_mut().ok_or_else(|| Error::Api("QuickJS-NG runtime not initialized".into()))?;
            rt.eval(&script, 10000)?
        };

        let parsed = JsonValue::parse(&raw_out)?;
        let mut n_map = HashMap::new();
        let mut s_map = HashMap::new();

        let mut req_types: Vec<&str> = Vec::new();
        if !n_challenges.is_empty() { req_types.push("n"); }
        if !sig_challenges.is_empty() { req_types.push("sig"); }

        if let Some(responses) = parsed.get("responses").and_then(JsonValue::as_array) {
            for (idx, resp) in responses.iter().enumerate() {
                let kind = req_types.get(idx).copied().unwrap_or("");
                if resp.get("type").and_then(JsonValue::as_str) != Some("result") {
                    let err_msg = resp.get("error").and_then(JsonValue::as_str).unwrap_or("unknown");
                    rusttube_core::rt_warn!("decipher", "solver {} challenge error: {}", kind, err_msg);
                    continue;
                }
                if let Some(data) = resp.get("data").and_then(JsonValue::as_object) {
                    let target = if kind == "n" { &mut n_map } else { &mut s_map };
                    for (k, v) in data {
                        if let Some(solved) = v.as_str() {
                            target.insert(k.clone(), solved.to_string());
                        }
                    }
                }
            }
        }
        Ok((n_map, s_map))
    }

    /// Deciphers `n=` and `signatureCipher` across all `formats` and `adaptiveFormats`
    /// inside a `/youtubei/v1/player` JSON response in-place, turning ciphered formats into
    /// direct playable `url` entries and rewriting throttled/403 `n=` query parameters.
    pub fn decipher_player_json(&self, http: &dyn HttpClient, root: &mut JsonValue) -> Result<usize> {
        let mut n_set: HashSet<String> = HashSet::new();
        let mut s_set: HashSet<String> = HashSet::new();
        let mut parsed_ciphers: Vec<(String, usize, String, String, String)> = Vec::new();

        if let Some(sd) = root.get("streamingData") {
            for key in ["formats", "adaptiveFormats"] {
                if let Some(arr) = sd.get(key).and_then(JsonValue::as_array) {
                    for (idx, f) in arr.iter().enumerate() {
                        if let Some(url) = f.get("url").and_then(JsonValue::as_str) {
                            if let Some(n) = extract_query_param(url, "n") {
                                n_set.insert(n);
                            }
                        } else if let Some(cipher) = f
                            .get("signatureCipher")
                            .or_else(|| f.get("cipher"))
                            .and_then(JsonValue::as_str)
                        {
                            if let Some((base_url, s_val, sp)) = parse_signature_cipher(cipher) {
                                if let Some(n) = extract_query_param(&base_url, "n") {
                                    n_set.insert(n);
                                }
                                if !s_val.is_empty() {
                                    s_set.insert(s_val.clone());
                                }
                                parsed_ciphers.push((key.to_string(), idx, base_url, s_val, sp));
                            }
                        }
                    }
                }
            }
        }

        if n_set.is_empty() && s_set.is_empty() {
            return Ok(0);
        }

        let n_list: Vec<String> = n_set.into_iter().collect();
        let s_list: Vec<String> = s_set.into_iter().collect();
        let (n_map, s_map) = self.solve_batch(http, &n_list, &s_list)?;

        let mut cipher_lookup: HashMap<(&str, usize), (&str, &str, &str)> = HashMap::new();
        for (k, idx, u, s, sp) in &parsed_ciphers {
            cipher_lookup.insert((k.as_str(), *idx), (u.as_str(), s.as_str(), sp.as_str()));
        }

        let mut transformed = 0usize;
        let root_map = match root {
            JsonValue::Object(ref mut m) => m,
            _ => return Ok(0),
        };
        if let Some(JsonValue::Object(ref mut sd_map)) = root_map.get_mut("streamingData") {
            for key in ["formats", "adaptiveFormats"] {
                if let Some(JsonValue::Array(ref mut arr)) = sd_map.get_mut(key) {
                    for (idx, f) in arr.iter_mut().enumerate() {
                        if let JsonValue::Object(ref mut f_map) = f {
                            if let Some(JsonValue::String(orig_url)) = f_map.get("url").cloned() {
                                if let Some(n) = extract_query_param(&orig_url, "n") {
                                    if let Some(solved_n) = n_map.get(&n) {
                                        let new_url = replace_or_append_query_param(&orig_url, "n", solved_n);
                                        f_map.insert("url".into(), JsonValue::String(new_url));
                                        transformed += 1;
                                    }
                                }
                            } else if let Some(&(base_url, s_val, sp)) = cipher_lookup.get(&(key, idx)) {
                                let mut new_url = base_url.to_string();
                                if let Some(solved_s) = s_map.get(s_val) {
                                    new_url = replace_or_append_query_param(&new_url, sp, solved_s);
                                }
                                if let Some(n) = extract_query_param(&new_url, "n") {
                                    if let Some(solved_n) = n_map.get(&n) {
                                        new_url = replace_or_append_query_param(&new_url, "n", solved_n);
                                    }
                                }
                                if s_val.is_empty() || s_map.contains_key(s_val) {
                                    f_map.insert("url".into(), JsonValue::String(new_url));
                                    transformed += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        rusttube_core::rt_info!(
            "decipher",
            "deciphered {} stream URLs (unique n={}, s={})",
            transformed,
            n_map.len(),
            s_map.len()
        );
        Ok(transformed)
    }
}

/// Resolves YouTube's active `base.js` URL from `iframe_api` or `/tv`, normalizing away `-tcl`
/// (SmartTube `WebPlayerDataExtractor.kt` + `PlayerUrlResolver.java`).
fn resolve_player_url(http: &dyn HttpClient) -> Result<String> {
    let ua = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

    // Fast path: https://www.youtube.com/iframe_api (~900 bytes, contains exact player hash)
    let iframe_req = HttpRequest::get(concat!("https:", "/", "/www.youtube.com/iframe_api"))
        .with_header("User-Agent", ua)
        .with_timeout_ms(8000);
    if let Ok(resp) = http.execute(&iframe_req) {
        if resp.status >= 200 && resp.status < 300 {
            if let Ok(body) = resp.text() {
                if let Some(url) = extract_player_url_from_iframe_api(&body) {
                    return Ok(url);
                }
            }
        }
    }

    // Fallback: https://www.youtube.com/tv
    let tv_req = HttpRequest::get(concat!("https:", "/", "/www.youtube.com/tv"))
        .with_header(
            "User-Agent",
            "Mozilla/5.0 (DirectFB; Linux x86_64) Cobalt/4.13031-qa (unlike Gecko) Starboard/1",
        )
        .with_timeout_ms(10000);
    let resp = http.execute(&tv_req)?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(Error::HttpStatus {
            status: resp.status,
            body: format!("Failed to resolve player URL ({})", resp.status),
        });
    }
    let html = resp.text()?;
    extract_player_url_from_html(&html)
        .ok_or_else(|| Error::Api("Could not locate YouTube base.js URL".into()))
}

pub fn extract_player_url_from_iframe_api(body: &str) -> Option<String> {
    // Matches: https:\/\/www.youtube.com\/s\/player\/<hash>\/www-widgetapi.vflset\/www-widgetapi.js
    let marker = "/s/player/";
    let clean = body.replace("\\/", "/");
    let start = clean.find(marker)?;
    let rest = &clean[start + marker.len()..];
    let slash = rest.find('/')?;
    let hash = &rest[..slash];
    if hash.len() >= 6 && hash.len() <= 16 && hash.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Some(format!(
            "{}/s/player/{}/player_ias.vflset/en_US/base.js",
            concat!("https:", "/", "/www.youtube.com"),
            hash
        ));
    }
    None
}

pub fn extract_player_url_from_html(html: &str) -> Option<String> {
    let clean = html.replace("\\/", "/");
    let marker = "/s/player/";
    let mut search_from = 0usize;
    while let Some(pos) = clean[search_from..].find(marker) {
        let abs = search_from + pos;
        let rest = &clean[abs..];
        let end = rest
            .find(|c: char| c == '"' || c == '\'' || c == '<' || c == '>' || c.is_whitespace())
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        if candidate.ends_with(".js") {
            return Some(normalize_player_url(candidate));
        }
        search_from = abs + marker.len();
    }
    None
}

pub fn normalize_player_url(raw: &str) -> String {
    let mut path = raw.replace("-tcl", "");
    if let Some(pos) = path.find("/tv-player-") {
        path = format!("{}/player_ias.vflset/en_US/base.js", &path[..pos]);
    }
    if path.starts_with("http://") || path.starts_with("https://") {
        path
    } else {
        format!("{}{}", concat!("https:", "/", "/www.youtube.com"), path)
    }
}

pub fn extract_signature_timestamp(js: &str) -> Option<u64> {
    let marker = "signatureTimestamp:";
    let pos = js.find(marker)?;
    let rest = js[pos + marker.len()..].trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u64>().ok()
    }
}

pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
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

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn parse_signature_cipher(cipher: &str) -> Option<(String, String, String)> {
    let mut url = None;
    let mut s = String::new();
    let mut sp = "sig".to_string();
    for pair in cipher.split('&') {
        if let Some(eq) = pair.find('=') {
            let k = &pair[..eq];
            let v = url_decode(&pair[eq + 1..]);
            match k {
                "url" => url = Some(v),
                "s" => s = v,
                "sp" if !v.is_empty() => sp = v,
                _ => {}
            }
        }
    }
    Some((url?, s, sp))
}

pub fn extract_query_param(url: &str, key: &str) -> Option<String> {
    let q_pos = url.find('?')?;
    let query = &url[q_pos + 1..];
    for pair in query.split('&') {
        if let Some(eq) = pair.find('=') {
            if &pair[..eq] == key {
                return Some(url_decode(&pair[eq + 1..]));
            }
        }
    }
    None
}

pub fn replace_or_append_query_param(url: &str, key: &str, new_val: &str) -> String {
    let enc_val = url_encode(new_val);
    if let Some(q_pos) = url.find('?') {
        let base = &url[..q_pos];
        let query = &url[q_pos + 1..];
        let mut found = false;
        let mut parts: Vec<String> = Vec::new();
        for pair in query.split('&') {
            if let Some(eq) = pair.find('=') {
                if &pair[..eq] == key {
                    parts.push(format!("{}={}", key, enc_val));
                    found = true;
                    continue;
                }
            }
            if !pair.is_empty() {
                parts.push(pair.to_string());
            }
        }
        if !found {
            parts.push(format!("{}={}", key, enc_val));
        }
        format!("{}?{}", base, parts.join("&"))
    } else {
        format!("{}?{}={}", url, key, enc_val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quickjs_boots_and_loads_ejs_solver() {
        let mut rt = QuickJsRuntime::new().expect("QuickJS-NG init");
        rt.load_ejs_bundle().expect("yt-dlp-ejs load");
        let typeof_jsc = rt.eval("typeof jsc", 2000).expect("typeof jsc");
        assert_eq!(typeof_jsc, "function");
    }

    #[test]
    fn test_extract_sts_and_normalize_player_url() {
        assert_eq!(
            extract_signature_timestamp("foo:{signatureTimestamp:20522,bar:1}"),
            Some(20522)
        );
        assert_eq!(
            extract_player_url_from_iframe_api(
                r#"var scriptUrl = 'https:\/\/www.youtube.com\/s\/player\/69b31e11\/www-widgetapi.vflset\/www-widgetapi.js';"#
            ),
            Some("https://www.youtube.com/s/player/69b31e11/player_ias.vflset/en_US/base.js".to_string())
        );
        assert_eq!(
            normalize_player_url("/s/player/69b31e11/tv-player-es6-tcl.vflset/tv-player-es6-tcl.js"),
            "https://www.youtube.com/s/player/69b31e11/player_ias.vflset/en_US/base.js"
        );
    }

    #[test]
    fn test_parse_signature_cipher_and_query_rewrite() {
        let cipher = "s=abc%2F123&sp=sig&url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback%3Fid%3D1%26n%3DoldN";
        let (url, s, sp) = parse_signature_cipher(cipher).expect("parse cipher");
        assert_eq!(s, "abc/123");
        assert_eq!(sp, "sig");
        assert_eq!(extract_query_param(&url, "n"), Some("oldN".to_string()));
        let rewritten = replace_or_append_query_param(&url, "n", "newN");
        assert_eq!(extract_query_param(&rewritten, "n"), Some("newN".to_string()));
        let with_sig = replace_or_append_query_param(&rewritten, &sp, "solvedSig");
        assert_eq!(extract_query_param(&with_sig, "sig"), Some("solvedSig".to_string()));
    }
}
