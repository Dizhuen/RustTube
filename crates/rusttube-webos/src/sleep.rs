//! Hardware LG webOS 3.5 Sleep Mode controller via native Luna Service 2 FFI
//! (`libluna-service2.so.3` + `libglib-2.0.so.0`, zero `fork()`/`Command::new("luna-send")`).
//!
//! Controls real TV picture hardware parameters (affects both Starfish video plane and UI):
//! - Screen color filters (Warm W40, Night Red W50, true 0-saturation B&W, Warm B&W)
//! - Hardware backlight ceiling (`brightness_cap`)
//! - Static video brightness lock (`fixed_video_brightness`): disables dynamic contrast,
//!   auto energy-saving, local dimming, and motion eye care, and locks backlight/contrast/brightness
//!   to constant levels so LED backlight heat never fluctuates (eliminates plastic chassis creaking).
//! - Volume ceiling (`volume_cap`) via `com.webos.audio/getVolume` + `setVolume`.
//! - Persists original TV picture settings to `<data_dir>/sleep_tv_backup.json` before the first
//!   `setSystemSettings` call so a crash/OOM never leaves TV picture settings altered permanently.

use rusttube_core::config::SleepModeConfig;
use rusttube_core::json::JsonValue;
use rusttube_core::models::SleepScreenFilter;
use rusttube_core::storage::atomic_write_private;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

const PICTURE_KEYS: [&str; 10] = [
    "backlight",
    "contrast",
    "brightness",
    "color",
    "colorTemperature",
    "eyeComfortMode",
    "dynamicContrast",
    "energySaving",
    "localDimming",
    "motionEyeCare",
];

const LUNA_CALL_TIMEOUT_MS: u64 = 800;
pub const SLEEP_BACKUP_FILENAME: &str = "sleep_tv_backup.json";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavedTvPicture {
    pub values: BTreeMap<String, String>,
}

impl SavedTvPicture {
    pub fn backlight_u8(&self) -> Option<u8> {
        self.values
            .get("backlight")
            .and_then(|s| s.trim().parse::<u8>().ok())
    }

    pub fn to_json_bytes(&self) -> Vec<u8> {
        let mut map: BTreeMap<String, JsonValue> = BTreeMap::new();
        for (k, v) in &self.values {
            map.insert(k.clone(), JsonValue::String(v.clone()));
        }
        JsonValue::Object(map).to_json_string().into_bytes()
    }

    pub fn from_json_str(raw: &str) -> Option<Self> {
        let parsed = JsonValue::parse(raw).ok()?;
        let obj = parsed.as_object()?;
        let mut out = SavedTvPicture::default();
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                if !s.is_empty() {
                    out.values.insert(k.clone(), s.to_string());
                }
            }
        }
        if out.values.is_empty() {
            None
        } else {
            Some(out)
        }
    }
}

#[derive(Default)]
struct SleepInner {
    saved: Option<SavedTvPicture>,
    applied: bool,
    backup_path: Option<PathBuf>,
}

enum SleepCmd {
    Apply(SleepModeConfig),
    EnforceVolumeCap(u8),
    RecoverBackup,
    RestoreSync(mpsc::SyncSender<()>),
    Shutdown,
}

struct SleepControllerShared {
    inner: Mutex<SleepInner>,
    tx: Mutex<Option<mpsc::Sender<SleepCmd>>>,
    vol_in_flight: AtomicBool,
}

#[derive(Clone)]
pub struct WebosSleepController {
    shared: Arc<SleepControllerShared>,
}

impl Default for WebosSleepController {
    fn default() -> Self {
        Self::new()
    }
}

impl WebosSleepController {
    pub fn new() -> Self {
        Self::create_with_backup(None)
    }

    pub fn with_backup_dir(data_dir: PathBuf) -> Self {
        let backup_path = data_dir.join(SLEEP_BACKUP_FILENAME);
        Self::create_with_backup(Some(backup_path))
    }

