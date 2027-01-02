//! LG webOS 3.5+ Pure Hardware Video Playback Backend via `StarfishMediaAPIs` (`libplayerAPIs.so.1`)
//! and `libAcbAPI.so.1`, ported directly from `Dizhuen/leantube`.
//! Hardware decoding and playback ONLY — zero software video decoding.

use rusttube_core::error::{Error, Result};
use rusttube_core::json::JsonValue;
use rusttube_core::http::{HttpClient, HttpRequest};
use rusttube_core::models::{AudioStream, PlaybackInfo, VideoStream};
use rusttube_player::hls::{
    demux_mpegts, parse_audio_renditions, parse_master_playlist, parse_media_playlist_full,
    select_audio_rendition, select_best_variant, PtsRebaser, TsPacketOut,
};
use rusttube_player::mp4::{
    avcc_to_annexb, parse_fragment, parse_init, wrap_adts, AacConfig, AvcConfig, Mp4Init,
    Mp4Sample,
};
use rusttube_core::config::PlaybackProfile;
use rusttube_player::selector::select_streams_with_profile;
use rusttube_player::{MediaBackend, PlaybackState};
use std::collections::VecDeque;
use std::ffi::{c_void, CStr, CString};
use std::os::raw::{c_char, c_int, c_long};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(unix)]
extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_LAZY_LOCAL: c_int = 1;

const SF_EVENT_FRAME_READY: c_int = 0x00;
const SF_EVENT_ERROR: c_int = 0x12;
const SF_EVENT_ERROR_TEXT: c_int = 0x13;
const SF_EVENT_PRELOAD_COMPLETED: c_int = 0x15;
const SF_EVENT_LOADED: c_int = 0x16;
const SF_EVENT_UNLOADED: c_int = 0x17;
const SF_EVENT_SEEK_DONE: c_int = 0x19;
const SF_EVENT_PLAYING: c_int = 0x1a;
const SF_EVENT_PAUSED: c_int = 0x1b;
const SF_EVENT_END_OF_STREAM: c_int = 0x1c;
const SF_EVENT_DROPPED_FRAME: c_int = 0x30;

const ACB_APP_FOREGROUND: c_long = 1;
const ACB_APP_BACKGROUND: c_long = 2;
const ACB_PLAY_UNLOADED: c_long = 0;
const ACB_PLAY_LOADED: c_long = 1;
const ACB_PLAY_PLAYING: c_long = 2;

#[repr(C, align(16))]
struct StarfishStorage {
    _data: [u8; 4096],
}

#[repr(C)]
struct LegacyStdString {
    ptr: *const c_char,
}

#[repr(C)]
struct ModernStdString {
    ptr: *const c_char,
    len: usize,
    inline_or_cap: [usize; 4],
}

type SfCallbackWithData =
    unsafe extern "C" fn(kind: c_int, value: i64, text: *const c_char, user: *mut c_void);
type SfCallbackLegacy = unsafe extern "C" fn(kind: c_int, value: i64, text: *const c_char);
type AcbCallback = unsafe extern "C" fn(
    id: c_long,
    task: c_long,
    event: c_long,
    app_state: c_long,
    play_state: c_long,
    reply: *const c_char,
);

struct StarfishFfi {
    _lib: *mut c_void,
    ctor_uid: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
    ctor_void: Option<unsafe extern "C" fn(*mut c_void)>,
    dtor: Option<unsafe extern "C" fn(*mut c_void)>,
    get_media_id: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    load_with_data: Option<
        unsafe extern "C" fn(*mut c_void, *const c_char, SfCallbackWithData, *mut c_void) -> bool,
    >,
    load_legacy:
        Option<unsafe extern "C" fn(*mut c_void, *const c_char, SfCallbackLegacy) -> bool>,
    feed_modern: Option<unsafe extern "C" fn(*mut ModernStdString, *mut c_void, *const c_char)>,
    feed_legacy: Option<unsafe extern "C" fn(*mut LegacyStdString, *mut c_void, *const c_char)>,
    dtor_str_modern: Option<unsafe extern "C" fn(*mut ModernStdString)>,
    dtor_str_legacy: Option<unsafe extern "C" fn(*mut LegacyStdString)>,
    notify_foreground: unsafe extern "C" fn(*mut c_void) -> bool,
    _notify_background: Option<unsafe extern "C" fn(*mut c_void) -> bool>,
    play: unsafe extern "C" fn(*mut c_void) -> bool,
    pause: unsafe extern "C" fn(*mut c_void) -> bool,
    unload: unsafe extern "C" fn(*mut c_void) -> bool,
    push_eos: unsafe extern "C" fn(*mut c_void) -> bool,
    seek: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> bool>,
    set_play_rate: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> bool>,
}

unsafe impl Send for StarfishFfi {}
unsafe impl Sync for StarfishFfi {}

impl StarfishFfi {
    #[cfg(unix)]
    fn try_load() -> Option<Self> {
        let libs = ["libplayerAPIs.so.1", "libplayerAPIs.so", "libstarfish-media-pipeline.so.1"];
        let mut handle: *mut c_void = std::ptr::null_mut();
        for name in libs {
            if let Ok(c) = CString::new(name) {
                let h = unsafe { dlopen(c.as_ptr(), RTLD_LAZY_LOCAL) };
                if !h.is_null() {
                    handle = h;
                    break;
                }
            }
        }
        if handle.is_null() {
            return None;
        }
        unsafe {
            macro_rules! opt_sym {
                ($sym:expr, $ty:ty) => {{
                    let cs = CString::new($sym).unwrap();
                    let p = dlsym(handle, cs.as_ptr());
                    let p = if p.is_null() { dlsym(std::ptr::null_mut(), cs.as_ptr()) } else { p };
                    if p.is_null() { None } else { Some(std::mem::transmute::<*mut c_void, $ty>(p)) }
                }};
            }
            let ctor_uid = opt_sym!("_ZN17StarfishMediaAPIsC1EPKc", unsafe extern "C" fn(*mut c_void, *const c_char));
            let ctor_void = opt_sym!("_ZN17StarfishMediaAPIsC1Ev", unsafe extern "C" fn(*mut c_void));
            if ctor_uid.is_none() && ctor_void.is_none() {
                return None;
            }
            let get_media_id = opt_sym!("_ZN17StarfishMediaAPIs10getMediaIDEv", unsafe extern "C" fn(*mut c_void) -> *const c_char)?;
            let notify_foreground = opt_sym!("_ZN17StarfishMediaAPIs16notifyForegroundEv", unsafe extern "C" fn(*mut c_void) -> bool)?;
            let play = opt_sym!("_ZN17StarfishMediaAPIs4PlayEv", unsafe extern "C" fn(*mut c_void) -> bool)?;
            let pause = opt_sym!("_ZN17StarfishMediaAPIs5PauseEv", unsafe extern "C" fn(*mut c_void) -> bool)?;
            let unload = opt_sym!("_ZN17StarfishMediaAPIs6UnloadEv", unsafe extern "C" fn(*mut c_void) -> bool)?;
            let push_eos = opt_sym!("_ZN17StarfishMediaAPIs7pushEOSEv", unsafe extern "C" fn(*mut c_void) -> bool)?;
            let load_with_data = opt_sym!(
                "_ZN17StarfishMediaAPIs4LoadEPKcPFvixS1_PvES2_",
                unsafe extern "C" fn(*mut c_void, *const c_char, SfCallbackWithData, *mut c_void) -> bool
            );
            let load_legacy = opt_sym!(
                "_ZN17StarfishMediaAPIs4LoadEPKcPFvixS1_E",
                unsafe extern "C" fn(*mut c_void, *const c_char, SfCallbackLegacy) -> bool
            );
            if load_with_data.is_none() && load_legacy.is_none() {
                return None;
            }
            let dtor_str_modern = opt_sym!(
                "_ZNSt7__cxx1112basic_stringIcSt11char_traitsIcESaIcEED1Ev",
                unsafe extern "C" fn(*mut ModernStdString)
            );
            let dtor_str_legacy = opt_sym!("_ZNSsD1Ev", unsafe extern "C" fn(*mut LegacyStdString));
            let feed_modern = if dtor_str_modern.is_some() {
                opt_sym!(
                    "_ZN17StarfishMediaAPIs4FeedB5cxx11EPKc",
                    unsafe extern "C" fn(*mut ModernStdString, *mut c_void, *const c_char)
                )
            } else {
                None
            };
            let feed_legacy = if dtor_str_legacy.is_some() {
                opt_sym!(
                    "_ZN17StarfishMediaAPIs4FeedEPKc",
                    unsafe extern "C" fn(*mut LegacyStdString, *mut c_void, *const c_char)
                )
            } else {
                None
            };
            if feed_modern.is_none() && feed_legacy.is_none() {
                return None;
            }
            Some(Self {
                _lib: handle,
                ctor_uid,
                ctor_void,
                dtor: opt_sym!("_ZN17StarfishMediaAPIsD1Ev", unsafe extern "C" fn(*mut c_void)),
                get_media_id,
                load_with_data,
                load_legacy,
                feed_modern,
                feed_legacy,
                dtor_str_modern,
                dtor_str_legacy,
                notify_foreground,
                _notify_background: opt_sym!("_ZN17StarfishMediaAPIs16notifyBackgroundEv", unsafe extern "C" fn(*mut c_void) -> bool),
                play,
                pause,
                unload,
                push_eos,
                seek: opt_sym!("_ZN17StarfishMediaAPIs4SeekEPKc", unsafe extern "C" fn(*mut c_void, *const c_char) -> bool),
                set_play_rate: opt_sym!("_ZN17StarfishMediaAPIs11SetPlayRateEPKc", unsafe extern "C" fn(*mut c_void, *const c_char) -> bool),
            })
        }
    }

    #[cfg(not(unix))]
    fn try_load() -> Option<Self> {
        None
    }

    fn feed_cstr(&self, obj: *mut c_void, c_payload: &CStr) -> Result<String> {
        unsafe {
            if let (Some(f), Some(d)) = (self.feed_modern, self.dtor_str_modern) {
                let mut out = ModernStdString { ptr: std::ptr::null(), len: 0, inline_or_cap: [0; 4] };
                f(&mut out, obj, c_payload.as_ptr());
                let text = if !out.ptr.is_null() {
                    CStr::from_ptr(out.ptr).to_string_lossy().into_owned()
                } else {
                    String::new()
                };
                d(&mut out);
                return Ok(text);
            }
            if let (Some(f), Some(d)) = (self.feed_legacy, self.dtor_str_legacy) {
                let mut out = LegacyStdString { ptr: std::ptr::null() };
                f(&mut out, obj, c_payload.as_ptr());
                let text = if !out.ptr.is_null() {
                    CStr::from_ptr(out.ptr).to_string_lossy().into_owned()
                } else {
                    String::new()
                };
                d(&mut out);
                return Ok(text);
            }
        }
        Err(Error::Media("Starfish Feed symbol missing".into()))
    }
}

struct AcbFfi {
    _lib: *mut c_void,
    create: unsafe extern "C" fn() -> c_long,
    initialize: unsafe extern "C" fn(c_long, c_int, *const c_char, AcbCallback) -> bool,
    set_media_id: unsafe extern "C" fn(c_long, *const c_char) -> bool,
    set_sink_type: unsafe extern "C" fn(c_long, c_int) -> bool,
    set_media_video_data: unsafe extern "C" fn(c_long, *const c_char, *mut c_long) -> c_int,
    set_state: unsafe extern "C" fn(c_long, c_long, c_long, *mut c_long) -> c_int,
    set_display_window:
        unsafe extern "C" fn(c_long, c_long, c_long, c_long, c_long, bool, *mut c_long) -> c_int,
    finalize: unsafe extern "C" fn(c_long) -> c_int,
    destroy: unsafe extern "C" fn(c_long),
}

unsafe impl Send for AcbFfi {}
unsafe impl Sync for AcbFfi {}

impl AcbFfi {
    #[cfg(unix)]
    fn try_load() -> Option<Self> {
        let c = CString::new("libAcbAPI.so.1").ok()?;
        let handle = unsafe { dlopen(c.as_ptr(), RTLD_LAZY_LOCAL) };
        if handle.is_null() {
            return None;
        }
        unsafe {
            macro_rules! sym {
                ($name:expr, $ty:ty) => {{
                    let cs = CString::new($name).unwrap();
                    let p = dlsym(handle, cs.as_ptr());
                    if p.is_null() { return None; }
                    std::mem::transmute::<*mut c_void, $ty>(p)
                }};
            }
            Some(Self {
                _lib: handle,
                create: sym!("AcbAPI_create", unsafe extern "C" fn() -> c_long),
                initialize: sym!("AcbAPI_initialize", unsafe extern "C" fn(c_long, c_int, *const c_char, AcbCallback) -> bool),
                set_media_id: sym!("AcbAPI_setMediaId", unsafe extern "C" fn(c_long, *const c_char) -> bool),
                set_sink_type: sym!("AcbAPI_setSinkType", unsafe extern "C" fn(c_long, c_int) -> bool),
                set_media_video_data: sym!("AcbAPI_setMediaVideoData", unsafe extern "C" fn(c_long, *const c_char, *mut c_long) -> c_int),
                set_state: sym!("AcbAPI_setState", unsafe extern "C" fn(c_long, c_long, c_long, *mut c_long) -> c_int),
                set_display_window: sym!("AcbAPI_setDisplayWindow", unsafe extern "C" fn(c_long, c_long, c_long, c_long, c_long, bool, *mut c_long) -> c_int),
                finalize: sym!("AcbAPI_finalize", unsafe extern "C" fn(c_long) -> c_int),
                destroy: sym!("AcbAPI_destroy", unsafe extern "C" fn(c_long)),
            })
        }
    }

    #[cfg(not(unix))]
    fn try_load() -> Option<Self> {
        None
    }
}

struct DecoderStatus {
    loaded: AtomicI32,
    unloaded: AtomicI32,
    error: AtomicI32,
    error_text: Mutex<Option<String>>,
    playing: AtomicI32,
    ended: AtomicI32,
    resetting: AtomicI32,
    acb_ready: AtomicI32,
    frame_ns: AtomicI64,
    dropped: AtomicU64,
    active: AtomicBool,
}

impl DecoderStatus {
    fn new() -> Self {
        Self {
            loaded: AtomicI32::new(0),
            unloaded: AtomicI32::new(0),
            error: AtomicI32::new(0),
            error_text: Mutex::new(None),
            playing: AtomicI32::new(0),
            ended: AtomicI32::new(0),
            resetting: AtomicI32::new(0),
            acb_ready: AtomicI32::new(0),
            frame_ns: AtomicI64::new(-1),
            dropped: AtomicU64::new(0),
            active: AtomicBool::new(true),
        }
    }

    fn format_error(&self) -> String {
        let code = self.error.load(Ordering::Acquire);
        let detail = self.error_text.lock().ok().and_then(|g| g.clone());
        match detail {
            Some(ref msg) if !msg.is_empty() => {
                format!("Ошибка аппаратного декодера Starfish ({}): {}", code, msg)
            }
            _ => format!("Ошибка аппаратного декодера Starfish (код {})", code),
        }
    }
}

static ACB_CALLBACK_SLOTS: Mutex<Vec<(c_long, Arc<DecoderStatus>)>> = Mutex::new(Vec::new());
static SF_NEXT_TOKEN: AtomicUsize = AtomicUsize::new(1);
static SF_CALLBACK_SLOTS: Mutex<Vec<(usize, Arc<DecoderStatus>)>> = Mutex::new(Vec::new());
static LEGACY_STATUS_SLOT: Mutex<Option<Arc<DecoderStatus>>> = Mutex::new(None);

fn register_acb_slot(acb_id: c_long, status: &Arc<DecoderStatus>) {
    if let Ok(mut slots) = ACB_CALLBACK_SLOTS.lock() {
        slots.retain(|(id, _)| *id != acb_id);
        slots.push((acb_id, Arc::clone(status)));
    }
}

fn unregister_acb_slot(acb_id: c_long) {
    if acb_id < 0 {
        return;
    }
    if let Ok(mut slots) = ACB_CALLBACK_SLOTS.lock() {
        slots.retain(|(id, _)| *id != acb_id);
    }
}

