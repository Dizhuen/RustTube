//! Pluggable HTTP client abstraction + dynamic `libcurl.so.4` FFI backend with
//! connection pooling (keep-alive), automatic poisoning eviction on HTTP 4xx/5xx,
//! low-speed stall detection, and TLS certificate verification (Mozilla CA bundle).

use crate::error::{Error, Result};
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::os::raw::{c_char, c_int, c_long, c_ulong};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once};

static CURL_GLOBAL_INIT_ONCE: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod { Get, Post }

#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout_ms: u64,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self { method: HttpMethod::Get, url: url.into(), headers: Vec::new(), body: None, timeout_ms: 15_000 }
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
        }
    }
    pub fn post_json(url: impl Into<String>, body: String) -> Self {
        Self {
            method: HttpMethod::Post,
            url: url.into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: Some(body.into_bytes()),
            timeout_ms: 15_000,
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
}

#[derive(Debug, Clone)]
pub struct HttpResponse { pub status: u16, pub body: Vec<u8> }

impl HttpResponse {
    pub fn text(&self) -> Result<String> {
        String::from_utf8(self.body.clone()).map_err(|e| Error::Network(e.to_string()))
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

pub struct CurlHttpClient {
    _lib: *mut c_void,
    easy_init: unsafe extern "C" fn() -> *mut c_void,
    easy_reset: Option<unsafe extern "C" fn(*mut c_void)>,
    easy_cleanup: unsafe extern "C" fn(*mut c_void),
    easy_setopt_ptr: unsafe extern "C" fn(*mut c_void, c_int, *const c_void) -> c_int,
    easy_setopt_long: unsafe extern "C" fn(*mut c_void, c_int, c_long) -> c_int,
    easy_perform: unsafe extern "C" fn(*mut c_void) -> c_int,
    easy_getinfo_long: unsafe extern "C" fn(*mut c_void, c_int, *mut c_long) -> c_int,
    slist_append: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    slist_free_all: unsafe extern "C" fn(*mut c_void),
    pool: Mutex<Vec<PooledHandle>>,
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

unsafe extern "C" fn curl_write_cb(ptr: *const u8, size: usize, nmemb: usize, userdata: *mut c_void) -> usize {
    let total = size.saturating_mul(nmemb);
    if ptr.is_null() || userdata.is_null() { return 0; }
    let buf = &mut *(userdata as *mut Vec<u8>);
    buf.extend_from_slice(std::slice::from_raw_parts(ptr, total));
    total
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

fn sanitize_url_for_log(url: &str) -> String {
    let base = match url.find('?') {
        Some(q) => &url[..q],
        None => url,
    };
    if base.len() > 110 {
        format!("{}...", &base[..107])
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
            Ok(Self {
                _lib: handle,
                easy_init: load_sym!("curl_easy_init", unsafe extern "C" fn() -> *mut c_void),
                easy_reset,
                easy_cleanup: load_sym!("curl_easy_cleanup", unsafe extern "C" fn(*mut c_void)),
                easy_setopt_ptr: load_sym!("curl_easy_setopt", unsafe extern "C" fn(*mut c_void, c_int, *const c_void) -> c_int),
                easy_setopt_long: load_sym!("curl_easy_setopt", unsafe extern "C" fn(*mut c_void, c_int, c_long) -> c_int),
                easy_perform: load_sym!("curl_easy_perform", unsafe extern "C" fn(*mut c_void) -> c_int),
                easy_getinfo_long: load_sym!("curl_easy_getinfo", unsafe extern "C" fn(*mut c_void, c_int, *mut c_long) -> c_int),
                slist_append: load_sym!("curl_slist_append", unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void),
                slist_free_all: load_sym!("curl_slist_free_all", unsafe extern "C" fn(*mut c_void)),
                pool: Mutex::new(Vec::new()),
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
        crate::rt_info!("http", "reset_connections: flushed {} pooled curl handles (gen={})", dropped, new_gen);
    }

    fn execute(&self, req: &HttpRequest) -> Result<HttpResponse> {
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
            (self.easy_setopt_ptr)(curl, 10010, err_buf.as_mut_ptr() as *const c_void); // CURLOPT_ERRORBUFFER
            let has_custom_ua = req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("User-Agent"));
            let c_ua = CString::new("Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/114.0.0.0 Safari/537.36 Cobalt/24.lts.13").unwrap();
            (self.easy_setopt_ptr)(curl, 10002, c_url.as_ptr() as *const c_void); // CURLOPT_URL
            if !has_custom_ua {
                (self.easy_setopt_ptr)(curl, 10018, c_ua.as_ptr() as *const c_void); // CURLOPT_USERAGENT
            }
            (self.easy_setopt_long)(curl, 52, 1);                                 // CURLOPT_FOLLOWLOCATION
            (self.easy_setopt_long)(curl, 68, 10);                                // CURLOPT_MAXREDIRS
            let c_enc = CString::new("").unwrap();
            (self.easy_setopt_ptr)(curl, 10102, c_enc.as_ptr() as *const c_void); // CURLOPT_ACCEPT_ENCODING
            (self.easy_setopt_long)(curl, 99, 1);                                 // CURLOPT_NOSIGNAL
            (self.easy_setopt_long)(curl, 213, 1);                                // CURLOPT_TCP_KEEPALIVE
            // Only apply low-speed abort on longer transfers; tiny probes (<= 5s) rely on CURLOPT_TIMEOUT_MS.
            if req.timeout_ms >= 8_000 {
                (self.easy_setopt_long)(curl, 19, 1_024);                         // CURLOPT_LOW_SPEED_LIMIT (1 KB/s)
                (self.easy_setopt_long)(curl, 20, 8);                             // CURLOPT_LOW_SPEED_TIME (8 s)
            }
            if let Some(ref ca) = self.ca_bundle {
                (self.easy_setopt_ptr)(curl, 10065, ca.as_ptr() as *const c_void); // CURLOPT_CAINFO
                (self.easy_setopt_long)(curl, 64, 1);                              // CURLOPT_SSL_VERIFYPEER
                (self.easy_setopt_long)(curl, 81, 2);                              // CURLOPT_SSL_VERIFYHOST
            } else {
                (self.easy_setopt_long)(curl, 64, 1);
                (self.easy_setopt_long)(curl, 81, 2);
            }
            (self.easy_setopt_long)(curl, 155, req.timeout_ms as c_long);         // CURLOPT_TIMEOUT_MS
            let connect_ms = req.timeout_ms.min(8_000) as c_long;
            (self.easy_setopt_long)(curl, 156, connect_ms);                       // CURLOPT_CONNECTTIMEOUT_MS
            let mut slist: *mut c_void = std::ptr::null_mut();
            let mut has_expect = false;
            for (k, v) in &req.headers {
                if k.eq_ignore_ascii_case("Expect") {
                    has_expect = true;
                }
                if let Ok(line) = CString::new(format!("{}: {}", k, v)) {
                    slist = (self.slist_append)(slist, line.as_ptr());
                }
            }
            if req.method == HttpMethod::Post && !has_expect {
                let c_no_expect = CString::new("Expect:").unwrap();
                slist = (self.slist_append)(slist, c_no_expect.as_ptr());
            }
            if !slist.is_null() { (self.easy_setopt_ptr)(curl, 10023, slist); }
            if req.method == HttpMethod::Post {
                (self.easy_setopt_long)(curl, 47, 1);
                if let Some(body) = &req.body {
                    (self.easy_setopt_ptr)(curl, 10015, body.as_ptr() as *const c_void);
                    (self.easy_setopt_long)(curl, 60, body.len() as c_long);
                }
            }
            let mut response_body: Vec<u8> = Vec::new();
            (self.easy_setopt_ptr)(curl, 20011, curl_write_cb as *const c_void);
            (self.easy_setopt_ptr)(curl, 10001, (&mut response_body as *mut Vec<u8>) as *const c_void);
            let code = (self.easy_perform)(curl);
            let mut status: c_long = 0;
            let _ = (self.easy_getinfo_long)(curl, 0x200002, &mut status);
            if !slist.is_null() { (self.slist_free_all)(slist); }
            let elapsed_ms = t0.elapsed().as_millis();
            if code == 0 {
                let status_u16 = status as u16;
                if should_recycle_handle_for_status(status_u16) {
                    self.release_handle(curl, pool_gen);
                    crate::rt_debug!("http", "{} {} -> {} ({}B, {}ms)", method_s, url_log, status_u16, response_body.len(), elapsed_ms);
                } else {
                    (self.easy_cleanup)(curl);
                    crate::rt_warn!("http", "{} {} -> HTTP {} ({}B, {}ms) [handle evicted]", method_s, url_log, status_u16, response_body.len(), elapsed_ms);
                }
                Ok(HttpResponse { status: status_u16, body: response_body })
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
}