    fn create_with_backup(backup_path: Option<PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel::<SleepCmd>();
        let shared = Arc::new(SleepControllerShared {
            inner: Mutex::new(SleepInner {
                saved: None,
                applied: false,
                backup_path,
            }),
            tx: Mutex::new(Some(tx)),
            vol_in_flight: AtomicBool::new(false),
        });
        let worker_shared = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name("rt-webos-sleep".to_string())
            .spawn(move || sleep_worker_loop(worker_shared, rx));
        Self { shared }
    }

    /// Checks for a persisted `sleep_tv_backup.json` from a prior crashed session and
    /// restores original TV picture settings asynchronously on the dedicated sleep worker.
    pub fn recover_crash_backup_async(&self) {
        if let Ok(g) = self.shared.tx.lock() {
            if let Some(ref tx) = *g {
                let _ = tx.send(SleepCmd::RecoverBackup);
            }
        }
    }

    /// Applies (or restores if `cfg.enabled == false`) hardware TV Sleep Mode settings on the
    /// single persistent background worker thread.
    pub fn apply_async(&self, cfg: SleepModeConfig) {
        if let Ok(g) = self.shared.tx.lock() {
            if let Some(ref tx) = *g {
                let _ = tx.send(SleepCmd::Apply(cfg));
            }
        }
    }

    /// Periodic lightweight volume ceiling check while Sleep Mode is active.
    /// Coalesced via `vol_in_flight` so at most one check is ever queued/running.
    pub fn enforce_volume_cap_async(&self, cap: u8) {
        if cap == 0 {
            return;
        }
        if self
            .shared
            .vol_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let sent = if let Ok(g) = self.shared.tx.lock() {
            match g.as_ref() {
                Some(tx) => tx.send(SleepCmd::EnforceVolumeCap(cap)).is_ok(),
                None => false,
            }
        } else {
            false
        };
        if !sent {
            self.shared.vol_in_flight.store(false, Ordering::Release);
        }
    }

    /// Synchronous restore called when the app exits so original TV settings are never left modified.
    pub fn restore_sync(&self) {
        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
        let sent = if let Ok(g) = self.shared.tx.lock() {
            match g.as_ref() {
                Some(tx) => tx.send(SleepCmd::RestoreSync(done_tx)).is_ok(),
                None => false,
            }
        } else {
            false
        };
        if sent {
            let _ = done_rx.recv_timeout(Duration::from_millis(1200));
        } else if let Ok(mut guard) = self.shared.inner.lock() {
            restore_locked_with(&mut guard, &mut luna_call);
        }
    }
}

impl Drop for WebosSleepController {
    fn drop(&mut self) {
        // Only restore and shut down the worker when the last Arc reference is dropped.
        if Arc::strong_count(&self.shared) == 2 {
            // Count == 2 means only `self` and the worker thread hold `Arc<SleepControllerShared>`.
            self.restore_sync();
            if let Ok(mut g) = self.shared.tx.lock() {
                if let Some(tx) = g.take() {
                    let _ = tx.send(SleepCmd::Shutdown);
                }
            }
        }
    }
}

fn sleep_worker_loop(shared: Arc<SleepControllerShared>, rx: mpsc::Receiver<SleepCmd>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            SleepCmd::Apply(cfg) => {
                if let Ok(mut guard) = shared.inner.lock() {
                    apply_locked_with(&mut guard, &cfg, &mut luna_call);
                }
            }
            SleepCmd::EnforceVolumeCap(cap) => {
                let applied = shared
                    .inner
                    .lock()
                    .map(|g| g.applied)
                    .unwrap_or(false);
                if applied {
                    enforce_volume_cap_with(cap, &mut luna_call);
                }
                shared.vol_in_flight.store(false, Ordering::Release);
            }
            SleepCmd::RecoverBackup => {
                if let Ok(mut guard) = shared.inner.lock() {
                    recover_backup_locked_with(&mut guard, &mut luna_call);
                }
            }
            SleepCmd::RestoreSync(done_tx) => {
                if let Ok(mut guard) = shared.inner.lock() {
                    restore_locked_with(&mut guard, &mut luna_call);
                }
                let _ = done_tx.try_send(());
            }
            SleepCmd::Shutdown => break,
        }
    }
}

// ============================================================================
// Native Luna Service 2 + GLib FFI via dlopen/dlsym (zero fork / zero Command)
// ============================================================================