fn register_status_slot(status: &Arc<DecoderStatus>) -> usize {
    let mut token = SF_NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    if token == 0 {
        token = SF_NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
    }
    if let Ok(mut slots) = SF_CALLBACK_SLOTS.lock() {
        slots.push((token, Arc::clone(status)));
    }
    token
}

fn unregister_status_slot(token: usize, status: &Arc<DecoderStatus>) {
    status.active.store(false, Ordering::Release);
    if let Ok(mut slots) = SF_CALLBACK_SLOTS.lock() {
        slots.retain(|(t, _)| *t != token);
    }
    if let Ok(mut legacy) = LEGACY_STATUS_SLOT.lock() {
        if legacy.as_ref().map(|a| Arc::ptr_eq(a, status)).unwrap_or(false) {
            *legacy = None;
        }
    }
}

unsafe extern "C" fn acb_display_callback(
    id: c_long,
    _task: c_long,
    event: c_long,
    app_state: c_long,
    play_state: c_long,
    _reply: *const c_char,
) {
    if event == 1 && app_state == ACB_APP_FOREGROUND && play_state == ACB_PLAY_LOADED {
        let status = ACB_CALLBACK_SLOTS
            .lock()
            .ok()
            .and_then(|slots| slots.iter().find(|(aid, _)| *aid == id).map(|(_, s)| Arc::clone(s)));
        if let Some(st) = status {
            if st.active.load(Ordering::Acquire) {
                st.acb_ready.store(1, Ordering::Release);
            }
        }
    }
}

fn handle_sf_event(status: &DecoderStatus, kind: c_int, value: i64, text: *const c_char) {
    if (kind == SF_EVENT_FRAME_READY || kind == SF_EVENT_END_OF_STREAM)
        && status.resetting.load(Ordering::Acquire) != 0
    {
        return;
    }
    match kind {
        SF_EVENT_FRAME_READY => { status.frame_ns.store(value, Ordering::Release); }
        SF_EVENT_ERROR | SF_EVENT_ERROR_TEXT => {
            let err_str = if !text.is_null() {
                let s = unsafe { std::ffi::CStr::from_ptr(text) }
                    .to_string_lossy()
                    .trim()
                    .to_string();
                if s.is_empty() { None } else { Some(s) }
            } else {
                None
            };
            if let Some(ref msg) = err_str {
                if let Ok(mut g) = status.error_text.lock() {
                    *g = Some(msg.clone());
                }
            }
            rusttube_core::rt_error!(
                "starfish",
                "SF_EVENT_ERROR kind={} value={} text={}",
                kind,
                value,
                err_str.as_deref().unwrap_or("")
            );
            status.error.store(if value == 0 { -1 } else { value as i32 }, Ordering::Release);
        }
        SF_EVENT_PRELOAD_COMPLETED | SF_EVENT_LOADED => { status.loaded.store(1, Ordering::Release); }
        SF_EVENT_UNLOADED => { status.unloaded.store(1, Ordering::Release); }
        SF_EVENT_SEEK_DONE => { status.resetting.store(0, Ordering::Release); }
        SF_EVENT_PLAYING => { status.playing.store(1, Ordering::Release); }
        SF_EVENT_PAUSED => { status.playing.store(0, Ordering::Release); }
        SF_EVENT_END_OF_STREAM => { status.ended.store(1, Ordering::Release); }
        SF_EVENT_DROPPED_FRAME => { status.dropped.fetch_add(1, Ordering::Relaxed); }
        _ => {}
    }
}

unsafe extern "C" fn starfish_cb_with_data(
    kind: c_int,
    value: i64,
    text: *const c_char,
    user: *mut c_void,
) {
    let token = user as usize;
    if token == 0 {
        return;
    }
    let status = SF_CALLBACK_SLOTS
        .lock()
        .ok()
        .and_then(|slots| slots.iter().find(|(t, _)| *t == token).map(|(_, s)| Arc::clone(s)));
    if let Some(st) = status {
        if st.active.load(Ordering::Acquire) || kind == SF_EVENT_UNLOADED {
            handle_sf_event(&st, kind, value, text);
        }
    }
}

