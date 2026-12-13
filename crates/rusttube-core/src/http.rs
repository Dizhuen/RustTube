//! Pluggable HTTP client abstraction + dynamic `libcurl.so.4` FFI backend for LG webOS 3.5 & Linux.

use crate::error::{Error, Result};
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::os::raw::{c_char, c_int, c_long, c_ulong};
use std::sync::Mutex;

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
    pub fn post_json(url: impl Into<String>, body: String) -> Self {
        Self {
            method: HttpMethod::Post, url: url.into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: Some(body.into_bytes()), timeout_ms: 15_000,
        }
    }
    pub fn with_header(mut self, k: impl Into<String>, v: impl Into<String>) -> Self { self.headers.push((k.into(), v.into())); self }
    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self { self.timeout_ms = timeout_ms; self }
}

#[derive(Debug, Clone)]
pub struct HttpResponse { pub status: u16, pub body: Vec<u8> }

impl HttpResponse {
    pub fn text(&self) -> Result<String> { String::from_utf8(self.body.clone()).map_err(|e| Error::Network(e.to_string())) }
}

pub trait HttpClient: Send + Sync { fn execute(&self, req: &HttpRequest) -> Result<HttpResponse>; }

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
pub struct MockHttpClient { routes: Mutex<HashMap<String, HttpResponse>> }

impl MockHttpClient {
    pub fn new() -> Self { Self::default() }
    pub fn stub(&self, url_substring: impl Into<String>, status: u16, body: impl Into<Vec<u8>>) {
        self.routes.lock().unwrap().insert(url_substring.into(), HttpResponse { status, body: body.into() });
    }
}

impl HttpClient for MockHttpClient {
    fn execute(&self, req: &HttpRequest) -> Result<HttpResponse> {
        for (needle, resp) in self.routes.lock().unwrap().iter() {
            if req.url.contains(needle.as_str()) { return Ok(resp.clone()); }
        }
        Err(Error::NotFound(format!("No mock route for {}", req.url)))
    }
}

pub struct CurlHttpClient {
    _lib: *mut c_void,
    easy_init: unsafe extern "C" fn() -> *mut c_void,
    easy_cleanup: unsafe extern "C" fn(*mut c_void),
    easy_setopt_ptr: unsafe extern "C" fn(*mut c_void, c_int, *const c_void) -> c_int,
    easy_setopt_long: unsafe extern "C" fn(*mut c_void, c_int, c_long) -> c_int,
    easy_perform: unsafe extern "C" fn(*mut c_void) -> c_int,
    easy_getinfo_long: unsafe extern "C" fn(*mut c_void, c_int, *mut c_long) -> c_int,
    slist_append: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    slist_free_all: unsafe extern "C" fn(*mut c_void),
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
            let _ = global_init(3);
            Ok(Self {
                _lib: handle,
                easy_init: load_sym!("curl_easy_init", unsafe extern "C" fn() -> *mut c_void),
                easy_cleanup: load_sym!("curl_easy_cleanup", unsafe extern "C" fn(*mut c_void)),
                easy_setopt_ptr: load_sym!("curl_easy_setopt", unsafe extern "C" fn(*mut c_void, c_int, *const c_void) -> c_int),
                easy_setopt_long: load_sym!("curl_easy_setopt", unsafe extern "C" fn(*mut c_void, c_int, c_long) -> c_int),
                easy_perform: load_sym!("curl_easy_perform", unsafe extern "C" fn(*mut c_void) -> c_int),
                easy_getinfo_long: load_sym!("curl_easy_getinfo", unsafe extern "C" fn(*mut c_void, c_int, *mut c_long) -> c_int),
                slist_append: load_sym!("curl_slist_append", unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void),
                slist_free_all: load_sym!("curl_slist_free_all", unsafe extern "C" fn(*mut c_void)),
            })
        }
    }
}

impl HttpClient for CurlHttpClient {
    fn execute(&self, req: &HttpRequest) -> Result<HttpResponse> {
        unsafe {
            let curl = (self.easy_init)();
            if curl.is_null() { return Err(Error::Network("curl_easy_init null".into())); }
            let c_url = CString::new(req.url.as_str()).map_err(|_| Error::Network("NUL in URL".into()))?;
            let has_custom_ua = req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("User-Agent"));
            let c_ua = CString::new("Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/114.0.0.0 Safari/537.36 Cobalt/24.lts.13").unwrap();
            (self.easy_setopt_ptr)(curl, 10002, c_url.as_ptr() as *const c_void);
            if !has_custom_ua { (self.easy_setopt_ptr)(curl, 10018, c_ua.as_ptr() as *const c_void); }
            (self.easy_setopt_long)(curl, 52, 1);
            let c_enc = CString::new("").unwrap();
            (self.easy_setopt_ptr)(curl, 10102, c_enc.as_ptr() as *const c_void);
            (self.easy_setopt_long)(curl, 99, 1);
            (self.easy_setopt_long)(curl, 64, 0);
            (self.easy_setopt_long)(curl, 81, 0);
            (self.easy_setopt_long)(curl, 155, req.timeout_ms as c_long);
            (self.easy_setopt_long)(curl, 156, 8_000 as c_long);
            let mut slist: *mut c_void = std::ptr::null_mut();
            for (k, v) in &req.headers {
                if let Ok(line) = CString::new(format!("{}: {}", k, v)) { slist = (self.slist_append)(slist, line.as_ptr()); }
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
            (self.easy_cleanup)(curl);
            if code != 0 { return Err(Error::Network(format!("libcurl error {}", code as c_ulong))); }
            Ok(HttpResponse { status: status as u16, body: response_body })
        }
    }
}