const RTLD_NOW: c_int = 2;
const RTLD_LOCAL: c_int = 0;

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[repr(C)]
struct LsErrorBuf {
    _data: [u64; 16],
}

impl LsErrorBuf {
    fn zeroed() -> Self {
        Self { _data: [0u64; 16] }
    }
}

type LsFilterFunc = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool;

type FnLsErrorInit = unsafe extern "C" fn(*mut LsErrorBuf);
type FnLsErrorFree = unsafe extern "C" fn(*mut LsErrorBuf);
type FnLsRegister =
    unsafe extern "C" fn(*const c_char, *mut *mut c_void, *mut LsErrorBuf) -> bool;
type FnLsRegisterPubPriv =
    unsafe extern "C" fn(*const c_char, *mut *mut c_void, bool, *mut LsErrorBuf) -> bool;
type FnLsUnregister = unsafe extern "C" fn(*mut c_void, *mut LsErrorBuf) -> bool;
type FnLsGmainContextAttach =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut LsErrorBuf) -> bool;
type FnLsCallOneReply = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *const c_char,
    LsFilterFunc,
    *mut c_void,
    *mut usize,
    *mut LsErrorBuf,
) -> bool;
type FnLsMessageGetPayload = unsafe extern "C" fn(*mut c_void) -> *const c_char;

type FnGMainContextNew = unsafe extern "C" fn() -> *mut c_void;
type FnGMainContextUnref = unsafe extern "C" fn(*mut c_void);
type FnGMainContextIteration = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

#[derive(Clone, Copy)]
struct LunaFfi {
    ls_error_init: FnLsErrorInit,
    ls_error_free: FnLsErrorFree,
    ls_register: Option<FnLsRegister>,
    ls_register_pub_priv: Option<FnLsRegisterPubPriv>,
    ls_unregister: FnLsUnregister,
    ls_gmain_context_attach: FnLsGmainContextAttach,
    ls_call_one_reply: FnLsCallOneReply,
    ls_message_get_payload: FnLsMessageGetPayload,
    g_main_context_new: FnGMainContextNew,
    g_main_context_unref: FnGMainContextUnref,
    g_main_context_iteration: FnGMainContextIteration,
}

static LUNA_FFI_CACHE: Mutex<Option<Option<LunaFfi>>> = Mutex::new(None);

unsafe fn load_sym<T: Copy>(handle: *mut c_void, name: &[u8]) -> Option<T> {
    let ptr = dlsym(handle, name.as_ptr() as *const c_char);
    if ptr.is_null() {
        None
    } else {
        Some(std::mem::transmute_copy(&ptr))
    }
}

fn try_load_luna_ffi() -> Option<LunaFfi> {
    let ls_libs: [&[u8]; 2] = [b"libluna-service2.so.3\0", b"libluna-service2.so\0"];
    let mut ls_handle = std::ptr::null_mut();
    for lib in &ls_libs {
        let h = unsafe { dlopen(lib.as_ptr() as *const c_char, RTLD_NOW | RTLD_LOCAL) };
        if !h.is_null() {
            ls_handle = h;
            break;
        }
    }
    if ls_handle.is_null() {
        return None;
    }

    let glib_libs: [&[u8]; 2] = [b"libglib-2.0.so.0\0", b"libglib-2.0.so\0"];
    let mut glib_handle = std::ptr::null_mut();
    for lib in &glib_libs {
        let h = unsafe { dlopen(lib.as_ptr() as *const c_char, RTLD_NOW | RTLD_LOCAL) };
        if !h.is_null() {
            glib_handle = h;
            break;
        }
    }
    if glib_handle.is_null() {
        return None;
    }

    unsafe {
        let ls_register: Option<FnLsRegister> = load_sym(ls_handle, b"LSRegister\0");
        let ls_register_pub_priv: Option<FnLsRegisterPubPriv> =
            load_sym(ls_handle, b"LSRegisterPubPriv\0");
        if ls_register.is_none() && ls_register_pub_priv.is_none() {
            return None;
        }
        Some(LunaFfi {
            ls_error_init: load_sym(ls_handle, b"LSErrorInit\0")?,
            ls_error_free: load_sym(ls_handle, b"LSErrorFree\0")?,
            ls_register,
            ls_register_pub_priv,
            ls_unregister: load_sym(ls_handle, b"LSUnregister\0")?,
            ls_gmain_context_attach: load_sym(ls_handle, b"LSGmainContextAttach\0")?,
            ls_call_one_reply: load_sym(ls_handle, b"LSCallOneReply\0")?,
            ls_message_get_payload: load_sym(ls_handle, b"LSMessageGetPayload\0")?,
            g_main_context_new: load_sym(glib_handle, b"g_main_context_new\0")?,
            g_main_context_unref: load_sym(glib_handle, b"g_main_context_unref\0")?,
            g_main_context_iteration: load_sym(glib_handle, b"g_main_context_iteration\0")?,
        })
    }
}