unsafe extern "C" fn starfish_cb_legacy(kind: c_int, value: i64, text: *const c_char) {
    let status = LEGACY_STATUS_SLOT.lock().ok().and_then(|g| g.clone());
    if let Some(st) = status {
        if st.active.load(Ordering::Acquire) || kind == SF_EVENT_UNLOADED {
            handle_sf_event(&st, kind, value, text);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_starfish_load_json(
    app_id: &str,
    video_codec: &str,
    width: u32,
    height: u32,
    fps: u32,
    target_secs: f64,
    audio_rate_hz: u32,
    audio_channels: u8,
    audio_only: bool,
) -> String {
    let w = width.max(640);
    let h = height.max(360);
    let fps_val = fps.clamp(24, 60);
    let pts_ns = (target_secs.max(0.0) * 1e9) as i64;
    let freq_khz = ((audio_rate_hz.max(8000) as f64) / 1000.0 * 1000.0).round() / 1000.0;
    let ch = audio_channels.clamp(1, 6);

    let payload = JsonValue::object(vec![(
        "args",
        JsonValue::Array(vec![JsonValue::object(vec![
            ("mediaTransportType", JsonValue::String("BUFFERSTREAM".into())),
            (
                "option",
                JsonValue::object(vec![
                    ("appId", JsonValue::String(app_id.into())),
                    ("queryPosition", JsonValue::Bool(false)),
                    ("seekMode", JsonValue::String("keep-rate".into())),
                    (
                        "transmission",
                        JsonValue::object(vec![("trickType", JsonValue::String("client-side".into()))]),
                    ),
                    (
                        "externalStreamingInfo",
                        JsonValue::object(vec![
                            (
                                "contents",
                                JsonValue::object(vec![
                                    ("format", JsonValue::String("RAW".into())),
                                    ("provider", JsonValue::String("Chrome".into())),
                                    (
                                        "codec",
                                        JsonValue::object(vec![
                                            ("video", JsonValue::String(video_codec.into())),
                                            ("audio", JsonValue::String("AAC".into())),
                                        ]),
                                    ),
                                    (
                                        "esInfo",
                                        JsonValue::object(vec![
                                            ("pauseAtDecodeTime", JsonValue::Bool(false)),
                                            ("seperatedPTS", JsonValue::Bool(true)),
                                            ("ptsToDecode", JsonValue::Number(pts_ns as f64)),
                                            ("videoWidth", JsonValue::Number(w as f64)),
                                            ("videoHeight", JsonValue::Number(h as f64)),
                                            ("videoFpsValue", JsonValue::Number(fps_val as f64)),
                                            ("videoFpsScale", JsonValue::Number(1.0)),
                                        ]),
                                    ),
                                    (
                                        "aacInfo",
                                        JsonValue::object(vec![
                                            ("channels", JsonValue::Number(ch as f64)),
                                            ("format", JsonValue::String("adts".into())),
                                            ("frequency", JsonValue::Number(freq_khz)),
                                            ("profile", JsonValue::Number(2.0)),
                                        ]),
                                    ),
                                ]),
                            ),
                            ("restartStreaming", JsonValue::Bool(false)),
                            ("totalStreamSize", JsonValue::Number(256.0)),
                            (
                                "bufferingCtrInfo",
                                JsonValue::object(vec![
                                    ("preBufferByte", JsonValue::Number(0.0)),
                                    ("bufferMinLevel", JsonValue::Number(0.0)),
                                    ("bufferMaxLevel", JsonValue::Number(0.0)),
                                    ("qBufferLevelAudio", JsonValue::Number(0.0)),
                                    ("qBufferLevelVideo", JsonValue::Number(0.0)),
                                    (
                                        "srcBufferLevelAudio",
                                        JsonValue::object(vec![
                                            ("minimum", JsonValue::Number(1024.0)),
                                            ("maximum", JsonValue::Number(1048576.0)),
                                        ]),
                                    ),
                                    (
                                        "srcBufferLevelVideo",
                                        JsonValue::object(vec![
                                            ("minimum", JsonValue::Number(1024.0)),
                                            ("maximum", JsonValue::Number(8388608.0)),
                                        ]),
                                    ),
                                ]),
                            ),
                        ]),
                    ),
                    (
                        "adaptiveStreaming",
                        JsonValue::object(vec![
                            ("audioOnly", JsonValue::Bool(audio_only)),
                            ("maxWidth", JsonValue::Number(w as f64)),
                            ("maxHeight", JsonValue::Number(h as f64)),
                            ("maxFrameRate", JsonValue::Number(fps_val as f64)),
                        ]),
                    ),
                ]),
            ),
        ])]),
    )]);
    payload.to_json_string()
}

struct StarfishSession {
    sf: Arc<StarfishFfi>,
    acb: Option<Arc<AcbFfi>>,
    storage: Box<StarfishStorage>,
    status: Arc<DecoderStatus>,
    cb_token: usize,
    acb_id: c_long,
    display_bound: bool,
    display_playing: bool,
    pending_video_meta: Option<CString>,
    eos_sent: bool,
    feed_buf: Vec<u8>,
}

impl StarfishSession {
    #[allow(clippy::too_many_arguments)]
    fn open(
        sf: Arc<StarfishFfi>,
        acb: Option<Arc<AcbFfi>>,
        app_id: &str,
        video_codec: &str,
        width: u32,
        height: u32,
        fps: u32,
        target_secs: f64,
        audio_rate_hz: u32,
        audio_channels: u8,
        area: (i32, i32, i32, i32),
        audio_only: bool,
    ) -> Result<Self> {
        let mut storage = Box::new(StarfishStorage { _data: [0u8; 4096] });
        let status = Arc::new(DecoderStatus::new());
        let cb_token = register_status_slot(&status);
        let obj = storage.as_mut() as *mut StarfishStorage as *mut c_void;
        unsafe {
            if let Some(ctor) = sf.ctor_uid {
                ctor(obj, std::ptr::null());
            } else if let Some(ctor) = sf.ctor_void {
                ctor(obj);
            }
        }
        let media_id = unsafe {
            let p = (sf.get_media_id)(obj);
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        };

        let meta_str = JsonValue::object(vec![
            ("context", JsonValue::String(media_id.clone())),
            ("content", JsonValue::String("movie".into())),
            (
                "video",
                JsonValue::object(vec![
                    ("width", JsonValue::Number(width.max(640) as f64)),
                    ("height", JsonValue::Number(height.max(360) as f64)),
                    ("frameRate", JsonValue::Number(fps.clamp(24, 60) as f64)),
                    ("scanType", JsonValue::String("VIDEO_PROGRESSIVE".into())),
                    ("path", JsonValue::String("network".into())),
                ]),
            ),
        ])
        .to_json_string();
        let pending_video_meta = CString::new(meta_str).ok();

        let mut acb_id: c_long = -1;
        if let Some(ref a) = acb {
            let id = unsafe { (a.create)() };
            if id >= 0 {
                register_acb_slot(id, &status);
                let c_app = CString::new(app_id).unwrap_or_else(|_| CString::new("com.rusttube.app").unwrap());
                let ok_init = unsafe { (a.initialize)(id, 10, c_app.as_ptr(), acb_display_callback) };
                if ok_init {
                    if let Ok(c_mid) = CString::new(media_id.as_str()) {
                        let _ = unsafe { (a.set_media_id)(id, c_mid.as_ptr()) };
                    }
                    let mut task: c_long = 0;
                    let fullscreen = area.0 == 0 && area.1 == 0 && area.2 >= 1920 && area.3 >= 1080;
                    let _ = unsafe {
                        (a.set_display_window)(
                            id, area.0 as c_long, area.1 as c_long,
                            area.2.max(320) as c_long, area.3.max(180) as c_long,
                            fullscreen, &mut task,
                        )
                    };
                    acb_id = id;
                } else {
                    unregister_acb_slot(id);
                    unsafe { (a.destroy)(id); }
                }
            }
        }

        let load_json = build_starfish_load_json(
            app_id, video_codec, width, height, fps, target_secs, audio_rate_hz, audio_channels, audio_only,
        );
        let c_load = CString::new(load_json).map_err(|_| Error::Media("Invalid load JSON".into()))?;
        let loaded_ok = unsafe {
            let _ = (sf.notify_foreground)(obj);
            if let Some(load_fn) = sf.load_with_data {
                load_fn(obj, c_load.as_ptr(), starfish_cb_with_data, cb_token as *mut c_void)
            } else if let Some(load_fn) = sf.load_legacy {
                if let Ok(mut g) = LEGACY_STATUS_SLOT.lock() {
                    *g = Some(Arc::clone(&status));
                }
                load_fn(obj, c_load.as_ptr(), starfish_cb_legacy)
            } else {
                false
            }
        };
        if !loaded_ok {
            unregister_acb_slot(acb_id);
            unregister_status_slot(cb_token, &status);
            if let Some(ref a) = acb {
                if acb_id >= 0 {
                    unsafe { let _ = (a.finalize)(acb_id); (a.destroy)(acb_id); }
                }
            }
            if let Some(dtor) = sf.dtor { unsafe { dtor(obj); } }
            return Err(Error::Media("StarfishMediaAPIs::Load failed".into()));
        }

        Ok(Self {
            sf, acb, storage, status, cb_token, acb_id,
            display_bound: false, display_playing: false,
            pending_video_meta, eos_sent: false,
            feed_buf: Vec::with_capacity(128),
        })
    }

    fn obj_ptr(&mut self) -> *mut c_void {
        self.storage.as_mut() as *mut StarfishStorage as *mut c_void
    }

    fn poll_display(&mut self) {
        if !self.display_bound && self.status.loaded.load(Ordering::Acquire) != 0 {
            if let Some(ref a) = self.acb {
                if self.acb_id >= 0 {
                    let mut task: c_long = 0;
                    unsafe {
                        let _ = (a.set_sink_type)(self.acb_id, 0);
                        let _ = (a.set_state)(self.acb_id, ACB_APP_FOREGROUND, ACB_PLAY_LOADED, &mut task);
                    }
                }
            }
            self.display_bound = true;
        }
        if !self.display_playing && self.acb_id >= 0 && self.status.acb_ready.load(Ordering::Acquire) != 0 {
            if let Some(ref a) = self.acb {
                let mut task: c_long = 0;
                if let Some(ref meta) = self.pending_video_meta {
                    unsafe { let _ = (a.set_media_video_data)(self.acb_id, meta.as_ptr(), &mut task); }
                }
                unsafe { let _ = (a.set_state)(self.acb_id, ACB_APP_FOREGROUND, ACB_PLAY_PLAYING, &mut task); }
            }
            self.display_playing = true;
        }
    }

    fn feed_packet(&mut self, data: &[u8], pts_secs: f64, is_video: bool) -> Result<bool> {
        use std::io::Write;
        if data.is_empty() { return Ok(true); }
        self.feed_buf.clear();
        let _ = write!(
            &mut self.feed_buf,
            r#"{{"bufferAddr":"0x{:x}","bufferSize":{},"pts":{},"esData":{}}}"#,
            data.as_ptr() as usize,
            data.len(),
            (pts_secs.max(0.0) * 1e9) as i64,
            if is_video { 1 } else { 2 }
        );
        self.feed_buf.push(0);
        let c_payload = CStr::from_bytes_with_nul(&self.feed_buf)
            .map_err(|_| Error::Media("Invalid feed JSON".into()))?;
        let obj = self.storage.as_mut() as *mut StarfishStorage as *mut c_void;
        let reply = self.sf.feed_cstr(obj, c_payload)?;
        if reply.contains("BufferFull") || reply.contains("Pending") { return Ok(false); }
        if reply.contains("Ok") { return Ok(true); }
        Err(Error::Media(format!("Starfish Feed rejected: {}", reply)))
    }

    fn play(&mut self) -> bool { let obj = self.obj_ptr(); unsafe { (self.sf.play)(obj) } }
    fn pause(&mut self) -> bool { let obj = self.obj_ptr(); unsafe { (self.sf.pause)(obj) } }

    fn seek_ms(&mut self, target_ms: i64) -> bool {
        if let Some(seek_fn) = self.sf.seek {
            let msg = CString::new(format!("{}", target_ms.max(0))).unwrap();
            self.status.resetting.store(1, Ordering::Release);
            self.status.frame_ns.store(-1, Ordering::Release);
            self.status.ended.store(0, Ordering::Release);
            self.status.playing.store(0, Ordering::Release);
            self.eos_sent = false;
            let obj = self.obj_ptr();
            let ok = unsafe { (self.sf.pause)(obj) && seek_fn(obj, msg.as_ptr()) };
            if !ok { self.status.resetting.store(0, Ordering::Release); }
            return ok;
        }
        false
    }

    fn set_play_rate(&mut self, rate: f32) -> bool {
        if let Some(rate_fn) = self.sf.set_play_rate {
            let body = format!(r#"{{"playRate":{:.6},"audioOutput":true}}"#, rate.clamp(0.25, 2.0));
            if let Ok(c) = CString::new(body) {
                let obj = self.obj_ptr();
                return unsafe { rate_fn(obj, c.as_ptr()) };
            }
        }
        false
    }

    fn push_eos(&mut self) {
        if !self.eos_sent {
            let obj = self.obj_ptr();
            let _ = unsafe { (self.sf.push_eos)(obj) };
            self.eos_sent = true;
        }
    }

    fn set_window(&mut self, area: (i32, i32, i32, i32)) {
        if let Some(ref a) = self.acb {
            if self.acb_id >= 0 {
                let mut task: c_long = 0;
                let fullscreen = area.0 == 0 && area.1 == 0 && area.2 >= 1920 && area.3 >= 1080;
                unsafe {
                    let _ = (a.set_display_window)(
                        self.acb_id, area.0 as c_long, area.1 as c_long,
                        area.2.max(320) as c_long, area.3.max(180) as c_long,
                        fullscreen, &mut task,
                    );
                }
            }
        }
    }
}

impl Drop for StarfishSession {
    fn drop(&mut self) {
        let obj = self.obj_ptr();
        unsafe { let _ = (self.sf.unload)(obj); }
        let start = Instant::now();
        while self.status.unloaded.load(Ordering::Acquire) == 0 && start.elapsed() < Duration::from_millis(400) {
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.acb_id >= 0 {
            unregister_acb_slot(self.acb_id);
        }
        if let Some(ref a) = self.acb {
            if self.acb_id >= 0 {
                let mut task: c_long = 0;
                unsafe {
                    let _ = (a.set_state)(self.acb_id, ACB_APP_BACKGROUND, ACB_PLAY_UNLOADED, &mut task);
                    let _ = (a.finalize)(self.acb_id);
                    (a.destroy)(self.acb_id);
                }
                self.acb_id = -1;
            }
        }
        unregister_status_slot(self.cb_token, &self.status);
        if let Some(dtor) = self.sf.dtor { unsafe { dtor(obj); } }
    }
}

struct SharedState {
    position_ms: AtomicU64,
    buffered_ms: AtomicU64,
    state: AtomicU32,
    paused: AtomicBool,
    muted: AtomicBool,
    speed_x100: AtomicU32,
    stop_flag: Arc<AtomicBool>,
    seek_target_ms: AtomicI64,
    video_area: Mutex<(i32, i32, i32, i32)>,
    area_dirty: AtomicBool,
    last_error: Mutex<Option<String>>,
    stall_count: AtomicU32,
    last_kbps: AtomicU32,
    audio_only: AtomicBool,
    v_queue_empty: AtomicBool,
}

impl SharedState {
    fn new(area: (i32, i32, i32, i32)) -> Self {
        Self {
            position_ms: AtomicU64::new(0), buffered_ms: AtomicU64::new(0),
            state: AtomicU32::new(0), paused: AtomicBool::new(false),
            muted: AtomicBool::new(false), speed_x100: AtomicU32::new(100),
            stop_flag: Arc::new(AtomicBool::new(false)), seek_target_ms: AtomicI64::new(-1),
            video_area: Mutex::new(area), area_dirty: AtomicBool::new(false),
            last_error: Mutex::new(None),
            stall_count: AtomicU32::new(0),
            last_kbps: AtomicU32::new(0),
            audio_only: AtomicBool::new(false),
            v_queue_empty: AtomicBool::new(true),
        }
    }
    fn init_start_secs(&self, start_secs: f64) {
        if start_secs.is_finite() && start_secs > 0.0 {
            let ms = (start_secs * 1000.0) as i64;
            self.seek_target_ms.store(ms, Ordering::Relaxed);
            self.position_ms.store(ms as u64, Ordering::Relaxed);
        }
    }
    fn get_area(&self) -> (i32, i32, i32, i32) {
        self.video_area.lock().map(|g| *g).unwrap_or((0, 0, 1920, 1080))
    }
    fn set_state(&self, s: PlaybackState) {
        let code = match s {
            PlaybackState::Idle => 0, PlaybackState::Buffering => 1,
            PlaybackState::Playing => 2, PlaybackState::Paused => 3,
            PlaybackState::Ended => 4, PlaybackState::Error => 5,
        };
        self.state.store(code, Ordering::Relaxed);
    }
    fn get_state(&self) -> PlaybackState {
        match self.state.load(Ordering::Relaxed) {
            1 => PlaybackState::Buffering, 2 => PlaybackState::Playing,
            3 => PlaybackState::Paused, 4 => PlaybackState::Ended,
            5 => PlaybackState::Error, _ => PlaybackState::Idle,
        }
    }
    fn set_error(&self, msg: String) {
        if let Ok(mut g) = self.last_error.lock() { *g = Some(msg); }
        self.set_state(PlaybackState::Error);
    }
}

static STARFISH_FFI_CACHE: Mutex<Option<Option<Arc<StarfishFfi>>>> = Mutex::new(None);
static ACB_FFI_CACHE: Mutex<Option<Option<Arc<AcbFfi>>>> = Mutex::new(None);

fn lazy_starfish_ffi() -> Option<Arc<StarfishFfi>> {
    let mut g = STARFISH_FFI_CACHE.lock().ok()?;
    if g.is_none() {
        *g = Some(StarfishFfi::try_load().map(Arc::new));
    }
    g.as_ref().and_then(|o| o.clone())
}

fn lazy_acb_ffi() -> Option<Arc<AcbFfi>> {
    let mut g = ACB_FFI_CACHE.lock().ok()?;
    if g.is_none() {
        *g = Some(AcbFfi::try_load().map(Arc::new));
    }
    g.as_ref().and_then(|o| o.clone())
}

pub struct StarfishMediaBackend {
    http: Arc<dyn HttpClient>,
    app_id: String,
    desired_area: (i32, i32, i32, i32),
    shared: Arc<SharedState>,
    worker: Option<JoinHandle<()>>,
    stream_ua: String,
    playback_profile: PlaybackProfile,
    audio_only: bool,
}

impl StarfishMediaBackend {
    pub fn new(http: Arc<dyn HttpClient>) -> Self {
        let app_id = std::env::var("APPID")
            .or_else(|_| std::env::var("WEBOS_APP_ID"))
            .unwrap_or_else(|_| "com.rusttube.app".into());
        let desired_area = (0, 0, 1920, 1080);
        Self {
            http, app_id, desired_area,
            shared: Arc::new(SharedState::new(desired_area)),
            worker: None,
            stream_ua: "Mozilla/5.0 (DirectFB; Linux x86_64) Cobalt/4.13031-qa (unlike Gecko) Starboard/1".to_string(),
            playback_profile: PlaybackProfile::default(),
            audio_only: false,
        }
    }

    pub fn has_hardware_starfish(&self) -> bool {
        STARFISH_FFI_CACHE.lock().ok().and_then(|g| g.as_ref().map(|o| o.is_some())).unwrap_or(false)
    }
}

impl MediaBackend for StarfishMediaBackend {
    fn name(&self) -> &'static str {
        if self.has_hardware_starfish() {
            "Starfish HW (libplayerAPIs + AcbAPI)"
        } else if crate::is_webos_runtime() {
            "Starfish HW (lazy)"
        } else {
            "Starfish Stream Demuxer (Host)"
        }
    }

    fn open_playback(&mut self, info: &PlaybackInfo, max_height: u32) -> Result<()> {
        self.open_playback_with_audio(info, max_height, None)
    }

    fn open_playback_with_audio(&mut self, info: &PlaybackInfo, max_height: u32, audio_idx: Option<usize>) -> Result<()> {
        self.open_playback_at(info, max_height, audio_idx, 0.0)
    }

    fn open_playback_at(
        &mut self,
        info: &PlaybackInfo,
        max_height: u32,
        audio_idx: Option<usize>,
        start_secs: f64,
    ) -> Result<()> {
        let _ = self.stop();
        let mut prof = self.playback_profile;
        prof.max_height = max_height;
        let selected = select_streams_with_profile(info, prof, audio_idx);
        if selected.video.is_none() && selected.hls_live_url.is_none() {
            return Err(Error::Media("Нет поддерживаемого аппаратного H.264/AAC или HLS потока".into()));
        }
        self.shared = Arc::new(SharedState::new(self.desired_area));
        self.shared.audio_only.store(self.audio_only, Ordering::Relaxed);
        self.shared.init_start_secs(start_secs);
        self.shared.set_state(PlaybackState::Buffering);
        let shared = self.shared.clone();
        let http = self.http.clone();
        let app_id = self.app_id.clone();
        let stream_ua = self.stream_ua.clone();

        let handle = std::thread::spawn(move || {
            let sf = lazy_starfish_ffi();
            let acb = lazy_acb_ffi();
            if let Some(hls_url) = selected.hls_live_url {
                run_hls_loop(&http, sf, acb, &app_id, &hls_url, max_height, &shared, &stream_ua);
            } else if let Some(vstream) = selected.video {
                run_mp4_loop(&http, sf, acb, &app_id, &vstream, selected.audio.as_ref(), &shared, &stream_ua);
            }
        });
        self.worker = Some(handle);
        Ok(())
    }

    fn set_stream_user_agent(&mut self, ua: &str) {
        if !ua.is_empty() {
            self.stream_ua = ua.to_string();
        }
    }

    fn set_playback_profile(&mut self, profile: PlaybackProfile) {
        self.playback_profile = profile;
    }

    fn set_video_area(&mut self, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
        self.desired_area = (x, y, w, h);
        if let Ok(mut g) = self.shared.video_area.lock() { *g = (x, y, w, h); }
        self.shared.area_dirty.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn set_audio_only(&mut self, audio_only: bool) {
        self.audio_only = audio_only;
        self.shared.audio_only.store(audio_only, Ordering::Relaxed);
    }

    fn play(&mut self) -> Result<()> {
        self.shared.paused.store(false, Ordering::Relaxed);
        if self.shared.get_state() == PlaybackState::Paused { self.shared.set_state(PlaybackState::Playing); }
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        self.shared.paused.store(true, Ordering::Relaxed);
        if self.shared.get_state() == PlaybackState::Playing { self.shared.set_state(PlaybackState::Paused); }
        Ok(())
    }

    fn seek_secs(&mut self, position_secs: f64) -> Result<()> {
        let ms = (position_secs.max(0.0) * 1000.0) as i64;
        self.shared.seek_target_ms.store(ms, Ordering::Relaxed);
        self.shared.position_ms.store(ms as u64, Ordering::Relaxed);
        Ok(())
    }

    fn set_speed(&mut self, speed: f32) -> Result<()> {
        self.shared.speed_x100.store((speed.clamp(0.5, 2.0) * 100.0).round() as u32, Ordering::Relaxed);
        Ok(())
    }

    fn set_muted(&mut self, muted: bool) -> Result<()> {
        self.shared.muted.store(muted, Ordering::Relaxed);
        Ok(())
    }

    fn position_secs(&self) -> f64 { self.shared.position_ms.load(Ordering::Relaxed) as f64 / 1000.0 }
    fn buffered_secs(&self) -> f64 { self.shared.buffered_ms.load(Ordering::Relaxed) as f64 / 1000.0 }
    fn state(&self) -> PlaybackState { self.shared.get_state() }
    fn abr_metrics(&self) -> (u32, u32) {
        (
            self.shared.stall_count.load(Ordering::Relaxed),
            self.shared.last_kbps.load(Ordering::Relaxed),
        )
    }

    fn last_error(&self) -> Option<String> { self.shared.last_error.lock().ok().and_then(|g| g.clone()) }

    fn stop(&mut self) -> Result<()> {
        self.shared.stop_flag.store(true, Ordering::Relaxed);
        if let Some(h) = self.worker.take() { let _ = h.join(); }
        self.shared.set_state(PlaybackState::Idle);
        Ok(())
    }
}

impl Drop for StarfishMediaBackend {
    fn drop(&mut self) { let _ = self.stop(); }
}

struct EsPacket { data: Vec<u8>, pts_secs: f64, is_keyframe: bool }

struct SeekCancelToken {
    cur: Mutex<Arc<AtomicBool>>,
}

impl SeekCancelToken {
    fn new() -> Self {
        Self {
            cur: Mutex::new(Arc::new(AtomicBool::new(false))),
        }
    }

    fn current(&self) -> Arc<AtomicBool> {
        self.cur
            .lock()
            .map(|g| Arc::clone(&*g))
            .unwrap_or_else(|_| Arc::new(AtomicBool::new(false)))
    }

    fn cancel_and_rotate(&self) -> Arc<AtomicBool> {
        let next = Arc::new(AtomicBool::new(false));
        if let Ok(mut g) = self.cur.lock() {
            g.store(true, Ordering::Release);
            *g = Arc::clone(&next);
        }
        next
    }

    fn cancel_all(&self) {
        if let Ok(g) = self.cur.lock() {
            g.store(true, Ordering::Release);
        }
    }
}

/// Rotates and cancels any in-flight segment request BEFORE publishing the new
/// seek generation and target segment index so the worker never binds the old
/// (about-to-be-cancelled) token to the newly requested target segment.
fn schedule_segment_seek(
    cancel: &SeekCancelToken,
    seek_gen: &AtomicU64,
    seek_idx: &AtomicI64,
    new_gen: u64,
    target_idx: usize,
) {
    cancel.cancel_and_rotate();
    seek_gen.store(new_gen, Ordering::Release);
    seek_idx.store(target_idx as i64, Ordering::Release);
}

fn apply_stream_headers(req: HttpRequest, ua: &str) -> HttpRequest {
    let req = req.with_header("User-Agent", ua).with_header("Accept", "*/*");
    if ua.starts_with("com.google.ios.") || ua.starts_with("com.google.android.") {
        return req;
    }
    let referer = if ua.contains("Cobalt") || ua.contains("Tizen") || ua.contains("SMART-TV") || ua.contains("Web0S") {
        concat!("https:", "/", "/www.youtube.com/tv")
    } else {
        concat!("https:", "/", "/www.youtube.com/")
    };
    req.with_header("Origin", concat!("https:", "/", "/www.youtube.com"))
        .with_header("Referer", referer)
        .with_header("DNT", "?1")
}

fn fetch_range(
    http: &Arc<dyn HttpClient>,
    url: &str,
    start: u64,
    end: u64,
    ua: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<u8>> {
    let req = apply_stream_headers(
        HttpRequest::get(url).with_header("Range", format!("bytes={}-{}", start, end)),
        ua,
    )
    .with_timeout_ms(12000)
    .with_cancel_flag(Arc::clone(cancel));
    let resp = http.execute(&req)?;
    if resp.status != 200 && resp.status != 206 {
        return Err(Error::HttpStatus { status: resp.status, body: String::new() });
    }
    Ok(resp.body)
}

fn fetch_mp4_init(
    http: &Arc<dyn HttpClient>,
    url: &str,
    ua: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<(Mp4Init, Vec<u8>)> {
    let mut chunk_end = 262_143u64;
    for _ in 0..3 {
        let bytes = fetch_range(http, url, 0, chunk_end, ua, cancel)?;
        let init = parse_init(&bytes);
        let has_track = init.video.is_some() || init.audio.is_some();
        let has_sidx = !init.segments.is_empty();
        if has_track && (has_sidx || !init.is_fragmented || bytes.len() < chunk_end as usize) {
            return Ok((init, bytes));
        }
        chunk_end = (chunk_end + 1) * 4 - 1;
    }
    let bytes = fetch_range(http, url, 0, 524_287, ua, cancel)?;
    let init = parse_init(&bytes);
    Ok((init, bytes))
}

fn build_video_packets(samples: &[Mp4Sample], buf: &[u8], buf_base_off: u64, avc: Option<&AvcConfig>, out: &mut VecDeque<EsPacket>) {
    for s in samples {
        let rel = s.offset.saturating_sub(buf_base_off) as usize;
        let end = rel.saturating_add(s.size as usize);
        if end > buf.len() { continue; }
        let payload = match avc {
            Some(cfg) => avcc_to_annexb(cfg, &buf[rel..end], s.is_keyframe),
            None => buf[rel..end].to_vec(),
        };
        if !payload.is_empty() { out.push_back(EsPacket { data: payload, pts_secs: s.pts_secs, is_keyframe: s.is_keyframe }); }
    }
}

fn build_audio_packets(samples: &[Mp4Sample], buf: &[u8], buf_base_off: u64, aac: &AacConfig, out: &mut VecDeque<EsPacket>) {
    for s in samples {
        let rel = s.offset.saturating_sub(buf_base_off) as usize;
        let end = rel.saturating_add(s.size as usize);
        if end > buf.len() { continue; }
        let adts = wrap_adts(aac, &buf[rel..end]);
        if !adts.is_empty() { out.push_back(EsPacket { data: adts, pts_secs: s.pts_secs, is_keyframe: true }); }
    }
}

fn sleep_interruptible(stop: &AtomicBool, total_ms: u64) {
    let mut rem = total_ms;
    while rem > 0 && !stop.load(Ordering::Relaxed) {
        let step = rem.min(25);
        std::thread::sleep(Duration::from_millis(step));
        rem -= step;
    }
}

fn is_fatal_403_error(err: &Error) -> Option<u16> {
    match err {
        Error::HttpStatus { status, .. } if *status == 403 || *status == 410 => Some(*status),
        _ => None,
    }
}

fn run_mp4_loop(
    http: &Arc<dyn HttpClient>,
    sf: Option<Arc<StarfishFfi>>,
    acb: Option<Arc<AcbFfi>>,
    app_id: &str,
    vstream: &VideoStream,
    astream: Option<&AudioStream>,
    shared: &Arc<SharedState>,
    ua: &str,
) {
    // Fetch audio init in parallel with video init to save 1 full RTT on startup.
    let a_init_handle = astream.map(|as_ref| {
        let http_a = Arc::clone(http);
        let url_a = as_ref.url.clone();
        let ua_a = ua.to_string();
        let stop_a = Arc::clone(&shared.stop_flag);
        std::thread::spawn(move || fetch_mp4_init(&http_a, &url_a, &ua_a, &stop_a))
    });

    let (v_init, v_head) = match fetch_mp4_init(http, &vstream.url, ua, &shared.stop_flag) {
        Ok(v) => v,
        Err(e) => {
            if let Some(h) = a_init_handle {
                let _ = h.join();
            }
            if let Some(code) = is_fatal_403_error(&e) {
                http.reset_connections();
                shared.set_error(format!("HTTP {}: срок действия видеопотока истёк", code));
            } else {
                shared.set_error(format!("Ошибка загрузки видеопотока: {}", e));
            }
            return;
        }
    };
    let v_codec = if vstream.codec.starts_with("vp09") || vstream.codec.starts_with("vp9") { "VP9" } else { "H264" };
    let v_track = match v_init.video.as_ref() {
        Some(t) => t.clone(),
        None => {
            if let Some(h) = a_init_handle {
                let _ = h.join();
            }
            shared.set_error("Не найдена видеодорожка в MP4".into());
            return;
        }
    };
    let avc: Option<AvcConfig> = if v_codec == "VP9" {
        None
    } else {
        match v_track.avc.clone() {
            Some(a) => Some(a),
            None => {
                if let Some(h) = a_init_handle {
                    let _ = h.join();
                }
                shared.set_error("Отсутствует avcC конфигурация H.264".into());
                return;
            }
        }
    };

    let (a_init_opt, _a_head) = if let Some(h) = a_init_handle {
        match h.join() {
            Ok(Ok((ai, ah))) => (Some(ai), ah),
            Ok(Err(e)) => {
                if let Some(code) = is_fatal_403_error(&e) {
                    http.reset_connections();
                    shared.set_error(format!("HTTP {}: срок действия аудиопотока истёк", code));
                    return;
                }
                (None, Vec::new())
            }
            Err(_) => (None, Vec::new()),
        }
    } else if v_init.audio.is_some() {
        (Some(v_init.clone()), v_head.clone())
    } else {
        (None, Vec::new())
    };
    let a_track = a_init_opt.as_ref().and_then(|ai| ai.audio.clone());
    let aac = a_track.as_ref().and_then(|t| t.aac.clone()).unwrap_or(AacConfig {
        object_type: 2, sample_rate_index: 3, sample_rate: 48000, channels: 2,
    });

    let width = avc.as_ref().map(|a| a.width).filter(|&w| w > 0).unwrap_or_else(|| vstream.width.max(1280));
    let height = avc.as_ref().map(|a| a.height).filter(|&h| h > 0).unwrap_or_else(|| vstream.height.max(720));
    let fps = vstream.fps.clamp(24, 60);
    let audio_only = shared.audio_only.load(Ordering::Relaxed) && a_track.is_some();
    let initial_seek_ms = shared.seek_target_ms.swap(-1, Ordering::Relaxed);
    let start_secs = if initial_seek_ms > 0 { initial_seek_ms as f64 / 1000.0 } else { 0.0 };
    shared.position_ms.store((start_secs * 1000.0) as u64, Ordering::Relaxed);

    let mut session = if let Some(sf_ffi) = sf {
        match StarfishSession::open(sf_ffi, acb, app_id, v_codec, width, height, fps, start_secs, aac.sample_rate, aac.channels, shared.get_area(), audio_only) {
            Ok(s) => Some(s),
            Err(e) => { shared.set_error(format!("Starfish HW: {}", e)); return; }
        }
    } else { None };

    let mut v_queue: VecDeque<EsPacket> = VecDeque::new();
    let mut a_queue: VecDeque<EsPacket> = VecDeque::new();
    let mut v_eof = audio_only;
    let mut a_eof = a_track.is_none();

    let v_seek_gen = Arc::new(AtomicU64::new(0));
    let v_init_idx = if start_secs > 0.0 && v_init.is_fragmented {
        v_init.segments.iter().rposition(|s| s.start_secs <= start_secs).unwrap_or(0) as i64
    } else {
        -1
    };
    let v_seek_idx = Arc::new(AtomicI64::new(v_init_idx));
    let v_seek_cancel = Arc::new(SeekCancelToken::new());
    let a_seek_gen = Arc::new(AtomicU64::new(0));
    let a_init_idx = if start_secs > 0.0 {
        a_init_opt
            .as_ref()
            .filter(|ai| ai.is_fragmented)
            .map(|ai| ai.segments.iter().rposition(|s| s.start_secs <= start_secs).unwrap_or(0) as i64)
            .unwrap_or(-1)
    } else {
        -1
    };
    let a_seek_idx = Arc::new(AtomicI64::new(a_init_idx));
    let a_seek_cancel = Arc::new(SeekCancelToken::new());

    let mut v_thread: Option<JoinHandle<()>> = None;
    let mut a_thread: Option<JoinHandle<()>> = None;

    rusttube_core::rt_info!(
        "starfish",
        "mp4 pipeline start: video={}x{}@{}fps {} v_segs={} a_segs={} audio_only={} start={:.2}s",
        vstream.width,
        vstream.height,
        vstream.fps,
        vstream.codec,
        v_init.segments.len(),
        a_init_opt.as_ref().map(|ai| ai.segments.len()).unwrap_or(0),
        audio_only,
        start_secs
    );
    let v_rx = if !audio_only && v_init.is_fragmented && !v_init.segments.is_empty() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<(u64, Vec<EsPacket>, bool)>(4);
        let http_v = http.clone();
        let url_v = vstream.url.clone();
        let segs_v = v_init.segments.clone();
        let track_v = v_track.clone();
        let avc_v = avc.clone();
        let stop_v = shared.clone();
        let gen_v = v_seek_gen.clone();
        let sidx_v = v_seek_idx.clone();
        let cancel_v = v_seek_cancel.clone();
        let ua_v = ua.to_string();
        let handle = std::thread::spawn(move || {
            let mut idx = 0usize;
            let mut cur_gen = 0u64;
            let mut consecutive_errs: u32 = 0;
            let mut forbidden_retries: u32 = 0;
            let mut last_err_stall: Option<Instant> = None;
            while !stop_v.stop_flag.load(Ordering::Relaxed) {
                let req_idx = sidx_v.swap(-1, Ordering::AcqRel);
                if req_idx >= 0 {
                    idx = req_idx as usize;
                    cur_gen = gen_v.load(Ordering::Acquire);
                    consecutive_errs = 0;
                }
                if idx >= segs_v.len() {
                    if tx.send((cur_gen, Vec::new(), true)).is_err() {
                        break;
                    }
                    while !stop_v.stop_flag.load(Ordering::Relaxed) && sidx_v.load(Ordering::Acquire) < 0 {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    continue;
                }
                let seg = &segs_v[idx];
                let req_cancel = cancel_v.current();
                let dl_start = Instant::now();
                match fetch_range(&http_v, &url_v, seg.byte_offset, seg.byte_offset + seg.byte_size.saturating_sub(1), &ua_v, &req_cancel) {
                    Ok(seg_bytes) => {
                        if req_cancel.load(Ordering::Acquire) || sidx_v.load(Ordering::Acquire) >= 0 {
                            rusttube_core::rt_debug!("starfish", "v_worker: aborted seg={} due to seek/cancel (gen={})", idx, cur_gen);
                            continue;
                        }
                        let seg_idx = idx;
                        idx += 1;
                        let ms = dl_start.elapsed().as_millis().max(1) as u64;
                        let kbps = ((seg_bytes.len() as u64) * 8 / ms).min(u32::MAX as u64) as u32;
                        stop_v.last_kbps.store(kbps, Ordering::Relaxed);
                        if ms >= 1200 {
                            rusttube_core::rt_warn!("starfish", "slow video seg={} ({}B, {}ms, {}kbps)", seg_idx, seg_bytes.len(), ms, kbps);
                        }
                        consecutive_errs = 0;
                        forbidden_retries = 0;
                        let samples = parse_fragment(&seg_bytes, &track_v);
                        let mut pkts = VecDeque::with_capacity(samples.len());
                        build_video_packets(&samples, &seg_bytes, 0, avc_v.as_ref(), &mut pkts);
                        let eof = idx >= segs_v.len();
                        if tx.send((cur_gen, pkts.into(), eof)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        if stop_v.stop_flag.load(Ordering::Relaxed) {
                            break;
                        }
                        if req_cancel.load(Ordering::Acquire) || sidx_v.load(Ordering::Acquire) >= 0 {
                            continue;
                        }
                        if let Some(code) = is_fatal_403_error(&e) {
                            http_v.reset_connections();
                            forbidden_retries += 1;
                            if forbidden_retries <= 1 {
                                sleep_interruptible(&stop_v.stop_flag, 250);
                                continue;
                            }
                            stop_v.set_error(format!("HTTP {}: срок действия видеопотока истёк", code));
                            stop_v.stop_flag.store(true, Ordering::Relaxed);
                            break;
                        }
                        consecutive_errs += 1;
                        if stop_v.v_queue_empty.load(Ordering::Relaxed)
                            && !stop_v.paused.load(Ordering::Relaxed)
                            && last_err_stall.map(|t| t.elapsed() >= Duration::from_secs(2)).unwrap_or(true)
                        {
                            stop_v.stall_count.fetch_add(1, Ordering::Relaxed);
                            last_err_stall = Some(Instant::now());
                        }
                        if consecutive_errs > 4 {
                            stop_v.set_error(format!("Сбой загрузки видеосегмента: {}", e));
                            stop_v.stop_flag.store(true, Ordering::Relaxed);
                            break;
                        }
                        let backoff_ms = match consecutive_errs {
                            1 => 200,
                            2 => 500,
                            3 => 1200,
                            _ => 2500,
                        };
                        sleep_interruptible(&stop_v.stop_flag, backoff_ms);
                    }
                }
            }
        });
        v_thread = Some(handle);
        Some(rx)
    } else {
        None
    };

    struct ProgressiveMp4Window {
        samples: Vec<Mp4Sample>,
        idx: usize,
        chunk_start: u64,
        chunk_buf: Vec<u8>,
        consecutive_errs: u32,
    }
    let mut prog_mp4: Option<ProgressiveMp4Window> =
        if !v_init.is_fragmented && !v_track.samples.is_empty() {
            let mut all_samples = Vec::with_capacity(
                v_track.samples.len() + a_track.as_ref().map(|t| t.samples.len()).unwrap_or(0),
            );
            all_samples.extend(v_track.samples.iter().cloned());
            if let Some(ref at) = a_track {
                all_samples.extend(at.samples.iter().cloned());
            }
            all_samples.sort_by(|a, b| {
                a.dts_secs
                    .partial_cmp(&b.dts_secs)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let init_idx = if start_secs > 0.0 {
                all_samples
                    .iter()
                    .rposition(|s| s.is_video && s.is_keyframe && s.dts_secs <= start_secs)
                    .unwrap_or(0)
            } else {
                0
            };
            Some(ProgressiveMp4Window {
                samples: all_samples,
                idx: init_idx,
                chunk_start: 0,
                chunk_buf: v_head,
                consecutive_errs: 0,
            })
        } else {
            if v_rx.is_none() && !audio_only {
                v_eof = true;
                a_eof = true;
            }
            None
        };

    let a_rx = if let (Some(as_ref), Some(ref ai), Some(ref at)) = (astream, &a_init_opt, &a_track) {
        if ai.is_fragmented && !ai.segments.is_empty() {
            let (tx, rx) = std::sync::mpsc::sync_channel::<(u64, Vec<EsPacket>, bool)>(4);
            let http_a = http.clone();
            let url_a = as_ref.url.clone();
            let segs_a = ai.segments.clone();
            let track_a = at.clone();
            let aac_a = aac.clone();
            let stop_a = shared.clone();
            let gen_a = a_seek_gen.clone();
            let sidx_a = a_seek_idx.clone();
            let cancel_a = a_seek_cancel.clone();
            let ua_a = ua.to_string();
            let handle = std::thread::spawn(move || {
                let mut idx = 0usize;
                let mut cur_gen = 0u64;
                let mut consecutive_errs: u32 = 0;
                let mut forbidden_retries: u32 = 0;
                while !stop_a.stop_flag.load(Ordering::Relaxed) {
                    let req_idx = sidx_a.swap(-1, Ordering::AcqRel);
                    if req_idx >= 0 {
                        idx = req_idx as usize;
                        cur_gen = gen_a.load(Ordering::Acquire);
                        consecutive_errs = 0;
                    }
                    if idx >= segs_a.len() {
                        if tx.send((cur_gen, Vec::new(), true)).is_err() {
                            break;
                        }
                        while !stop_a.stop_flag.load(Ordering::Relaxed) && sidx_a.load(Ordering::Acquire) < 0 {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        continue;
                    }
                    let seg = &segs_a[idx];
                    let req_cancel = cancel_a.current();
                    let dl_start = Instant::now();
                    match fetch_range(&http_a, &url_a, seg.byte_offset, seg.byte_offset + seg.byte_size.saturating_sub(1), &ua_a, &req_cancel) {
                        Ok(seg_bytes) => {
                            if req_cancel.load(Ordering::Acquire) || sidx_a.load(Ordering::Acquire) >= 0 {
                                rusttube_core::rt_debug!("starfish", "a_worker: aborted seg={} due to seek/cancel (gen={})", idx, cur_gen);
                                continue;
                            }
                            let seg_idx = idx;
                            idx += 1;
                            let ms = dl_start.elapsed().as_millis().max(1) as u64;
                            if ms >= 1200 {
                                rusttube_core::rt_warn!("starfish", "slow audio seg={} ({}B, {}ms)", seg_idx, seg_bytes.len(), ms);
                            }
                            consecutive_errs = 0;
                            forbidden_retries = 0;
                            let samples = parse_fragment(&seg_bytes, &track_a);
                            let mut pkts = VecDeque::with_capacity(samples.len());
                            build_audio_packets(&samples, &seg_bytes, 0, &aac_a, &mut pkts);
                            let eof = idx >= segs_a.len();
                            if tx.send((cur_gen, pkts.into(), eof)).is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            if stop_a.stop_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            if req_cancel.load(Ordering::Acquire) || sidx_a.load(Ordering::Acquire) >= 0 {
                                continue;
                            }
                            if let Some(code) = is_fatal_403_error(&e) {
                                http_a.reset_connections();
                                forbidden_retries += 1;
                                if forbidden_retries <= 1 {
                                    sleep_interruptible(&stop_a.stop_flag, 250);
                                    continue;
                                }
                                stop_a.set_error(format!("HTTP {}: срок действия аудиопотока истёк", code));
                                stop_a.stop_flag.store(true, Ordering::Relaxed);
                                break;
                            }
                            consecutive_errs += 1;
                            if consecutive_errs > 4 {
                                stop_a.set_error(format!("Сбой загрузки аудиосегмента: {}", e));
                                stop_a.stop_flag.store(true, Ordering::Relaxed);
                                break;
                            }
                            let backoff_ms = match consecutive_errs {
                                1 => 200,
                                2 => 500,
                                3 => 1200,
                                _ => 2500,
                            };
                            sleep_interruptible(&stop_a.stop_flag, backoff_ms);
                        }
                    }
                }
            });
            a_thread = Some(handle);
            a_eof = false;
            Some(rx)
        } else {
            a_eof = true;
            None
        }
    } else {
        None
    };

    let mut cur_seek_gen = 0u64;
    let mut clock_secs = start_secs;
    let mut last_hw_sync: Option<Instant> = None;
    let mut last_tick = Instant::now();
    let mut last_play_try = Instant::now() - Duration::from_secs(1);
    let mut last_stall_at: Option<Instant> = None;
    let mut applied_speed_x100 = 0u32;
    let mut was_paused = false;
    let mut resetting_since: Option<Instant> = None;
    let mut consec_buf_full: u32 = 0;
    let mut last_diag_warn: Option<Instant> = None;
    shared.set_state(PlaybackState::Buffering);

    while !shared.stop_flag.load(Ordering::Relaxed) {
        let can_seek = match session.as_ref() {
            None => true,
            Some(s) => s.status.loaded.load(Ordering::Acquire) != 0,
        };
        let seek_ms = if can_seek { shared.seek_target_ms.swap(-1, Ordering::Relaxed) } else { -1 };
        if seek_ms >= 0 {
            let target_s = seek_ms as f64 / 1000.0;
            // In-queue fast-skip for short forward seeks (e.g. SponsorBlock skips) when target keyframe is already buffered.
            let in_queue_kf = if !audio_only && target_s >= clock_secs {
                let v_has = v_queue
                    .iter()
                    .position(|p| p.is_keyframe && p.pts_secs >= target_s - 0.5 && p.pts_secs <= target_s + 2.5);
                let a_ok = a_track.is_none()
                    || a_queue.back().map(|p| p.pts_secs >= target_s).unwrap_or(false);
                if a_ok { v_has } else { None }
            } else {
                None
            };
            if let Some(kf_pos) = in_queue_kf {
                for _ in 0..kf_pos {
                    v_queue.pop_front();
                }
                let actual_s = v_queue.front().map(|p| p.pts_secs).unwrap_or(target_s);
                while a_queue.front().map(|p| p.pts_secs < actual_s - 0.05).unwrap_or(false) {
                    a_queue.pop_front();
                }
                if let Some(ref mut s) = session {
                    let _ = s.seek_ms((actual_s * 1000.0) as i64);
                    resetting_since = Some(Instant::now());
                }
                clock_secs = actual_s;
                last_hw_sync = None;
                shared.position_ms.store((actual_s * 1000.0) as u64, Ordering::Relaxed);
            } else {
                v_queue.clear();
                a_queue.clear();
                cur_seek_gen += 1;
                rusttube_core::rt_debug!("starfish", "mp4 seek_gen={} target={:.2}s", cur_seek_gen, target_s);
                if !audio_only && v_init.is_fragmented {
                    let idx = v_init.segments.iter().rposition(|s| s.start_secs <= target_s).unwrap_or(0);
                    schedule_segment_seek(&v_seek_cancel, &v_seek_gen, &v_seek_idx, cur_seek_gen, idx);
                    if let Some(ref rx) = v_rx {
                        while rx.try_recv().is_ok() {}
                    }
                    v_eof = false;
                } else if let Some(ref mut prog) = prog_mp4 {
                    prog.idx = prog
                        .samples
                        .iter()
                        .rposition(|s| s.is_video && s.is_keyframe && s.dts_secs <= target_s)
                        .unwrap_or(0);
                    prog.consecutive_errs = 0;
                    v_eof = false;
                    a_eof = a_track.is_none();
                }
                if let Some(ref ai) = a_init_opt {
                    if ai.is_fragmented {
                        let idx = ai.segments.iter().rposition(|s| s.start_secs <= target_s).unwrap_or(0);
                        schedule_segment_seek(&a_seek_cancel, &a_seek_gen, &a_seek_idx, cur_seek_gen, idx);
                        if let Some(ref rx) = a_rx {
                            while rx.try_recv().is_ok() {}
                        }
                        a_eof = false;
                    }
                }
                if let Some(ref mut s) = session {
                    let _ = s.seek_ms(seek_ms);
                    resetting_since = Some(Instant::now());
                }
                clock_secs = target_s;
                last_hw_sync = None;
                shared.position_ms.store(seek_ms as u64, Ordering::Relaxed);
            }
        }

        if shared.area_dirty.swap(false, Ordering::Relaxed) {
            if let Some(ref mut s) = session { s.set_window(shared.get_area()); }
        }

        if let Some(ref rx) = v_rx {
            while v_queue.len() < 360 {
                match rx.try_recv() {
                    Ok((g, pkts, eof)) => {
                        if g == cur_seek_gen {
                            v_queue.extend(pkts);
                            if eof { v_eof = true; }
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        v_eof = true;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        if let Some(ref rx) = a_rx {
            while a_queue.len() < 480 {
                match rx.try_recv() {
                    Ok((g, pkts, eof)) => {
                        if g == cur_seek_gen {
                            a_queue.extend(pkts);
                            if eof { a_eof = true; }
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        a_eof = true;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        if let Some(ref mut prog) = prog_mp4 {
            while !shared.stop_flag.load(Ordering::Relaxed)
                && prog.idx < prog.samples.len()
                && v_queue.len() < 120
                && a_queue.len() < 240
            {
                let s = &prog.samples[prog.idx];
                let s_end = s.offset.saturating_add(s.size as u64);
                if s.offset < prog.chunk_start || s_end > prog.chunk_start + prog.chunk_buf.len() as u64 {
                    let window_end = s.offset.saturating_add(524_287).max(s_end.saturating_sub(1));
                    let dl_start = Instant::now();
                    match fetch_range(http, &vstream.url, s.offset, window_end, ua, &shared.stop_flag) {
                        Ok(body) if !body.is_empty() => {
                            let ms = dl_start.elapsed().as_millis().max(1) as u64;
                            let kbps = ((body.len() as u64) * 8 / ms).min(u32::MAX as u64) as u32;
                            shared.last_kbps.store(kbps, Ordering::Relaxed);
                            prog.consecutive_errs = 0;
                            prog.chunk_start = s.offset;
                            prog.chunk_buf = body;
                        }
                        Ok(_) => {
                            prog.idx = prog.samples.len();
                            break;
                        }
                        Err(e) => {
                            if shared.stop_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            if let Some(code) = is_fatal_403_error(&e) {
                                http.reset_connections();
                                shared.set_error(format!("HTTP {}: срок действия видеопотока истёк", code));
                                shared.stop_flag.store(true, Ordering::Relaxed);
                                break;
                            }
                            prog.consecutive_errs += 1;
                            if v_queue.is_empty()
                                && !shared.paused.load(Ordering::Relaxed)
                                && last_stall_at.map(|t| t.elapsed() >= Duration::from_secs(2)).unwrap_or(true)
                            {
                                shared.stall_count.fetch_add(1, Ordering::Relaxed);
                                last_stall_at = Some(Instant::now());
                            }
                            if prog.consecutive_errs > 4 {
                                shared.set_error(format!("Сбой загрузки MP4-окна: {}", e));
                                shared.stop_flag.store(true, Ordering::Relaxed);
                                break;
                            }
                            sleep_interruptible(&shared.stop_flag, 250);
                            break;
                        }
                    }
                }
                let rel = s.offset.saturating_sub(prog.chunk_start) as usize;
                let rel_end = rel.saturating_add(s.size as usize);
                if rel_end <= prog.chunk_buf.len() {
                    if s.is_video {
                        if audio_only {
                            prog.idx += 1;
                            continue;
                        }
                        let payload = match avc.as_ref() {
                            Some(cfg) => avcc_to_annexb(cfg, &prog.chunk_buf[rel..rel_end], s.is_keyframe),
                            None => prog.chunk_buf[rel..rel_end].to_vec(),
                        };
                        if !payload.is_empty() {
                            v_queue.push_back(EsPacket { data: payload, pts_secs: s.pts_secs, is_keyframe: s.is_keyframe });
                        }
                    } else {
                        let adts = wrap_adts(&aac, &prog.chunk_buf[rel..rel_end]);
                        if !adts.is_empty() {
                            a_queue.push_back(EsPacket { data: adts, pts_secs: s.pts_secs, is_keyframe: true });
                        }
                    }
                }
                prog.idx += 1;
            }
            if prog.idx >= prog.samples.len() {
                v_eof = true;
                a_eof = true;
            }
        }

        shared.v_queue_empty.store(v_queue.is_empty(), Ordering::Relaxed);
        let buf_end = if audio_only {
            a_queue.back().map(|p| p.pts_secs).unwrap_or(clock_secs)
        } else {
            v_queue.back().map(|p| p.pts_secs).unwrap_or(clock_secs)
        };
        shared.buffered_ms.store((buf_end * 1000.0) as u64, Ordering::Relaxed);
        let paused = shared.paused.load(Ordering::Relaxed);
        let speed_x100 = shared.speed_x100.load(Ordering::Relaxed);

        if let Some(ref mut s) = session {
            s.poll_display();
            if s.status.error.load(Ordering::Acquire) != 0 {
                shared.set_error(s.status.format_error());
                break;
            }
            if paused != was_paused {
                if paused { let _ = s.pause(); } else { let _ = s.play(); }
                was_paused = paused;
            }
            if s.display_bound && speed_x100 != applied_speed_x100 {
                let _ = s.set_play_rate(speed_x100 as f32 / 100.0);
                applied_speed_x100 = speed_x100;
            }

            let hw_started = s.status.frame_ns.load(Ordering::Acquire) >= 0;
            if !paused
                && hw_started
                && !audio_only
                && !v_eof
                && v_queue.is_empty()
                && last_stall_at.map(|t| t.elapsed() >= Duration::from_secs(2)).unwrap_or(true)
            {
                shared.stall_count.fetch_add(1, Ordering::Relaxed);
                last_stall_at = Some(Instant::now());
            }
            let feed_limit = clock_secs + if hw_started || audio_only { 6.0 } else { 8.0 };
            let muted = shared.muted.load(Ordering::Relaxed);
            let mut feed_err: Option<String> = None;
            let mut a_full = false;
            let mut v_full = false;
            let mut fed_this_tick: u32 = 0;
            const MAX_PACKETS_PER_TICK: u32 = 128;
            // Interleave audio & video packets by PTS so Starfish multiqueue never starves
            // video behind a 6-8s audio burst (which can trigger <=1 FPS stalls on webOS 3.5).
            while fed_this_tick < MAX_PACKETS_PER_TICK {
                if muted {
                    while let Some(pkt) = a_queue.front() {
                        if pkt.pts_secs <= feed_limit {
                            a_queue.pop_front();
                        } else {
                            break;
                        }
                    }
                }
                let a_pts = if !muted && !a_full {
                    a_queue.front().filter(|p| p.pts_secs <= feed_limit).map(|p| p.pts_secs)
                } else {
                    None
                };
                let v_pts = if !v_full {
                    v_queue.front().filter(|p| p.pts_secs <= feed_limit).map(|p| p.pts_secs)
                } else {
                    None
                };
                let feed_video = match (a_pts, v_pts) {
                    (Some(ap), Some(vp)) => vp <= ap,
                    (None, Some(_)) => true,
                    (Some(_), None) => false,
                    (None, None) => break,
                };
                if feed_video {
                    if let Some(pkt) = v_queue.front() {
                        match s.feed_packet(&pkt.data, pkt.pts_secs, true) {
                            Ok(true) => {
                                v_queue.pop_front();
                                fed_this_tick += 1;
                            }
                            Ok(false) => { v_full = true; }
                            Err(e) => { feed_err = Some(e.to_string()); break; }
                        }
                    }
                } else if let Some(pkt) = a_queue.front() {
                    match s.feed_packet(&pkt.data, pkt.pts_secs, false) {
                        Ok(true) => {
                            a_queue.pop_front();
                            fed_this_tick += 1;
                        }
                        Ok(false) => { a_full = true; }
                        Err(e) => { feed_err = Some(e.to_string()); break; }
                    }
                }
            }
            if let Some(e) = feed_err {
                shared.set_error(e);
                break;
            }
            if (a_full || v_full) && fed_this_tick == 0 && !paused {
                consec_buf_full = consec_buf_full.saturating_add(1);
                if consec_buf_full >= 25
                    && last_diag_warn.map(|t| t.elapsed() >= Duration::from_secs(3)).unwrap_or(true)
                {
                    rusttube_core::rt_warn!(
                        "starfish",
                        "repeated BufferFull (ticks={}, a_full={}, v_full={}, clk={:.2}s, vq={}, aq={})",
                        consec_buf_full,
                        a_full,
                        v_full,
                        clock_secs,
                        v_queue.len(),
                        a_queue.len()
                    );
                    last_diag_warn = Some(Instant::now());
                }
            } else if fed_this_tick > 0 {
                consec_buf_full = 0;
            }

            let mut is_resetting = s.status.resetting.load(Ordering::Acquire) != 0;
            if is_resetting {
                if resetting_since
                    .map(|t| t.elapsed() >= Duration::from_millis(800))
                    .unwrap_or(true)
                {
                    s.status.resetting.store(0, Ordering::Release);
                    resetting_since = None;
                    is_resetting = false;
                }
            } else {
                resetting_since = None;
            }
            if !paused
                && !is_resetting
                && s.status.playing.load(Ordering::Acquire) == 0
                && last_play_try.elapsed() >= Duration::from_millis(250)
            {
                let _ = s.play();
                last_play_try = Instant::now();
            }

            let frame_ns = s.status.frame_ns.load(Ordering::Acquire);
            if frame_ns >= 0 {
                let hw_secs = frame_ns as f64 / 1e9;
                if hw_secs > clock_secs {
                    clock_secs = hw_secs;
                    last_hw_sync = Some(Instant::now());
                    shared.position_ms.store((clock_secs * 1000.0) as u64, Ordering::Relaxed);
                } else if paused {
                    last_hw_sync = Some(Instant::now());
                } else if let Some(synced_at) = last_hw_sync {
                    // Interpolate smoothly between Starfish frame callbacks (capped to avoid runaway during stalls).
                    let rate = (speed_x100.max(25) as f64) / 100.0;
                    let interp_secs = clock_secs + synced_at.elapsed().as_secs_f64().min(0.25) * rate;
                    let prev_ms = shared.position_ms.load(Ordering::Relaxed);
                    let next_ms = (interp_secs * 1000.0) as u64;
                    if next_ms > prev_ms {
                        shared.position_ms.store(next_ms, Ordering::Relaxed);
                    }
                }
                shared.set_state(if paused { PlaybackState::Paused } else { PlaybackState::Playing });
            } else if audio_only && s.status.playing.load(Ordering::Acquire) != 0 {
                let dt = last_tick.elapsed().as_secs_f64().min(0.25);
                last_tick = Instant::now();
                if !paused {
                    clock_secs += dt * (speed_x100.max(25) as f64 / 100.0);
                    shared.position_ms.store((clock_secs * 1000.0) as u64, Ordering::Relaxed);
                }
                shared.set_state(if paused { PlaybackState::Paused } else { PlaybackState::Playing });
            }

            if v_eof && a_eof && v_queue.is_empty() && a_queue.is_empty() {
                s.push_eos();
                if s.status.ended.load(Ordering::Acquire) != 0 {
                    shared.set_state(PlaybackState::Ended);
                    break;
                }
            }
        } else {
            let dt = last_tick.elapsed().as_secs_f64();
            last_tick = Instant::now();
            if !paused {
                clock_secs += dt * (speed_x100 as f64 / 100.0);
                shared.position_ms.store((clock_secs * 1000.0) as u64, Ordering::Relaxed);
                while v_queue.front().map(|p| p.pts_secs <= clock_secs).unwrap_or(false) { v_queue.pop_front(); }
                while a_queue.front().map(|p| p.pts_secs <= clock_secs).unwrap_or(false) { a_queue.pop_front(); }
                if v_eof && a_eof && v_queue.is_empty() && a_queue.is_empty() { shared.set_state(PlaybackState::Ended); break; }
            }
        }
        std::thread::sleep(Duration::from_millis(if paused { 25 } else { 8 }));
    }

    // Signal prefetch workers to stop and drop receivers first so any blocked sync_channel::send unblocks immediately.
    shared.stop_flag.store(true, Ordering::Relaxed);
    v_seek_cancel.cancel_all();
    a_seek_cancel.cancel_all();
    drop(v_rx);
    drop(a_rx);
    if let Some(h) = v_thread.take() {
        let _ = h.join();
    }
    if let Some(h) = a_thread.take() {
        let _ = h.join();
    }
}

fn is_fmp4_segment(body: &[u8]) -> bool {
    if body.len() < 8 || body[0] == 0x47 {
        return false;
    }
    matches!(&body[4..8], b"styp" | b"moof" | b"ftyp" | b"sidx" | b"emsg")
}

fn mark_seen_bounded(
    seen: &mut std::collections::HashSet<String>,
    seen_order: &mut VecDeque<String>,
    url: String,
    cap: usize,
) -> bool {
    if seen.insert(url.clone()) {
        seen_order.push_back(url);
        while seen_order.len() > cap {
            if let Some(old) = seen_order.pop_front() {
                seen.remove(&old);
            }
        }
        true
    } else {
        false
    }
}

fn demux_hls_fmp4_segment(
    body: &[u8],
    init: &Mp4Init,
    include_video: bool,
    include_audio: bool,
) -> Vec<TsPacketOut> {
    let mut out = Vec::new();
    if include_video {
        if let Some(ref v_track) = init.video {
            let samples = parse_fragment(body, v_track);
            let mut v_pkts = VecDeque::with_capacity(samples.len());
            build_video_packets(&samples, body, 0, v_track.avc.as_ref(), &mut v_pkts);
            for p in v_pkts {
                out.push(TsPacketOut {
                    is_video: true,
                    pts_secs: p.pts_secs,
                    data: p.data,
                });
            }
        }
    }
    if include_audio {
        if let Some(ref a_track) = init.audio {
            let aac = a_track.aac.clone().unwrap_or(AacConfig {
                object_type: 2,
                sample_rate_index: 3,
                sample_rate: 48000,
                channels: 2,
            });
            let samples = parse_fragment(body, a_track);
            let mut a_pkts = VecDeque::with_capacity(samples.len());
            build_audio_packets(&samples, body, 0, &aac, &mut a_pkts);
            for p in a_pkts {
                out.push(TsPacketOut {
                    is_video: false,
                    pts_secs: p.pts_secs,
                    data: p.data,
                });
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn feed_hls_packet_retry(
    s: &mut StarfishSession,
    data: &[u8],
    pts: f64,
    is_video: bool,
    shared: &Arc<SharedState>,
    was_paused: &mut bool,
    last_play_try: &mut Instant,
    is_vod_endlist: bool,
) -> std::result::Result<bool, String> {
    loop {
        if shared.stop_flag.load(Ordering::Relaxed) {
            return Ok(false);
        }
        if is_vod_endlist && shared.seek_target_ms.load(Ordering::Relaxed) >= 0 {
            return Ok(false);
        }
        s.poll_display();
        if s.status.error.load(Ordering::Acquire) != 0 {
            return Err("Ошибка аппаратного декодера Starfish".into());
        }
        let paused = shared.paused.load(Ordering::Relaxed);
        if paused != *was_paused {
            if paused {
                let _ = s.pause();
            } else {
                let _ = s.play();
                *last_play_try = Instant::now();
            }
            *was_paused = paused;
        }
        if paused {
            shared.set_state(PlaybackState::Paused);
            sleep_interruptible(&shared.stop_flag, 25);
            continue;
        }
        if s.status.playing.load(Ordering::Acquire) == 0
            && last_play_try.elapsed() >= Duration::from_millis(250)
        {
            let _ = s.play();
            *last_play_try = Instant::now();
        }
        match s.feed_packet(data, pts, is_video) {
            Ok(true) => {
                let frame_ns = s.status.frame_ns.load(Ordering::Acquire);
                if frame_ns >= 0 {
                    shared.position_ms.store((frame_ns as f64 / 1e6) as u64, Ordering::Relaxed);
                }
                return Ok(true);
            }
            Ok(false) => {
                sleep_interruptible(&shared.stop_flag, 10);
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_hls_loop(
    http: &Arc<dyn HttpClient>,
    sf: Option<Arc<StarfishFfi>>,
    acb: Option<Arc<AcbFfi>>,
    app_id: &str,
    hls_url: &str,
    max_height: u32,
    shared: &Arc<SharedState>,
    ua: &str,
) {
    let master_resp = match http.execute(
        &apply_stream_headers(HttpRequest::get(hls_url), ua)
            .with_timeout_ms(10000)
            .with_cancel_flag(Arc::clone(&shared.stop_flag)),
    ) {
        Ok(r) => r,
        Err(e) => {
            shared.set_error(format!("HLS manifest error: {}", e));
            return;
        }
    };
    if master_resp.status == 403 || master_resp.status == 410 {
        http.reset_connections();
        shared.set_error(format!("HTTP {}: срок действия HLS потока истёк", master_resp.status));
        return;
    }
    let master_txt = match master_resp.text() {
        Ok(t) => t,
        Err(e) => {
            shared.set_error(format!("HLS manifest decode error: {}", e));
            return;
        }
    };
    let variants = parse_master_playlist(hls_url, &master_txt);
    let audio_renditions = parse_audio_renditions(hls_url, &master_txt);
    let best_variant = select_best_variant(&variants, max_height).cloned();
    let media_url = best_variant
        .as_ref()
        .map(|v| v.url.clone())
        .unwrap_or_else(|| hls_url.to_string());
    let audio_media_url = best_variant
        .as_ref()
        .and_then(|v| select_audio_rendition(&audio_renditions, v.audio_group.as_deref()))
        .map(|r| r.url.clone());

    let v_width = best_variant
        .as_ref()
        .map(|v| v.width)
        .filter(|&w| w > 0)
        .unwrap_or(1280);
    let v_height = best_variant
        .as_ref()
        .map(|v| v.height)
        .filter(|&h| h > 0)
        .unwrap_or(720);
    let v_fps = best_variant
        .as_ref()
        .map(|v| v.frame_rate.round() as u32)
        .filter(|&f| f > 0)
        .unwrap_or(30)
        .clamp(24, 60);

    rusttube_core::rt_info!(
        "starfish",
        "HLS master selected: {}x{}@{}fps variants={} audio_rendition={}",
        v_width,
        v_height,
        v_fps,
        variants.len(),
        audio_media_url.is_some()
    );
    let audio_only = shared.audio_only.load(Ordering::Relaxed);
    let mut session = if let Some(sf_ffi) = sf {
        match StarfishSession::open(
            sf_ffi,
            acb,
            app_id,
            "H264",
            v_width,
            v_height,
            v_fps,
            0.0,
            48000,
            2,
            shared.get_area(),
            audio_only,
        ) {
            Ok(s) => Some(s),
            Err(e) => {
                shared.set_error(format!("Starfish HW (HLS): {}", e));
                return;
            }
        }
    } else {
        None
    };

    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut seen_order: VecDeque<String> = VecDeque::new();
    let mut seen_audio: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut seen_audio_order: VecDeque<String> = VecDeque::new();
    let mut cached_v_map_url: Option<String> = None;
    let mut cached_v_init: Option<Mp4Init> = None;
    let mut cached_a_map_url: Option<String> = None;
    let mut cached_a_init: Option<Mp4Init> = None;
    let mut rebaser = PtsRebaser::new();
    let mut first_live_playlist = true;
    let mut logged_first_hls_pkt = false;
    let mut clock_secs = 0.0f64;
    let mut consecutive_errs: u32 = 0;
    let mut was_paused = false;
    let mut last_play_try = Instant::now() - Duration::from_secs(1);
    let mut applied_speed_x100: u32 = 100;
    shared.set_state(PlaybackState::Buffering);

    while !shared.stop_flag.load(Ordering::Relaxed) {
        if shared.area_dirty.swap(false, Ordering::Relaxed) {
            if let Some(ref mut s) = session {
                s.set_window(shared.get_area());
            }
        }
        if let Some(ref mut s) = session {
            s.poll_display();
            if s.status.error.load(Ordering::Acquire) != 0 {
                shared.set_error(s.status.format_error());
                return;
            }
        }
        let paused = shared.paused.load(Ordering::Relaxed);
        if paused != was_paused {
            if let Some(ref mut s) = session {
                if paused {
                    let _ = s.pause();
                } else {
                    let _ = s.play();
                    last_play_try = Instant::now();
                }
            }
            was_paused = paused;
        }
        if paused {
            shared.set_state(PlaybackState::Paused);
            sleep_interruptible(&shared.stop_flag, 100);
            continue;
        }
        if let Some(ref mut s) = session {
            if s.status.playing.load(Ordering::Acquire) == 0
                && last_play_try.elapsed() >= Duration::from_millis(250)
            {
                let _ = s.play();
                last_play_try = Instant::now();
            }
        }
        let speed_x100 = shared.speed_x100.load(Ordering::Relaxed);
        if speed_x100 != applied_speed_x100 {
            if let Some(ref mut s) = session {
                if s.display_bound {
                    let _ = s.set_play_rate(speed_x100 as f32 / 100.0);
                    applied_speed_x100 = speed_x100;
                }
            }
        }
        match http.execute(
            &apply_stream_headers(HttpRequest::get(&media_url), ua)
                .with_timeout_ms(8000)
                .with_cancel_flag(Arc::clone(&shared.stop_flag)),
        ) {
            Ok(resp) if resp.status == 403 || resp.status == 410 => {
                http.reset_connections();
                shared.set_error(format!("HTTP {}: срок действия HLS плейлиста истёк", resp.status));
                return;
            }
            Ok(resp) if resp.status >= 200 && resp.status < 300 => {
                consecutive_errs = 0;
                if let Ok(txt) = resp.text() {
                    let pl = parse_media_playlist_full(&media_url, &txt);
                    if let Some(ref murl) = pl.map_url {
                        if cached_v_map_url.as_deref() != Some(murl.as_str()) {
                            if let Ok(mresp) = http.execute(
                                &apply_stream_headers(HttpRequest::get(murl), ua)
                                    .with_timeout_ms(8000)
                                    .with_cancel_flag(Arc::clone(&shared.stop_flag)),
                            ) {
                                if mresp.status >= 200 && mresp.status < 300 && !mresp.body.is_empty() {
                                    cached_v_init = Some(parse_init(&mresp.body));
                                    cached_v_map_url = Some(murl.clone());
                                }
                            }
                        }
                    }

                    let audio_pl = if let Some(ref a_url) = audio_media_url {
                        match http.execute(
                            &apply_stream_headers(HttpRequest::get(a_url), ua)
                                .with_timeout_ms(8000)
                                .with_cancel_flag(Arc::clone(&shared.stop_flag)),
                        ) {
                            Ok(aresp) if aresp.status >= 200 && aresp.status < 300 => {
                                aresp.text().ok().map(|atxt| {
                                    let apl = parse_media_playlist_full(a_url, &atxt);
                                    if let Some(ref amurl) = apl.map_url {
                                        if cached_a_map_url.as_deref() != Some(amurl.as_str()) {
                                            if let Ok(imresp) = http.execute(
                                                &apply_stream_headers(HttpRequest::get(amurl), ua)
                                                    .with_timeout_ms(8000)
                                                    .with_cancel_flag(Arc::clone(&shared.stop_flag)),
                                            ) {
                                                if imresp.status >= 200
                                                    && imresp.status < 300
                                                    && !imresp.body.is_empty()
                                                {
                                                    cached_a_init = Some(parse_init(&imresp.body));
                                                    cached_a_map_url = Some(amurl.clone());
                                                }
                                            }
                                        }
                                    }
                                    apl
                                })
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };

                    let segs = pl.segments;
                    let is_vod_endlist = pl.is_endlist;
                    let mut seg_idx: usize = 0;
                    if !is_vod_endlist && first_live_playlist {
                        first_live_playlist = false;
                        let skip_n = segs.len().saturating_sub(3);
                        for sg in segs.iter().take(skip_n) {
                            mark_seen_bounded(&mut seen, &mut seen_order, sg.url.clone(), 256);
                        }
                        if let Some(ref apl) = audio_pl {
                            let a_skip = apl.segments.len().saturating_sub(3);
                            for asg in apl.segments.iter().take(a_skip) {
                                mark_seen_bounded(&mut seen_audio, &mut seen_audio_order, asg.url.clone(), 256);
                            }
                        }
                        seg_idx = skip_n;
                    }
                    let mut restarted_for_seek = false;

                    while seg_idx < segs.len() {
                        if shared.stop_flag.load(Ordering::Relaxed) {
                            return;
                        }
                        let seek_ms = shared.seek_target_ms.swap(-1, Ordering::Relaxed);
                        if seek_ms >= 0 && is_vod_endlist {
                            let target_s = seek_ms as f64 / 1000.0;
                            let mut acc = 0.0f64;
                            let mut target_idx = 0usize;
                            for (i, sg) in segs.iter().enumerate() {
                                if acc + sg.duration_secs.max(1.0) > target_s {
                                    target_idx = i;
                                    break;
                                }
                                acc += sg.duration_secs.max(1.0);
                                target_idx = i;
                            }
                            seen.clear();
                            seen_order.clear();
                            seen_audio.clear();
                            seen_audio_order.clear();
                            rebaser = PtsRebaser::new();
                            if let Some(ref mut s) = session {
                                let _ = s.seek_ms(seek_ms);
                            }
                            clock_secs = acc;
                            shared.position_ms.store(seek_ms as u64, Ordering::Relaxed);
                            seg_idx = target_idx;
                            restarted_for_seek = true;
                            continue;
                        }
                        let cur_idx = seg_idx;
                        let seg = &segs[cur_idx];
                        seg_idx += 1;
                        if !restarted_for_seek
                            && !mark_seen_bounded(&mut seen, &mut seen_order, seg.url.clone(), 256)
                        {
                            continue;
                        }
                        if restarted_for_seek {
                            mark_seen_bounded(&mut seen, &mut seen_order, seg.url.clone(), 256);
                            restarted_for_seek = false;
                        }
                        while shared.paused.load(Ordering::Relaxed)
                            && !shared.stop_flag.load(Ordering::Relaxed)
                        {
                            if !was_paused {
                                if let Some(ref mut s) = session {
                                    let _ = s.pause();
                                }
                                was_paused = true;
                            }
                            shared.set_state(PlaybackState::Paused);
                            sleep_interruptible(&shared.stop_flag, 100);
                        }
                        if shared.stop_flag.load(Ordering::Relaxed) {
                            return;
                        }
                        if was_paused {
                            if let Some(ref mut s) = session {
                                let _ = s.play();
                                last_play_try = Instant::now();
                            }
                            was_paused = false;
                            shared.set_state(PlaybackState::Playing);
                        }
                        if seg.discontinuity {
                            rebaser.on_discontinuity();
                        }

                        match http.execute(
                            &apply_stream_headers(HttpRequest::get(&seg.url), ua)
                                .with_timeout_ms(8000)
                                .with_cancel_flag(Arc::clone(&shared.stop_flag)),
                        ) {
                            Ok(ts) if ts.status == 403 || ts.status == 410 => {
                                http.reset_connections();
                                shared.set_error(format!(
                                    "HTTP {}: срок действия HLS сегмента истёк",
                                    ts.status
                                ));
                                return;
                            }
                            Ok(ts) if ts.status >= 200 && ts.status < 300 => {
                                let mut pkts = if pl.map_url.is_some() || is_fmp4_segment(&ts.body) {
                                    if let Some(ref v_init) = cached_v_init {
                                        demux_hls_fmp4_segment(
                                            &ts.body,
                                            v_init,
                                            !audio_only,
                                            audio_pl.is_none(),
                                        )
                                    } else {
                                        Vec::new()
                                    }
                                } else {
                                    demux_mpegts(&ts.body)
                                };

                                if let Some(ref apl) = audio_pl {
                                    let rel_from_end =
                                        segs.len().saturating_sub(1).saturating_sub(cur_idx);
                                    let fallback_a_idx = apl
                                        .segments
                                        .len()
                                        .saturating_sub(1)
                                        .saturating_sub(rel_from_end);
                                    let matched_a = apl
                                        .segments
                                        .iter()
                                        .find(|a| a.sequence == seg.sequence)
                                        .or_else(|| apl.segments.get(fallback_a_idx));
                                    if let Some(aseg) = matched_a {
                                        if mark_seen_bounded(
                                            &mut seen_audio,
                                            &mut seen_audio_order,
                                            aseg.url.clone(),
                                            256,
                                        ) {
                                            if let Ok(aresp) = http.execute(
                                                &apply_stream_headers(
                                                    HttpRequest::get(&aseg.url),
                                                    ua,
                                                )
                                                .with_timeout_ms(8000)
                                                .with_cancel_flag(Arc::clone(&shared.stop_flag)),
                                            ) {
                                                if aresp.status >= 200 && aresp.status < 300 {
                                                    let a_pkts = if apl.map_url.is_some()
                                                        || is_fmp4_segment(&aresp.body)
                                                    {
                                                        if let Some(ref a_init) = cached_a_init {
                                                            demux_hls_fmp4_segment(
                                                                &aresp.body,
                                                                a_init,
                                                                false,
                                                                true,
                                                            )
                                                        } else {
                                                            Vec::new()
                                                        }
                                                    } else {
                                                        demux_mpegts(&aresp.body)
                                                            .into_iter()
                                                            .filter(|p| !p.is_video)
                                                            .collect()
                                                    };
                                                    pkts.extend(a_pkts);
                                                }
                                            }
                                        }
                                    }
                                }

                                if pl.map_url.is_some()
                                    || is_fmp4_segment(&ts.body)
                                    || audio_pl.is_some()
                                {
                                    pkts.sort_by(|a, b| {
                                        a.pts_secs
                                            .partial_cmp(&b.pts_secs)
                                            .unwrap_or(std::cmp::Ordering::Equal)
                                    });
                                }

                                if !pkts.is_empty() {
                                    if !logged_first_hls_pkt {
                                        logged_first_hls_pkt = true;
                                        let fmt = if pl.map_url.is_some() || is_fmp4_segment(&ts.body) { "fMP4" } else { "MPEG-TS" };
                                        rusttube_core::rt_info!(
                                            "starfish",
                                            "HLS first segment demuxed: format={} pkts={} is_vod={}",
                                            fmt,
                                            pkts.len(),
                                            is_vod_endlist
                                        );
                                    }
                                    if !shared.paused.load(Ordering::Relaxed) {
                                        shared.set_state(PlaybackState::Playing);
                                    }
                                }

                                for p in pkts {
                                    if shared.stop_flag.load(Ordering::Relaxed) {
                                        return;
                                    }
                                    if shared.seek_target_ms.load(Ordering::Relaxed) >= 0
                                        && is_vod_endlist
                                    {
                                        break;
                                    }
                                    if !p.is_video && shared.muted.load(Ordering::Relaxed) {
                                        continue;
                                    }
                                    if p.is_video && audio_only {
                                        continue;
                                    }
                                    let raw_pts = if p.pts_secs.is_finite() && p.pts_secs >= 0.0 {
                                        p.pts_secs
                                    } else {
                                        clock_secs
                                    };
                                    let pts = rebaser.rebase(raw_pts);
                                    if let Some(ref mut s) = session {
                                        match feed_hls_packet_retry(
                                            s,
                                            &p.data,
                                            pts,
                                            p.is_video,
                                            shared,
                                            &mut was_paused,
                                            &mut last_play_try,
                                            is_vod_endlist,
                                        ) {
                                            Ok(true) => {}
                                            Ok(false) => break,
                                            Err(e) => {
                                                shared.set_error(e);
                                                return;
                                            }
                                        }
                                    }
                                }
                                clock_secs += seg.duration_secs.max(1.0);
                                shared.position_ms.store(
                                    (clock_secs * 1000.0) as u64,
                                    Ordering::Relaxed,
                                );
                                shared.buffered_ms.store(
                                    ((clock_secs + 4.0) * 1000.0) as u64,
                                    Ordering::Relaxed,
                                );
                            }
                            _ => {}
                        }
                    }
                    if is_vod_endlist {
                        if let Some(ref mut s) = session {
                            s.push_eos();
                            let eos_deadline = Instant::now() + Duration::from_secs(2);
                            while !shared.stop_flag.load(Ordering::Relaxed)
                                && s.status.ended.load(Ordering::Acquire) == 0
                                && Instant::now() < eos_deadline
                            {
                                sleep_interruptible(&shared.stop_flag, 25);
                            }
                        }
                        shared.set_state(PlaybackState::Ended);
                        return;
                    }
                }
            }
            _ => {
                consecutive_errs += 1;
                if consecutive_errs > 4 {
                    shared.set_error("HLS: потеряно соединение с эфиром".into());
                    return;
                }
            }
        }
        sleep_interruptible(&shared.stop_flag, 1500);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_starfish_load_json_matches_leantube() {
        let j = build_starfish_load_json("com.rusttube.app", "H264", 1920, 1080, 60, 12.5, 48000, 2, false);
        assert!(j.contains(r#""mediaTransportType":"BUFFERSTREAM""#));
        assert!(j.contains(r#""seperatedPTS":true"#));
        assert!(j.contains(r#""ptsToDecode":12500000000"#));
        assert!(j.contains(r#""format":"adts""#));
        assert!(j.contains(r#""frequency":48"#));
        assert!(j.contains(r#""seekMode":"keep-rate""#));
        assert!(j.contains(r#""trickType":"client-side""#));
    }

    #[test]
    fn test_fatal_403_error_classification() {
        assert_eq!(is_fatal_403_error(&Error::HttpStatus { status: 403, body: String::new() }), Some(403));
        assert_eq!(is_fatal_403_error(&Error::HttpStatus { status: 410, body: String::new() }), Some(410));
        assert_eq!(is_fatal_403_error(&Error::HttpStatus { status: 503, body: String::new() }), None);
        assert_eq!(is_fatal_403_error(&Error::Network("timeout".into())), None);
    }
}


#[cfg(test)]
mod p0_starfish_tests {
    use super::*;

    #[test]
    fn tz001_late_callback_after_unregister_is_safe() {
        for _ in 0..100 {
            let st = Arc::new(DecoderStatus::new());
            let tok = register_status_slot(&st);
            unsafe {
                starfish_cb_with_data(SF_EVENT_LOADED, 1, std::ptr::null(), tok as *mut c_void);
            }
            assert_eq!(st.loaded.load(Ordering::Acquire), 1);
            unregister_status_slot(tok, &st);
            // Simulate late native callback after Drop
            unsafe {
                starfish_cb_with_data(SF_EVENT_FRAME_READY, 12345, std::ptr::null(), tok as *mut c_void);
            }
            assert_eq!(st.frame_ns.load(Ordering::Acquire), -1);
        }
    }

    #[test]
    fn tz002_build_video_packets_vp9_raw_passthrough() {
        let raw_vp9 = vec![0x82, 0x49, 0x83, 0x42, 0x00, 0x11, 0x22];
        let samples = vec![Mp4Sample {
            offset: 0,
            size: raw_vp9.len() as u32,
            pts_secs: 1.5,
            dts_secs: 1.5,
            duration_secs: 0.033,
            is_keyframe: true,
            is_video: true,
        }];
        let mut out = VecDeque::new();
        build_video_packets(&samples, &raw_vp9, 0, None, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].data, raw_vp9);
    }

    #[test]
    fn tz032_starfish_load_json_escapes_special_chars() {
        let j = build_starfish_load_json("com.app\"evil", "VP9", 1920, 1080, 60, 0.0, 48000, 2, false);
        let parsed = JsonValue::parse(&j).expect("build_starfish_load_json must produce valid JSON");
        let app_id = parsed
            .get("args")
            .and_then(|a| a.as_array())
            .and_then(|a| a.first())
            .and_then(|o| o.get("option"))
            .and_then(|o| o.get("appId"))
            .and_then(JsonValue::as_str);
        assert_eq!(app_id, Some("com.app\"evil"));
    }

    #[test]
    fn test_acb_callback_slots_isolate_sessions_by_acb_id() {
        let st1 = Arc::new(DecoderStatus::new());
        let st2 = Arc::new(DecoderStatus::new());
        register_acb_slot(101, &st1);
        register_acb_slot(202, &st2);

        unsafe {
            acb_display_callback(202, 0, 1, ACB_APP_FOREGROUND, ACB_PLAY_LOADED, std::ptr::null());
        }
        assert_eq!(st1.acb_ready.load(Ordering::Acquire), 0);
        assert_eq!(st2.acb_ready.load(Ordering::Acquire), 1);

        unregister_acb_slot(101);
        unregister_acb_slot(202);
        unsafe {
            acb_display_callback(101, 0, 1, ACB_APP_FOREGROUND, ACB_PLAY_LOADED, std::ptr::null());
        }
        assert_eq!(st1.acb_ready.load(Ordering::Acquire), 0);
    }
}

#[cfg(test)]
mod p1b_starfish_tests {
    use super::*;

    #[test]
    fn test_starfish_load_json_audio_only_flag() {
        let j_on = build_starfish_load_json("com.rusttube.app", "H264", 1280, 720, 30, 0.0, 48000, 2, true);
        let j_off = build_starfish_load_json("com.rusttube.app", "H264", 1280, 720, 30, 0.0, 48000, 2, false);
        assert!(j_on.contains(r#""audioOnly":true"#), "expected audioOnly:true in {}", j_on);
        assert!(j_off.contains(r#""audioOnly":false"#), "expected audioOnly:false in {}", j_off);
    }

    #[test]
    fn test_starfish_open_playback_at_sets_initial_seek_before_spawn() {
        let shared = SharedState::new((0, 0, 1920, 1080));
        assert_eq!(shared.seek_target_ms.load(Ordering::Relaxed), -1);
        assert_eq!(shared.position_ms.load(Ordering::Relaxed), 0);

        shared.init_start_secs(42.5);
        assert_eq!(shared.seek_target_ms.load(Ordering::Relaxed), 42_500);
        assert_eq!(shared.position_ms.load(Ordering::Relaxed), 42_500);

        let shared_zero = SharedState::new((0, 0, 1920, 1080));
        shared_zero.init_start_secs(0.0);
        assert_eq!(shared_zero.seek_target_ms.load(Ordering::Relaxed), -1);
        assert_eq!(shared_zero.position_ms.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn test_run_mp4_loop_audio_only_dash_does_not_end_before_audio() {
        use rusttube_core::http::{HttpRequest, HttpResponse};
        use rusttube_core::models::{AudioStream, VideoStream};
        use std::sync::atomic::AtomicUsize;

        fn mp4_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let len = (8 + payload.len()) as u32;
            let mut out = Vec::with_capacity(len as usize);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(fourcc);
            out.extend_from_slice(payload);
            out
        }

        // Minimal fragmented MP4 init (moov/trak/mdia/(mdhd+hdlr)+sidx)
        fn make_frag_init(hdlr_type: &[u8; 4], seg_offset: u32, seg_size: u32, dur: u32) -> Vec<u8> {
            let mut mdhd = vec![0u8; 24];
            mdhd[12..16].copy_from_slice(&1000u32.to_be_bytes()); // timescale = 1000
            mdhd[16..20].copy_from_slice(&dur.to_be_bytes());
            let mut hdlr = vec![0u8; 24];
            hdlr[8..12].copy_from_slice(hdlr_type);
            let mut mdia_p = Vec::new();
            mdia_p.extend_from_slice(&mp4_box(b"mdhd", &mdhd));
            mdia_p.extend_from_slice(&mp4_box(b"hdlr", &hdlr));
            let trak = mp4_box(b"trak", &mp4_box(b"mdia", &mdia_p));
            let moov = mp4_box(b"moov", &trak);

            let mut sidx_p = Vec::new();
            sidx_p.extend_from_slice(&0u32.to_be_bytes()); // version=0, flags=0
            sidx_p.extend_from_slice(&1u32.to_be_bytes()); // ref_id
            sidx_p.extend_from_slice(&1000u32.to_be_bytes()); // timescale
            sidx_p.extend_from_slice(&0u32.to_be_bytes()); // earliest_pts
            let moov_len = moov.len() as u32;
            let sidx_total = 8 + 32u32;
            let first_offset = seg_offset.saturating_sub(moov_len + sidx_total);
            sidx_p.extend_from_slice(&first_offset.to_be_bytes());
            sidx_p.extend_from_slice(&0u16.to_be_bytes()); // reserved
            sidx_p.extend_from_slice(&1u16.to_be_bytes()); // ref_count = 1
            sidx_p.extend_from_slice(&(seg_size & 0x7FFF_FFFF).to_be_bytes());
            sidx_p.extend_from_slice(&dur.to_be_bytes());
            sidx_p.extend_from_slice(&0u32.to_be_bytes());
            let sidx = mp4_box(b"sidx", &sidx_p);

            let mut init = Vec::new();
            init.extend_from_slice(&moov);
            init.extend_from_slice(&sidx);
            init
        }

        // Minimal audio fragment (moof/(mfhd+traf/(tfhd+tfdt+trun)) + mdat)
        fn make_audio_frag(base_time: u32, sample_dur: u32, sample_data: &[u8]) -> Vec<u8> {
            let mfhd = mp4_box(b"mfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
            let tfhd = mp4_box(b"tfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
            let mut tfdt_p = vec![0u8; 8];
            tfdt_p[4..8].copy_from_slice(&base_time.to_be_bytes());
            let tfdt = mp4_box(b"tfdt", &tfdt_p);
            let mut trun_p = Vec::new();
            trun_p.extend_from_slice(&0x0000_0301u32.to_be_bytes());
            trun_p.extend_from_slice(&1u32.to_be_bytes());
            trun_p.extend_from_slice(&0i32.to_be_bytes());
            trun_p.extend_from_slice(&sample_dur.to_be_bytes());
            trun_p.extend_from_slice(&(sample_data.len() as u32).to_be_bytes());
            let trun_len = 8 + trun_p.len();
            let traf_len = 8 + tfhd.len() + tfdt.len() + trun_len;
            let moof_len = 8 + mfhd.len() + traf_len;
            let data_offset = (moof_len + 8) as i32;
            trun_p[8..12].copy_from_slice(&data_offset.to_be_bytes());
            let trun = mp4_box(b"trun", &trun_p);
            let mut traf_p = Vec::new();
            traf_p.extend_from_slice(&tfhd);
            traf_p.extend_from_slice(&tfdt);
            traf_p.extend_from_slice(&trun);
            let traf = mp4_box(b"traf", &traf_p);
            let mut moof_p = Vec::new();
            moof_p.extend_from_slice(&mfhd);
            moof_p.extend_from_slice(&traf);
            let moof = mp4_box(b"moof", &moof_p);
            let mdat = mp4_box(b"mdat", sample_data);
            let mut frag = Vec::new();
            frag.extend_from_slice(&moof);
            frag.extend_from_slice(&mdat);
            frag
        }

        struct AudioOnlyMockHttp {
            v_init: Vec<u8>,
            a_init: Vec<u8>,
            a_frag: Vec<u8>,
            a_frag_fetches: Arc<AtomicUsize>,
        }

        impl HttpClient for AudioOnlyMockHttp {
            fn execute(&self, req: &HttpRequest) -> rusttube_core::Result<HttpResponse> {
                if req.url.contains("video.mp4") {
                    return Ok(HttpResponse {
                        status: 206,
                        body: self.v_init.clone(),
                    });
                }
                let is_init_range = req
                    .headers
                    .iter()
                    .any(|(k, v)| k.eq_ignore_ascii_case("Range") && v.starts_with("bytes=0-"));
                if is_init_range {
                    return Ok(HttpResponse {
                        status: 206,
                        body: self.a_init.clone(),
                    });
                }
                // Delay audio fragment slightly so main loop runs before first audio arrives
                std::thread::sleep(Duration::from_millis(40));
                self.a_frag_fetches.fetch_add(1, Ordering::Relaxed);
                Ok(HttpResponse {
                    status: 206,
                    body: self.a_frag.clone(),
                })
            }
        }

        let a_frag = make_audio_frag(0, 120, &[0xDE, 0xAD, 0xBE, 0xEF]);
        let v_init = make_frag_init(b"vide", 1024, 512, 120);
        let a_init = make_frag_init(b"soun", 1024, a_frag.len() as u32, 120);
        let a_frag_fetches = Arc::new(AtomicUsize::new(0));
        let http: Arc<dyn HttpClient> = Arc::new(AudioOnlyMockHttp {
            v_init,
            a_init,
            a_frag,
            a_frag_fetches: Arc::clone(&a_frag_fetches),
        });

        let vstream = VideoStream {
            itag: 136,
            url: "https://example.test/video.mp4".to_string(),
            mime_type: "video/mp4; codecs=\"avc1.64001f\"".to_string(),
            quality_label: "720p".to_string(),
            width: 1280,
            height: 720,
            fps: 30,
            bitrate: 1_500_000,
            has_audio: false,
            codec: "vp09.00.31.08".to_string(),
            is_hdr: false,
        };
        let astream = AudioStream {
            itag: 140,
            url: "https://example.test/audio.mp4".to_string(),
            mime_type: "audio/mp4; codecs=\"mp4a.40.2\"".to_string(),
            bitrate: 128_000,
            codec: "mp4a.40.2".to_string(),
            language: Some("ru".to_string()),
            is_default: true,
        };

        let shared = Arc::new(SharedState::new((0, 0, 1920, 1080)));
        shared.audio_only.store(true, Ordering::Relaxed);
        run_mp4_loop(&http, None, None, "com.rusttube.app", &vstream, Some(&astream), &shared, "TestUA");

        assert!(
            a_frag_fetches.load(Ordering::Relaxed) >= 1,
            "audio_only DASH loop must fetch audio fragment instead of ending immediately at 00:00"
        );
        assert_eq!(shared.get_state(), PlaybackState::Ended);
        let err = shared.last_error.lock().unwrap().clone();
        assert!(err.is_none(), "unexpected error: {:?}", err);
    }

    #[test]
    fn test_starfish_error_text_callback_captured() {
        let st = DecoderStatus::new();
        let msg = std::ffi::CString::new("PIPELINE_ERROR_DECODE: unsupported codec").unwrap();
        handle_sf_event(&st, SF_EVENT_ERROR_TEXT, -42, msg.as_ptr());
        assert_eq!(st.error.load(Ordering::Acquire), -42);
        let formatted = st.format_error();
        assert!(formatted.contains("-42"), "formatted={}", formatted);
        assert!(
            formatted.contains("PIPELINE_ERROR_DECODE"),
            "formatted={}",
            formatted
        );
    }

    #[test]
    fn test_seek_cancel_token_aborts_previous_inflight_and_allows_next() {
        let tok = SeekCancelToken::new();
        let first = tok.current();
        assert!(!first.load(Ordering::Acquire));

        let second = tok.cancel_and_rotate();
        assert!(first.load(Ordering::Acquire), "previous in-flight request must be cancelled");
        assert!(!second.load(Ordering::Acquire), "new request token must start uncancelled");
        assert!(Arc::ptr_eq(&tok.current(), &second));

        tok.cancel_all();
        assert!(second.load(Ordering::Acquire), "cancel_all must abort current token");
    }

    #[test]
    fn test_schedule_segment_seek_rotates_before_store_without_skipping_target() {
        let cancel = SeekCancelToken::new();
        let seek_gen = AtomicU64::new(0);
        let seek_idx = AtomicI64::new(-1);

        let inflight_token = cancel.current();
        assert!(!inflight_token.load(Ordering::Acquire));

        schedule_segment_seek(&cancel, &seek_gen, &seek_idx, 1, 7);

        // Previous in-flight request is cancelled, while the worker picking up
        // the newly published seek_idx immediately observes a fresh uncancelled token.
        assert!(inflight_token.load(Ordering::Acquire));
        let req_idx = seek_idx.swap(-1, Ordering::AcqRel);
        assert_eq!(req_idx, 7);
        let cur_gen = seek_gen.load(Ordering::Acquire);
        assert_eq!(cur_gen, 1);
        let new_req_cancel = cancel.current();
        assert!(
            !new_req_cancel.load(Ordering::Acquire),
            "target segment 7 must receive an uncancelled token"
        );
    }

    #[test]
    fn test_mp4_pipeline_fetches_segments_0_1_2_3_sequentially_without_skips_or_aborts() {
        use rusttube_core::http::{HttpClient, HttpRequest, HttpResponse};
        use rusttube_core::models::{AudioStream, VideoStream};
        use std::sync::atomic::AtomicUsize;

        fn mp4_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let len = (8 + payload.len()) as u32;
            let mut out = Vec::with_capacity(len as usize);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(fourcc);
            out.extend_from_slice(payload);
            out
        }

        fn make_multi_seg_frag(base_time: u32, sample_dur: u32, sample_data: &[u8]) -> Vec<u8> {
            let mfhd = mp4_box(b"mfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
            let tfhd = mp4_box(b"tfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
            let mut tfdt_p = vec![0u8; 8];
            tfdt_p[4..8].copy_from_slice(&base_time.to_be_bytes());
            let tfdt = mp4_box(b"tfdt", &tfdt_p);
            let mut trun_p = Vec::new();
            trun_p.extend_from_slice(&0x0000_0301u32.to_be_bytes());
            trun_p.extend_from_slice(&1u32.to_be_bytes());
            trun_p.extend_from_slice(&0i32.to_be_bytes());
            trun_p.extend_from_slice(&sample_dur.to_be_bytes());
            trun_p.extend_from_slice(&(sample_data.len() as u32).to_be_bytes());
            let trun_len = 8 + trun_p.len();
            let traf_len = 8 + tfhd.len() + tfdt.len() + trun_len;
            let moof_len = 8 + mfhd.len() + traf_len;
            let data_offset = (moof_len + 8) as i32;
            trun_p[8..12].copy_from_slice(&data_offset.to_be_bytes());
            let trun = mp4_box(b"trun", &trun_p);
            let mut traf_p = Vec::new();
            traf_p.extend_from_slice(&tfhd);
            traf_p.extend_from_slice(&tfdt);
            traf_p.extend_from_slice(&trun);
            let traf = mp4_box(b"traf", &traf_p);
            let mut moof_p = Vec::new();
            moof_p.extend_from_slice(&mfhd);
            moof_p.extend_from_slice(&traf);
            let moof = mp4_box(b"moof", &moof_p);
            let mdat = mp4_box(b"mdat", sample_data);
            let mut frag = Vec::new();
            frag.extend_from_slice(&moof);
            frag.extend_from_slice(&mdat);
            frag
        }

        fn make_multi_seg_init(hdlr_type: &[u8; 4], first_seg_offset: u32, seg_sizes: &[u32], seg_dur: u32) -> Vec<u8> {
            let total_dur = seg_dur * (seg_sizes.len() as u32);
            let mut mdhd = vec![0u8; 24];
            mdhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
            mdhd[16..20].copy_from_slice(&total_dur.to_be_bytes());
            let mut hdlr = vec![0u8; 24];
            hdlr[8..12].copy_from_slice(hdlr_type);
            let mut mdia_p = Vec::new();
            mdia_p.extend_from_slice(&mp4_box(b"mdhd", &mdhd));
            mdia_p.extend_from_slice(&mp4_box(b"hdlr", &hdlr));
            let trak = mp4_box(b"trak", &mp4_box(b"mdia", &mdia_p));
            let moov = mp4_box(b"moov", &trak);

            let mut sidx_p = Vec::new();
            sidx_p.extend_from_slice(&0u32.to_be_bytes());
            sidx_p.extend_from_slice(&1u32.to_be_bytes());
            sidx_p.extend_from_slice(&1000u32.to_be_bytes());
            sidx_p.extend_from_slice(&0u32.to_be_bytes());
            let moov_len = moov.len() as u32;
            let sidx_total = 8 + 24 + (seg_sizes.len() as u32) * 12;
            let first_offset = first_seg_offset.saturating_sub(moov_len + sidx_total);
            sidx_p.extend_from_slice(&first_offset.to_be_bytes());
            sidx_p.extend_from_slice(&0u16.to_be_bytes());
            sidx_p.extend_from_slice(&(seg_sizes.len() as u16).to_be_bytes());
            for &sz in seg_sizes {
                sidx_p.extend_from_slice(&(sz & 0x7FFF_FFFF).to_be_bytes());
                sidx_p.extend_from_slice(&seg_dur.to_be_bytes());
                sidx_p.extend_from_slice(&0u32.to_be_bytes());
            }
            let sidx = mp4_box(b"sidx", &sidx_p);

            let mut init = Vec::new();
            init.extend_from_slice(&moov);
            init.extend_from_slice(&sidx);
            init
        }

        // Build 4 short 40ms segments for both video and audio so the full 0..3 pipeline runs in < 300ms.
        let seg_dur = 40u32;
        let v_frags: Vec<Vec<u8>> = (0..4u32)
            .map(|i| make_multi_seg_frag(i * seg_dur, seg_dur, &[0x00, 0x00, 0x00, 0x02, 0x65, i as u8]))
            .collect();
        let a_frags: Vec<Vec<u8>> = (0..4u32)
            .map(|i| make_multi_seg_frag(i * seg_dur, seg_dur, &[0x21, 0x10, i as u8, 0x55]))
            .collect();
        let v_sizes: Vec<u32> = v_frags.iter().map(|f| f.len() as u32).collect();
        let a_sizes: Vec<u32> = a_frags.iter().map(|f| f.len() as u32).collect();
        let base_off = 2048u32;
        let v_init = make_multi_seg_init(b"vide", base_off, &v_sizes, seg_dur);
        let a_init = make_multi_seg_init(b"soun", base_off, &a_sizes, seg_dur);

        let mut v_offsets = Vec::new();
        let mut cur = base_off as u64;
        for &sz in &v_sizes {
            v_offsets.push((cur, cur + (sz as u64) - 1));
            cur += sz as u64;
        }
        let mut a_offsets = Vec::new();
        let mut cur = base_off as u64;
        for &sz in &a_sizes {
            a_offsets.push((cur, cur + (sz as u64) - 1));
            cur += sz as u64;
        }

        struct SeqDashMockHttp {
            v_init: Vec<u8>,
            a_init: Vec<u8>,
            v_frags: Vec<Vec<u8>>,
            a_frags: Vec<Vec<u8>>,
            v_offsets: Vec<(u64, u64)>,
            a_offsets: Vec<(u64, u64)>,
            v_log: Arc<Mutex<Vec<usize>>>,
            a_log: Arc<Mutex<Vec<usize>>>,
            spurious_cancels: Arc<AtomicUsize>,
        }

        impl HttpClient for SeqDashMockHttp {
            fn execute(&self, req: &HttpRequest) -> rusttube_core::Result<HttpResponse> {
                if let Some(ref c) = req.cancel {
                    if c.load(Ordering::Acquire) {
                        self.spurious_cancels.fetch_add(1, Ordering::Relaxed);
                    }
                }
                let range_val = req
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("Range"))
                    .map(|(_, v)| v.as_str())
                    .unwrap_or("");
                let is_video = req.url.contains("video.mp4");
                if range_val.starts_with("bytes=0-") {
                    return Ok(HttpResponse {
                        status: 206,
                        body: if is_video { self.v_init.clone() } else { self.a_init.clone() },
                    });
                }
                let bounds: Option<(u64, u64)> = range_val
                    .strip_prefix("bytes=")
                    .and_then(|s| s.split_once('-'))
                    .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?)));
                let (s, e) = bounds.expect("valid byte range");
                if is_video {
                    let idx = self.v_offsets.iter().position(|&r| r == (s, e)).expect("matching video segment");
                    self.v_log.lock().unwrap().push(idx);
                    Ok(HttpResponse { status: 206, body: self.v_frags[idx].clone() })
                } else {
                    let idx = self.a_offsets.iter().position(|&r| r == (s, e)).expect("matching audio segment");
                    self.a_log.lock().unwrap().push(idx);
                    Ok(HttpResponse { status: 206, body: self.a_frags[idx].clone() })
                }
            }
        }

        let v_log = Arc::new(Mutex::new(Vec::new()));
        let a_log = Arc::new(Mutex::new(Vec::new()));
        let spurious_cancels = Arc::new(AtomicUsize::new(0));
        let http: Arc<dyn HttpClient> = Arc::new(SeqDashMockHttp {
            v_init,
            a_init,
            v_frags,
            a_frags,
            v_offsets,
            a_offsets,
            v_log: Arc::clone(&v_log),
            a_log: Arc::clone(&a_log),
            spurious_cancels: Arc::clone(&spurious_cancels),
        });

        let vstream = VideoStream {
            itag: 136,
            url: "https://example.test/video.mp4".to_string(),
            mime_type: "video/mp4; codecs=\"avc1.64001f\"".to_string(),
            quality_label: "720p".to_string(),
            width: 1280,
            height: 720,
            fps: 30,
            bitrate: 1_500_000,
            has_audio: false,
            codec: "vp09.00.31.08".to_string(),
            is_hdr: false,
        };
        let astream = AudioStream {
            itag: 140,
            url: "https://example.test/audio.mp4".to_string(),
            mime_type: "audio/mp4; codecs=\"mp4a.40.2\"".to_string(),
            bitrate: 128_000,
            codec: "mp4a.40.2".to_string(),
            language: Some("ru".to_string()),
            is_default: true,
        };

        let shared = Arc::new(SharedState::new((0, 0, 1920, 1080)));
        run_mp4_loop(&http, None, None, "com.rusttube.app", &vstream, Some(&astream), &shared, "TestUA");

        assert_eq!(*v_log.lock().unwrap(), vec![0, 1, 2, 3], "video segments must be fetched strictly once in order 0,1,2,3");
        assert_eq!(*a_log.lock().unwrap(), vec![0, 1, 2, 3], "audio segments must be fetched strictly once in order 0,1,2,3");
        assert_eq!(spurious_cancels.load(Ordering::Relaxed), 0, "no spurious SeekCancelToken aborts allowed during sequential playback");
        assert_eq!(shared.get_state(), PlaybackState::Ended);
        assert!(shared.last_error.lock().unwrap().is_none());
    }
}