fn get_luna_ffi() -> Option<LunaFfi> {
    let mut guard = match LUNA_FFI_CACHE.lock() {
        Ok(g) => g,
        Err(_) => return None,
    };
    if let Some(cached) = *guard {
        return cached;
    }
    let loaded = try_load_luna_ffi();
    *guard = Some(loaded);
    loaded
}

struct LunaReplyCtx {
    get_payload: FnLsMessageGetPayload,
    reply: Option<String>,
    done: bool,
}

extern "C" fn luna_reply_callback(
    _sh: *mut c_void,
    msg: *mut c_void,
    user_data: *mut c_void,
) -> bool {
    if user_data.is_null() {
        return true;
    }
    let ctx = unsafe { &mut *(user_data as *mut LunaReplyCtx) };
    if !msg.is_null() {
        let p = unsafe { (ctx.get_payload)(msg) };
        if !p.is_null() {
            let text = unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() };
            ctx.reply = Some(text);
        }
    }
    ctx.done = true;
    true
}

fn luna_call(uri: &str, payload: &str) -> Option<JsonValue> {
    let ffi = get_luna_ffi()?;
    let c_uri = CString::new(uri).ok()?;
    let c_payload = CString::new(payload).ok()?;
    let c_app_id = CString::new("com.rusttube.app").ok()?;

    let gctx = unsafe { (ffi.g_main_context_new)() };
    if gctx.is_null() {
        return None;
    }

    let mut lserr = LsErrorBuf::zeroed();
    unsafe { (ffi.ls_error_init)(&mut lserr) };

    let mut sh: *mut c_void = std::ptr::null_mut();
    let mut registered = false;

    // Prefer private bus registration via LSRegisterPubPriv, fallback to public bus, then LSRegister.
    if let Some(reg_pp) = ffi.ls_register_pub_priv {
        if unsafe { reg_pp(c_app_id.as_ptr(), &mut sh, false, &mut lserr) } && !sh.is_null() {
            registered = true;
        } else {
            unsafe {
                (ffi.ls_error_free)(&mut lserr);
                (ffi.ls_error_init)(&mut lserr);
            }
            sh = std::ptr::null_mut();
            if unsafe { reg_pp(c_app_id.as_ptr(), &mut sh, true, &mut lserr) } && !sh.is_null() {
                registered = true;
            }
        }
    }
    if !registered {
        if let Some(reg) = ffi.ls_register {
            unsafe {
                (ffi.ls_error_free)(&mut lserr);
                (ffi.ls_error_init)(&mut lserr);
            }
            sh = std::ptr::null_mut();
            if unsafe { reg(std::ptr::null(), &mut sh, &mut lserr) } && !sh.is_null() {
                registered = true;
            }
        }
    }

    if !registered || sh.is_null() {
        unsafe {
            (ffi.ls_error_free)(&mut lserr);
            (ffi.g_main_context_unref)(gctx);
        }
        return None;
    }

    let mut reply_text: Option<String> = None;
    let attached = unsafe { (ffi.ls_gmain_context_attach)(sh, gctx, &mut lserr) };
    if attached {
        let mut cb_ctx = LunaReplyCtx {
            get_payload: ffi.ls_message_get_payload,
            reply: None,
            done: false,
        };
        let mut token: usize = 0;
        let called = unsafe {
            (ffi.ls_call_one_reply)(
                sh,
                c_uri.as_ptr(),
                c_payload.as_ptr(),
                luna_reply_callback,
                &mut cb_ctx as *mut LunaReplyCtx as *mut c_void,
                &mut token,
                &mut lserr,
            )
        };
        if called {
            let deadline = Instant::now() + Duration::from_millis(LUNA_CALL_TIMEOUT_MS);
            while !cb_ctx.done && Instant::now() < deadline {
                let dispatched = unsafe { (ffi.g_main_context_iteration)(gctx, 0) };
                if dispatched == 0 && !cb_ctx.done {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            reply_text = cb_ctx.reply;
        }
    }

    unsafe {
        (ffi.ls_error_free)(&mut lserr);
        (ffi.ls_error_init)(&mut lserr);
        let _ = (ffi.ls_unregister)(sh, &mut lserr);
        (ffi.ls_error_free)(&mut lserr);
        (ffi.g_main_context_unref)(gctx);
    }

    let text = reply_text?;
    let val = JsonValue::parse(text.trim()).ok()?;
    let ok = val
        .get("returnValue")
        .and_then(JsonValue::as_bool)
        .unwrap_or(true);
    if ok {
        Some(val)
    } else {
        None
    }
}

// ============================================================================
// Picture Settings Snapshot, Persistent Crash Backup & Volume Ceiling
// ============================================================================

fn fetch_current_tv_picture_with<F>(call: &mut F) -> SavedTvPicture
where
    F: FnMut(&str, &str) -> Option<JsonValue>,
{
    let keys_json = JsonValue::Array(
        PICTURE_KEYS
            .iter()
            .map(|k| JsonValue::String((*k).into()))
            .collect(),
    );
    let req = JsonValue::object(vec![
        ("category", JsonValue::String("picture".into())),
        ("keys", keys_json),
    ])
    .to_json_string();
    let mut saved = SavedTvPicture::default();
    if let Some(resp) = call("luna://com.webos.settingsservice/getSystemSettings", &req) {
        if let Some(settings) = resp.get("settings").and_then(JsonValue::as_object) {
            for (k, v) in settings {
                let s = match v {
                    JsonValue::String(st) => st.clone(),
                    JsonValue::Number(n) => format!("{}", (*n).round() as i64),
                    JsonValue::Bool(b) => {
                        if *b {
                            "on".into()
                        } else {
                            "off".into()
                        }
                    }
                    _ => continue,
                };
                if !s.is_empty() {
                    saved.values.insert(k.clone(), s);
                }
            }
        }
    }
    saved
}

fn persist_backup_if_needed(backup_path: Option<&Path>, saved: &SavedTvPicture) {
    let path = match backup_path {
        Some(p) => p,
        None => return,
    };
    if saved.values.is_empty() {
        return;
    }
    // Never overwrite an already-persisted crash backup from an earlier session with
    // potentially already-modified Sleep Mode values.
    if path.exists() {
        return;
    }
    let bytes = saved.to_json_bytes();
    if let Err(e) = atomic_write_private(path, &bytes) {
        rusttube_core::rt_warn!("sleep", "failed to persist TV backup {:?}: {}", path, e);
    }
}

fn remove_backup_file(backup_path: Option<&Path>) {
    if let Some(path) = backup_path {
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn recover_backup_locked_with<F>(state: &mut SleepInner, call: &mut F) -> bool
where
    F: FnMut(&str, &str) -> Option<JsonValue>,
{
    let path = match state.backup_path.clone() {
        Some(p) => p,
        None => return false,
    };
    if !path.exists() {
        return false;
    }
    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let saved = match SavedTvPicture::from_json_str(&raw) {
        Some(s) => s,
        None => {
            let _ = std::fs::remove_file(&path);
            return false;
        }
    };
    let payload = build_restore_picture_payload(&saved);
    if payload.is_empty() {
        let _ = std::fs::remove_file(&path);
        return false;
    }
    if call("luna://com.webos.settingsservice/setSystemSettings", &payload).is_some() {
        let _ = std::fs::remove_file(&path);
        rusttube_core::rt_info!(
            "sleep",
            "restored TV picture settings from crash backup and removed {:?}",
            path
        );
        true
    } else {
        rusttube_core::rt_warn!(
            "sleep",
            "crash backup restore deferred (Luna service unavailable); preserving {:?}",
            path
        );
        false
    }
}

fn apply_locked_with<F>(state: &mut SleepInner, cfg: &SleepModeConfig, call: &mut F)
where
    F: FnMut(&str, &str) -> Option<JsonValue>,
{
    if !cfg.enabled {
        restore_locked_with(state, call);
        return;
    }
    if state.saved.is_none() {
        // If a crash backup already exists on disk, prefer its original snapshot over
        // re-reading potentially modified TV settings.
        let disk_saved = state
            .backup_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| SavedTvPicture::from_json_str(&raw));
        let snapshot = match disk_saved {
            Some(s) => s,
            None => fetch_current_tv_picture_with(call),
        };
        // Persist backup BEFORE the very first setSystemSettings call.
        persist_backup_if_needed(state.backup_path.as_deref(), &snapshot);
        state.saved = Some(snapshot);
    }
    let saved = state.saved.as_ref().cloned().unwrap_or_default();
    let payload = build_sleep_picture_payload(cfg, &saved);
    if !payload.is_empty() {
        let _ = call("luna://com.webos.settingsservice/setSystemSettings", &payload);
    }
    state.applied = true;
    if cfg.volume_cap > 0 {
        enforce_volume_cap_with(cfg.volume_cap, call);
    }
}

fn restore_locked_with<F>(state: &mut SleepInner, call: &mut F) -> bool
where
    F: FnMut(&str, &str) -> Option<JsonValue>,
{
    if !state.applied {
        return false;
    }
    let mut restored_ok = true;
    if let Some(ref saved) = state.saved {
        let payload = build_restore_picture_payload(saved);
        if !payload.is_empty() {
            restored_ok =
                call("luna://com.webos.settingsservice/setSystemSettings", &payload).is_some();
        }
    }
    if restored_ok {
        remove_backup_file(state.backup_path.as_deref());
    }
    state.saved = None;
    state.applied = false;
    restored_ok
}

fn enforce_volume_cap_with<F>(cap: u8, call: &mut F)
where
    F: FnMut(&str, &str) -> Option<JsonValue>,
{
    if cap == 0 {
        return;
    }
    if let Some(resp) = call("luna://com.webos.audio/getVolume", "{}") {
        let cur = resp
            .get("volume")
            .and_then(JsonValue::as_u64)
            .or_else(|| resp.path(&["volumeStatus", "volume"]).and_then(JsonValue::as_u64));
        if let Some(v) = cur {
            if v > cap as u64 {
                let set_req = JsonValue::object(vec![
                    ("volume", JsonValue::Number(cap as f64)),
                ])
                .to_json_string();
                let _ = call("luna://com.webos.audio/setVolume", &set_req);
            }
        }
    }
}

/// Builds the `com.webos.settingsservice/setSystemSettings` JSON payload for active Sleep Mode.
pub fn build_sleep_picture_payload(cfg: &SleepModeConfig, saved: &SavedTvPicture) -> String {
    let mut map: BTreeMap<String, JsonValue> = BTreeMap::new();

    let restore_key = |m: &mut BTreeMap<String, JsonValue>, key: &str| {
        if let Some(v) = saved.values.get(key) {
            m.insert(key.into(), JsonValue::String(v.clone()));
        }
    };

    // 1. Hardware screen color filter
    match cfg.screen_filter {
        SleepScreenFilter::Off => {
            restore_key(&mut map, "color");
            restore_key(&mut map, "colorTemperature");
            restore_key(&mut map, "eyeComfortMode");
        }
        SleepScreenFilter::Warm => {
            restore_key(&mut map, "color");
            map.insert("colorTemperature".into(), JsonValue::String("W40".into()));
            map.insert("eyeComfortMode".into(), JsonValue::String("on".into()));
        }
        SleepScreenFilter::RedShift => {
            restore_key(&mut map, "color");
            map.insert("colorTemperature".into(), JsonValue::String("W50".into()));
            map.insert("eyeComfortMode".into(), JsonValue::String("on".into()));
        }
        SleepScreenFilter::Grayscale => {
            map.insert("color".into(), JsonValue::String("0".into()));
            restore_key(&mut map, "colorTemperature");
            restore_key(&mut map, "eyeComfortMode");
        }
        SleepScreenFilter::WarmGrayscale => {
            map.insert("color".into(), JsonValue::String("0".into()));
            map.insert("colorTemperature".into(), JsonValue::String("W40".into()));
            map.insert("eyeComfortMode".into(), JsonValue::String("on".into()));
        }
    }

    // 2. Fixed video brightness (anti-creak static backlight lock) vs brightness ceiling
    if cfg.fixed_video_brightness {
        map.insert("dynamicContrast".into(), JsonValue::String("off".into()));
        map.insert("energySaving".into(), JsonValue::String("off".into()));
        map.insert("localDimming".into(), JsonValue::String("off".into()));
        map.insert("motionEyeCare".into(), JsonValue::String("off".into()));
        map.insert("contrast".into(), JsonValue::String("75".into()));
        map.insert("brightness".into(), JsonValue::String("50".into()));
        let fixed_bl = if cfg.brightness_cap > 0 {
            cfg.brightness_cap
        } else {
            saved.backlight_u8().unwrap_or(35).min(45)
        };
        map.insert("backlight".into(), JsonValue::String(fixed_bl.to_string()));
    } else {
        restore_key(&mut map, "dynamicContrast");
        restore_key(&mut map, "energySaving");
        restore_key(&mut map, "localDimming");
        restore_key(&mut map, "motionEyeCare");
        restore_key(&mut map, "contrast");
        restore_key(&mut map, "brightness");
        if cfg.brightness_cap > 0 {
            let target_bl = saved
                .backlight_u8()
                .map(|orig| orig.min(cfg.brightness_cap))
                .unwrap_or(cfg.brightness_cap);
            map.insert("backlight".into(), JsonValue::String(target_bl.to_string()));
        } else {
            restore_key(&mut map, "backlight");
        }
    }

    if map.is_empty() {
        return String::new();
    }
    JsonValue::object(vec![
        ("category", JsonValue::String("picture".into())),
        ("settings", JsonValue::Object(map)),
    ])
    .to_json_string()
}

/// Builds the restore payload for `com.webos.settingsservice/setSystemSettings`.
pub fn build_restore_picture_payload(saved: &SavedTvPicture) -> String {
    if saved.values.is_empty() {
        return String::new();
    }
    let mut map: BTreeMap<String, JsonValue> = BTreeMap::new();
    for (k, v) in &saved.values {
        map.insert(k.clone(), JsonValue::String(v.clone()));
    }
    JsonValue::object(vec![
        ("category", JsonValue::String("picture".into())),
        ("settings", JsonValue::Object(map)),
    ])
    .to_json_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_payload_fixed_brightness_disables_all_dynamic_backlight_modes() {
        let mut saved = SavedTvPicture::default();
        saved.values.insert("backlight".into(), "85".into());
        saved.values.insert("dynamicContrast".into(), "medium".into());
        saved.values.insert("energySaving".into(), "auto".into());
        saved.values.insert("localDimming".into(), "high".into());
        saved.values.insert("color".into(), "55".into());

        let cfg = SleepModeConfig {
            enabled: true,
            screen_filter: SleepScreenFilter::WarmGrayscale,
            volume_cap: 15,
            brightness_cap: 25,
            fixed_video_brightness: true,
        };
        let raw = build_sleep_picture_payload(&cfg, &saved);
        let parsed = JsonValue::parse(&raw).unwrap();
        assert_eq!(parsed.path(&["settings", "color"]).and_then(JsonValue::as_str), Some("0"));
        assert_eq!(parsed.path(&["settings", "colorTemperature"]).and_then(JsonValue::as_str), Some("W40"));
        assert_eq!(parsed.path(&["settings", "backlight"]).and_then(JsonValue::as_str), Some("25"));
        assert_eq!(parsed.path(&["settings", "dynamicContrast"]).and_then(JsonValue::as_str), Some("off"));
        assert_eq!(parsed.path(&["settings", "energySaving"]).and_then(JsonValue::as_str), Some("off"));
        assert_eq!(parsed.path(&["settings", "localDimming"]).and_then(JsonValue::as_str), Some("off"));
        assert_eq!(parsed.path(&["settings", "motionEyeCare"]).and_then(JsonValue::as_str), Some("off"));
    }

    #[test]
    fn sleep_payload_brightness_cap_clamps_without_increasing_low_backlight() {
        let mut saved = SavedTvPicture::default();
        saved.values.insert("backlight".into(), "15".into());
        let cfg = SleepModeConfig {
            enabled: true,
            screen_filter: SleepScreenFilter::Off,
            volume_cap: 0,
            brightness_cap: 40,
            fixed_video_brightness: false,
        };
        let raw = build_sleep_picture_payload(&cfg, &saved);
        let parsed = JsonValue::parse(&raw).unwrap();
        assert_eq!(parsed.path(&["settings", "backlight"]).and_then(JsonValue::as_str), Some("15"));

        let restore = build_restore_picture_payload(&saved);
        let rparsed = JsonValue::parse(&restore).unwrap();
        assert_eq!(rparsed.path(&["settings", "backlight"]).and_then(JsonValue::as_str), Some("15"));
    }

    #[test]
    fn sleep_backup_persisted_before_set_and_recovered_after_crash() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "rusttube_sleep_backup_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let backup_path = tmp_dir.join(SLEEP_BACKUP_FILENAME);
        let _ = std::fs::remove_file(&backup_path);

        let mut inner = SleepInner {
            saved: None,
            applied: false,
            backup_path: Some(backup_path.clone()),
        };
        let mut saw_backup_before_set = false;
        let mut set_calls: Vec<String> = Vec::new();
        let bp_check = backup_path.clone();

        let cfg = SleepModeConfig {
            enabled: true,
            screen_filter: SleepScreenFilter::Warm,
            volume_cap: 0,
            brightness_cap: 30,
            fixed_video_brightness: false,
        };

        apply_locked_with(&mut inner, &cfg, &mut |uri, payload| {
            if uri.ends_with("/getSystemSettings") {
                return JsonValue::parse(
                    r#"{"returnValue":true,"settings":{"backlight":"80","color":"50","colorTemperature":"0"}}"#,
                )
                .ok();
            }
            if uri.ends_with("/setSystemSettings") {
                // Backup file MUST already exist on disk before setSystemSettings is called!
                if bp_check.exists() {
                    saw_backup_before_set = true;
                }
                set_calls.push(payload.to_string());
                return JsonValue::parse(r#"{"returnValue":true}"#).ok();
            }
            None
        });

        assert!(saw_backup_before_set, "backup must be written before first setSystemSettings");
        assert!(backup_path.exists());
        assert_eq!(set_calls.len(), 1);

        // Simulate failed restore: backup file must NOT be deleted
        assert!(!restore_locked_with(&mut inner, &mut |_uri, _payload| None));
        assert!(backup_path.exists(), "backup must stay on disk if restore fails");

        // Simulate fresh startup crash recovery
        let mut fresh_inner = SleepInner {
            saved: None,
            applied: false,
            backup_path: Some(backup_path.clone()),
        };
        let mut recovered_payload = String::new();
        let ok = recover_backup_locked_with(&mut fresh_inner, &mut |uri, payload| {
            if uri.ends_with("/setSystemSettings") {
                recovered_payload = payload.to_string();
                return JsonValue::parse(r#"{"returnValue":true}"#).ok();
            }
            None
        });
        assert!(ok);
        assert!(!backup_path.exists(), "backup must be removed after successful recovery");
        let parsed = JsonValue::parse(&recovered_payload).unwrap();
        assert_eq!(parsed.path(&["settings", "backlight"]).and_then(JsonValue::as_str), Some("80"));
        assert_eq!(parsed.path(&["settings", "color"]).and_then(JsonValue::as_str), Some("50"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn luna_call_returns_none_safely_without_webos_libs() {
        // On host Linux without libluna-service2.so, luna_call must safely return None without spawning any process.
        assert!(luna_call("luna://com.webos.audio/getVolume", "{}").is_none());
    }
}
