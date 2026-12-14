//! LG webOS 3.5+ Pure Hardware Video Playback Backend via `StarfishMediaAPIs` (`libplayerAPIs.so.1`)
//! and `libAcbAPI.so.1`, ported directly from `Dizhuen/leantube`.
//! Hardware decoding and playback ONLY — zero software video decoding.

use rusttube_core::error::{Error, Result};
use rusttube_core::http::{HttpClient, HttpRequest};
use rusttube_core::models::{AudioStream, PlaybackInfo, VideoStream};
use rusttube_player::hls::{
    demux_mpegts, parse_audio_renditions, parse_master_playlist, parse_media_playlist_full,
    select_audio_rendition, select_best_variant,
};
use rusttube_player::mp4::{
    avcc_to_annexb, parse_fragment, parse_init, wrap_adts, AacConfig, AvcConfig, Mp4Init,
    Mp4Sample,
};
use rusttube_player::selector::select_streams_with_audio;
use rusttube_player::{MediaBackend, PlaybackState};
use std::collections::VecDeque;
use std::ffi::{c_void, CStr, CString};
use std::os::raw::{c_char, c_int, c_long};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32, AtomicU64, Ordering};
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

const MPEGTS_PTS_WRAP_SECS: f64 = 8_589_934_592.0 / 90_000.0;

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
            let feed_modern = opt_sym!(
                "_ZN17StarfishMediaAPIs4FeedB5cxx11EPKc",
                unsafe extern "C" fn(*mut ModernStdString, *mut c_void, *const c_char)
            );
            let feed_legacy = opt_sym!(
                "_ZN17StarfishMediaAPIs4FeedEPKc",
                unsafe extern "C" fn(*mut LegacyStdString, *mut c_void, *const c_char)
            );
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
                dtor_str_modern: opt_sym!(
                    "_ZNSt7__cxx1112basic_stringIcSt11char_traitsIcESaIcEED1Ev",
                    unsafe extern "C" fn(*mut ModernStdString)
                ),
                dtor_str_legacy: opt_sym!("_ZNSsD1Ev", unsafe extern "C" fn(*mut LegacyStdString)),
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

    fn feed_json(&self, obj: *mut c_void, payload: &str) -> Result<String> {
        let c_payload = CString::new(payload).map_err(|_| Error::Media("Invalid feed JSON".into()))?;
        unsafe {
            if let Some(f) = self.feed_modern {
                let mut out = ModernStdString { ptr: std::ptr::null(), len: 0, inline_or_cap: [0; 4] };
                f(&mut out, obj, c_payload.as_ptr());
                let text = if !out.ptr.is_null() {
                    CStr::from_ptr(out.ptr).to_string_lossy().into_owned()
                } else {
                    String::new()
                };
                if let Some(d) = self.dtor_str_modern {
                    d(&mut out);
                }
                return Ok(text);
            }
            if let Some(f) = self.feed_legacy {
                let mut out = LegacyStdString { ptr: std::ptr::null() };
                f(&mut out, obj, c_payload.as_ptr());
                let text = if !out.ptr.is_null() {
                    CStr::from_ptr(out.ptr).to_string_lossy().into_owned()
                } else {
                    String::new()
                };
                if let Some(d) = self.dtor_str_legacy {
                    d(&mut out);
                }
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
    playing: AtomicI32,
    ended: AtomicI32,
    resetting: AtomicI32,
    frame_ns: AtomicI64,
    dropped: AtomicU64,
}

impl DecoderStatus {
    fn new() -> Self {
        Self {
            loaded: AtomicI32::new(0),
            unloaded: AtomicI32::new(0),
            error: AtomicI32::new(0),
            playing: AtomicI32::new(0),
            ended: AtomicI32::new(0),
            resetting: AtomicI32::new(0),
            frame_ns: AtomicI64::new(-1),
            dropped: AtomicU64::new(0),
        }
    }
}

static ACB_DISPLAY_READY: AtomicI32 = AtomicI32::new(0);
static LEGACY_STATUS_PTR: AtomicU64 = AtomicU64::new(0);

unsafe extern "C" fn acb_display_callback(
    _id: c_long,
    _task: c_long,
    event: c_long,
    app_state: c_long,
    play_state: c_long,
    _reply: *const c_char,
) {
    if event == 1 && app_state == ACB_APP_FOREGROUND && play_state == ACB_PLAY_LOADED {
        ACB_DISPLAY_READY.store(1, Ordering::Release);
    }
}

fn handle_sf_event(status: &DecoderStatus, kind: c_int, value: i64) {
    if (kind == SF_EVENT_FRAME_READY || kind == SF_EVENT_END_OF_STREAM)
        && status.resetting.load(Ordering::Acquire) != 0
    {
        return;
    }
    match kind {
        SF_EVENT_FRAME_READY => { status.frame_ns.store(value, Ordering::Release); }
        SF_EVENT_ERROR | SF_EVENT_ERROR_TEXT => {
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
    _text: *const c_char,
    user: *mut c_void,
) {
    if !user.is_null() {
        let status = &*(user as *const DecoderStatus);
        handle_sf_event(status, kind, value);
    }
}

unsafe extern "C" fn starfish_cb_legacy(kind: c_int, value: i64, _text: *const c_char) {
    let ptr = LEGACY_STATUS_PTR.load(Ordering::Acquire) as *const DecoderStatus;
    if !ptr.is_null() {
        handle_sf_event(&*ptr, kind, value);
    }
}

pub fn build_starfish_load_json(
    app_id: &str,
    video_codec: &str,
    width: u32,
    height: u32,
    fps: u32,
    target_secs: f64,
    audio_rate_hz: u32,
    audio_channels: u8,
) -> String {
    let w = width.max(640);
    let h = height.max(360);
    let fps_val = fps.clamp(24, 60);
    let pts_ns = (target_secs.max(0.0) * 1e9) as i64;
    let freq_khz = (audio_rate_hz.max(8000) as f64) / 1000.0;
    let ch = audio_channels.clamp(1, 6);
    format!(
        r#"{{"args":[{{"mediaTransportType":"BUFFERSTREAM","option":{{"appId":"{}","queryPosition":false,"seekMode":"keep-rate","transmission":{{"trickType":"client-side"}},"externalStreamingInfo":{{"contents":{{"format":"RAW","provider":"Chrome","codec":{{"video":"{}","audio":"AAC"}},"esInfo":{{"pauseAtDecodeTime":false,"seperatedPTS":true,"ptsToDecode":{},"videoWidth":{},"videoHeight":{},"videoFpsValue":{},"videoFpsScale":1}},"aacInfo":{{"channels":{},"format":"adts","frequency":{:.3},"profile":2}}}},"restartStreaming":false,"totalStreamSize":256,"bufferingCtrInfo":{{"preBufferByte":0,"bufferMinLevel":0,"bufferMaxLevel":0,"qBufferLevelAudio":0,"qBufferLevelVideo":0,"srcBufferLevelAudio":{{"minimum":1024,"maximum":1048576}},"srcBufferLevelVideo":{{"minimum":1024,"maximum":8388608}}}}}},"adaptiveStreaming":{{"audioOnly":false,"maxWidth":{},"maxHeight":{},"maxFrameRate":{:.6}}}}}}}]}}"#,
        app_id, video_codec, pts_ns, w, h, fps_val, ch, freq_khz, w, h, fps_val as f64
    )
}

struct StarfishSession {
    sf: Arc<StarfishFfi>,
    acb: Option<Arc<AcbFfi>>,
    storage: Box<StarfishStorage>,
    status: Box<DecoderStatus>,
    acb_id: c_long,
    display_bound: bool,
    display_playing: bool,
    pending_video_meta: Option<CString>,
    eos_sent: bool,
}

impl StarfishSession {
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
    ) -> Result<Self> {
        let mut storage = Box::new(StarfishStorage { _data: [0u8; 4096] });
        let status = Box::new(DecoderStatus::new());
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

        let meta_str = format!(
            r#"{{"context":"{}","content":"movie","video":{{"width":{},"height":{},"frameRate":{:.6},"scanType":"VIDEO_PROGRESSIVE","path":"network"}}}}"#,
            media_id, width.max(640), height.max(360), fps.clamp(24, 60) as f64
        );
        let pending_video_meta = CString::new(meta_str).ok();

        ACB_DISPLAY_READY.store(0, Ordering::Release);
        let mut acb_id: c_long = -1;
        if let Some(ref a) = acb {
            let id = unsafe { (a.create)() };
            if id >= 0 {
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
                    unsafe { (a.destroy)(id); }
                }
            }
        }

        let load_json = build_starfish_load_json(
            app_id, video_codec, width, height, fps, target_secs, audio_rate_hz, audio_channels,
        );
        let c_load = CString::new(load_json).map_err(|_| Error::Media("Invalid load JSON".into()))?;
        let status_ptr = (&*status as *const DecoderStatus) as *mut c_void;
        let loaded_ok = unsafe {
            let _ = (sf.notify_foreground)(obj);
            if let Some(load_fn) = sf.load_with_data {
                load_fn(obj, c_load.as_ptr(), starfish_cb_with_data, status_ptr)
            } else if let Some(load_fn) = sf.load_legacy {
                LEGACY_STATUS_PTR.store(status_ptr as u64, Ordering::Release);
                load_fn(obj, c_load.as_ptr(), starfish_cb_legacy)
            } else {
                false
            }
        };
        if !loaded_ok {
            LEGACY_STATUS_PTR.store(0, Ordering::Release);
            if let Some(ref a) = acb {
                if acb_id >= 0 {
                    unsafe { let _ = (a.finalize)(acb_id); (a.destroy)(acb_id); }
                }
            }
            if let Some(dtor) = sf.dtor { unsafe { dtor(obj); } }
            return Err(Error::Media("StarfishMediaAPIs::Load failed".into()));
        }

        Ok(Self {
            sf, acb, storage, status, acb_id,
            display_bound: false, display_playing: false,
            pending_video_meta, eos_sent: false,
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
        if !self.display_playing && self.acb_id >= 0 && ACB_DISPLAY_READY.load(Ordering::Acquire) != 0 {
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
        if data.is_empty() { return Ok(true); }
        let body = format!(
            r#"{{"bufferAddr":"0x{:x}","bufferSize":{},"pts":{},"esData":{}}}"#,
            data.as_ptr() as usize, data.len(),
            (pts_secs.max(0.0) * 1e9) as i64,
            if is_video { 1 } else { 2 }
        );
        let obj = self.obj_ptr();
        let reply = self.sf.feed_json(obj, &body)?;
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
            let body = format!(r#"{{"playRate":{:.6},"audioOutput":true}}"#, rate.clamp(0.5, 2.0));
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
        while self.status.unloaded.load(Ordering::Acquire) == 0 && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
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
        LEGACY_STATUS_PTR.store(0, Ordering::Release);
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
    stop_flag: AtomicBool,
    seek_target_ms: AtomicI64,
    video_area: Mutex<(i32, i32, i32, i32)>,
    area_dirty: AtomicBool,
    last_error: Mutex<Option<String>>,
}

impl SharedState {
    fn new(area: (i32, i32, i32, i32)) -> Self {
        Self {
            position_ms: AtomicU64::new(0), buffered_ms: AtomicU64::new(0),
            state: AtomicU32::new(0), paused: AtomicBool::new(false),
            muted: AtomicBool::new(false), speed_x100: AtomicU32::new(100),
            stop_flag: AtomicBool::new(false), seek_target_ms: AtomicI64::new(-1),
            video_area: Mutex::new(area), area_dirty: AtomicBool::new(false),
            last_error: Mutex::new(None),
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
        let _ = self.stop();
        let selected = select_streams_with_audio(info, max_height, true, audio_idx);
        if selected.video.is_none() && selected.hls_live_url.is_none() {
            return Err(Error::Media("Нет поддерживаемого аппаратного H.264/AAC или HLS потока".into()));
        }
        self.shared = Arc::new(SharedState::new(self.desired_area));
        self.shared.set_state(PlaybackState::Buffering);
        let shared = self.shared.clone();
        let http = self.http.clone();
        let app_id = self.app_id.clone();

        let handle = std::thread::spawn(move || {
            let sf = lazy_starfish_ffi();
            let acb = lazy_acb_ffi();
            if let Some(hls_url) = selected.hls_live_url {
                run_hls_loop(&http, sf, acb, &app_id, &hls_url, max_height, &shared);
            } else if let Some(vstream) = selected.video {
                run_mp4_loop(&http, sf, acb, &app_id, &vstream, selected.audio.as_ref(), &shared);
            }
        });
        self.worker = Some(handle);
        Ok(())
    }

    fn set_video_area(&mut self, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
        self.desired_area = (x, y, w, h);
        if let Ok(mut g) = self.shared.video_area.lock() { *g = (x, y, w, h); }
        self.shared.area_dirty.store(true, Ordering::Relaxed);
        Ok(())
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

struct EsPacket { data: Vec<u8>, pts_secs: f64 }

enum PrefetchMsg {
    Packets { gen: u64, v_pkts: Vec<EsPacket>, a_pkts: Vec<EsPacket>, eof: bool },
    Error { gen: u64, msg: String },
}

fn interruptible_sleep(stop_flag: &AtomicBool, total_ms: u64) -> bool {
    let mut waited = 0u64;
    while waited < total_ms {
        if stop_flag.load(Ordering::Relaxed) {
            return true;
        }
        let step = (total_ms - waited).min(50);
        std::thread::sleep(Duration::from_millis(step));
        waited += step;
    }
    stop_flag.load(Ordering::Relaxed)
}

fn fetch_range(http: &Arc<dyn HttpClient>, url: &str, start: u64, end: u64) -> Result<Vec<u8>> {
    let req = HttpRequest::get(url)
        .with_header("Range", format!("bytes={}-{}", start, end))
        .with_header("Accept", "*/*")
        .with_header("Connection", "keep-alive")
        .with_timeout_ms(12_000);
    let resp = http.execute(&req)?;
    if resp.status != 200 && resp.status != 206 {
        return Err(Error::HttpStatus { status: resp.status, body: String::new() });
    }
    if resp.body.is_empty() {
        return Err(Error::Network("Пустой ответ Range от сервера".into()));
    }
    Ok(resp.body)
}

fn fetch_range_with_retry(
    http: &Arc<dyn HttpClient>,
    url: &str,
    start: u64,
    end: u64,
    stop_flag: &AtomicBool,
) -> Result<Vec<u8>> {
    let backoffs = [150u64, 350, 750, 1500, 2500, 3500];
    let mut last_err = Error::Network("Сбой загрузки сегмента".into());
    for attempt in 0..=backoffs.len() {
        if stop_flag.load(Ordering::Relaxed) {
            return Err(Error::Network("Остановлено".into()));
        }
        match fetch_range(http, url, start, end) {
            Ok(bytes) => return Ok(bytes),
            Err(e) => {
                let is_fatal_http = match &e {
                    Error::HttpStatus { status, .. } => *status == 403 || *status == 410 || *status == 404,
                    _ => false,
                };
                last_err = e;
                if is_fatal_http && attempt >= 2 {
                    break;
                }
                if attempt < backoffs.len() {
                    if interruptible_sleep(stop_flag, backoffs[attempt]) {
                        return Err(Error::Network("Остановлено".into()));
                    }
                }
            }
        }
    }
    Err(last_err)
}

fn fetch_mp4_init(http: &Arc<dyn HttpClient>, url: &str, stop_flag: &AtomicBool) -> Result<(Mp4Init, Vec<u8>)> {
    let mut chunk_end = 262_143u64;
    for _ in 0..4 {
        let bytes = fetch_range_with_retry(http, url, 0, chunk_end, stop_flag)?;
        let init = parse_init(&bytes);
        let has_track = init.video.is_some() || init.audio.is_some();
        let has_sidx = !init.segments.is_empty();
        if has_track && (has_sidx || !init.is_fragmented || bytes.len() < chunk_end as usize) {
            return Ok((init, bytes));
        }
        chunk_end = (chunk_end + 1) * 4 - 1;
    }
    let bytes = fetch_range_with_retry(http, url, 0, 524_287, stop_flag)?;
    let init = parse_init(&bytes);
    Ok((init, bytes))
}

fn build_video_packets(samples: &[Mp4Sample], buf: &[u8], buf_base_off: u64, avc: &AvcConfig, out: &mut VecDeque<EsPacket>) {
    for s in samples {
        if s.offset < buf_base_off { continue; }
        let rel = (s.offset - buf_base_off) as usize;
        let end = rel.saturating_add(s.size as usize);
        if end > buf.len() { continue; }
        let annexb = avcc_to_annexb(avc, &buf[rel..end], s.is_keyframe);
        if !annexb.is_empty() { out.push_back(EsPacket { data: annexb, pts_secs: s.pts_secs }); }
    }
}

fn build_audio_packets(samples: &[Mp4Sample], buf: &[u8], buf_base_off: u64, aac: &AacConfig, out: &mut VecDeque<EsPacket>) {
    for s in samples {
        if s.offset < buf_base_off { continue; }
        let rel = (s.offset - buf_base_off) as usize;
        let end = rel.saturating_add(s.size as usize);
        if end > buf.len() { continue; }
        let adts = wrap_adts(aac, &buf[rel..end]);
        if !adts.is_empty() { out.push_back(EsPacket { data: adts, pts_secs: s.pts_secs }); }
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
) {
    let (v_init, v_head) = match fetch_mp4_init(http, &vstream.url, &shared.stop_flag) {
        Ok(v) => v,
        Err(e) => { shared.set_error(format!("Ошибка загрузки видеопотока: {}", e)); return; }
    };
    let v_track = match v_init.video.as_ref() {
        Some(t) => t.clone(),
        None => { shared.set_error("Не найдена H.264 видеодорожка".into()); return; }
    };
    let avc = match v_track.avc.clone() {
        Some(a) => a,
        None => { shared.set_error("Отсутствует avcC конфигурация H.264".into()); return; }
    };

    let a_init_opt = if let Some(as_ref) = astream {
        match fetch_mp4_init(http, &as_ref.url, &shared.stop_flag) {
            Ok((ai, _)) => Some(ai),
            Err(_) => None,
        }
    } else if v_init.audio.is_some() {
        Some(v_init.clone())
    } else {
        None
    };
    let a_track = a_init_opt.as_ref().and_then(|ai| ai.audio.clone());
    let aac = a_track.as_ref().and_then(|t| t.aac.clone()).unwrap_or(AacConfig {
        object_type: 2, sample_rate_index: 3, sample_rate: 48000, channels: 2,
    });

    let v_codec = if vstream.codec.starts_with("vp09") || vstream.codec.starts_with("vp9") { "VP9" } else { "H264" };
    let width = if avc.width > 0 { avc.width } else { vstream.width.max(1280) };
    let height = if avc.height > 0 { avc.height } else { vstream.height.max(720) };
    let fps = vstream.fps.clamp(24, 60);
    let initial_seek_ms = shared.seek_target_ms.swap(-1, Ordering::Relaxed);
    let start_secs = if initial_seek_ms > 0 { initial_seek_ms as f64 / 1000.0 } else { 0.0 };
    shared.position_ms.store((start_secs * 1000.0) as u64, Ordering::Relaxed);
    let mut session = if let Some(sf_ffi) = sf {
        match StarfishSession::open(sf_ffi, acb, app_id, v_codec, width, height, fps, start_secs, aac.sample_rate, aac.channels, shared.get_area()) {
            Ok(s) => Some(s),
            Err(e) => { shared.set_error(format!("Starfish HW: {}", e)); return; }
        }
    } else { None };

    let mut v_queue: VecDeque<EsPacket> = VecDeque::new();
    let mut a_queue: VecDeque<EsPacket> = VecDeque::new();
    let mut v_eof = false;
    let mut a_eof = a_track.is_none();

    let v_seek_gen = Arc::new(AtomicU64::new(0));
    let v_seek_idx = Arc::new(AtomicI64::new(-1));
    let a_seek_gen = Arc::new(AtomicU64::new(0));
    let a_seek_idx = Arc::new(AtomicI64::new(-1));

    let interleaved_progressive = !v_init.is_fragmented && !v_track.samples.is_empty();
    if start_secs > 0.0 {
     if v_init.is_fragmented { let idx = v_init.segments.iter().rposition(|s| s.start_secs <= start_secs).unwrap_or(0); v_seek_idx.store(idx as i64, Ordering::Release); } else if interleaved_progressive { let idx = v_track.samples.iter().rposition(|s| s.is_keyframe && s.pts_secs <= start_secs).unwrap_or(0); v_seek_idx.store(idx as i64, Ordering::Release); }
        if let Some(ref ai) = a_init_opt { if ai.is_fragmented { let idx = ai.segments.iter().rposition(|s| s.start_secs <= start_secs).unwrap_or(0); a_seek_idx.store(idx as i64, Ordering::Release); } }
    }
    
    let v_rx = if v_init.is_fragmented && !v_init.segments.is_empty() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<PrefetchMsg>(6);
        let http_v = http.clone();
        let url_v = vstream.url.clone();
        let segs_v = v_init.segments.clone();
        let track_v = v_track.clone();
        let avc_v = avc.clone();
        let stop_v = shared.clone();
        let gen_v = v_seek_gen.clone();
        let sidx_v = v_seek_idx.clone();
        std::thread::spawn(move || {
            let mut idx = 0usize;
            let mut cur_gen = 0u64;
            while !stop_v.stop_flag.load(Ordering::Relaxed) {
                let req_idx = sidx_v.swap(-1, Ordering::AcqRel);
                if req_idx >= 0 {
                    idx = req_idx as usize;
                    cur_gen = gen_v.load(Ordering::Acquire);
                }
                if idx >= segs_v.len() {
                    if tx.send(PrefetchMsg::Packets { gen: cur_gen, v_pkts: Vec::new(), a_pkts: Vec::new(), eof: true }).is_err() { break; }
                    while !stop_v.stop_flag.load(Ordering::Relaxed) && sidx_v.load(Ordering::Acquire) < 0 {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    continue;
                }
                let seg = &segs_v[idx];
                idx += 1;
                match fetch_range_with_retry(&http_v, &url_v, seg.byte_offset, seg.byte_offset + seg.byte_size.saturating_sub(1), &stop_v.stop_flag) {
                    Ok(seg_bytes) => {
                        let samples = parse_fragment(&seg_bytes, &track_v);
                        let mut pkts = VecDeque::with_capacity(samples.len());
                        build_video_packets(&samples, &seg_bytes, 0, &avc_v, &mut pkts);
                        let eof = idx >= segs_v.len();
                        if tx.send(PrefetchMsg::Packets { gen: cur_gen, v_pkts: pkts.into(), a_pkts: Vec::new(), eof }).is_err() { break; }
                    }
                    Err(e) => {
                        let _ = tx.send(PrefetchMsg::Error { gen: cur_gen, msg: format!("Обрыв видеопотока: {}", e) });
                        break;
                    }
                }
            }
        });
        Some(rx)
    } else if interleaved_progressive {
        // Chunked progressive MP4 streaming (removes 32 MB / 45-60s hard cap!)
        let (tx, rx) = std::sync::mpsc::sync_channel::<PrefetchMsg>(6);
        let http_v = http.clone();
        let url_v = vstream.url.clone();
        let v_samples = v_track.samples.clone();
        let a_samples = a_track.as_ref().map(|t| t.samples.clone()).unwrap_or_default();
        let avc_v = avc.clone();
        let aac_v = aac.clone();
        let head_buf = v_head.clone();
        let stop_v = shared.clone();
        let gen_v = v_seek_gen.clone();
        let sidx_v = v_seek_idx.clone();
        std::thread::spawn(move || {
            const CHUNK_BYTES: u64 = 1_500_000;
            let mut v_idx = 0usize;
            let mut a_idx = 0usize;
            let mut cur_gen = 0u64;
            while !stop_v.stop_flag.load(Ordering::Relaxed) {
                let req_idx = sidx_v.swap(-1, Ordering::AcqRel);
                if req_idx >= 0 {
                    v_idx = (req_idx as usize).min(v_samples.len());
                    let target_pts = v_samples.get(v_idx).map(|s| s.pts_secs).unwrap_or(0.0);
                    a_idx = a_samples.iter().position(|s| s.pts_secs >= target_pts).unwrap_or(a_samples.len());
                    cur_gen = gen_v.load(Ordering::Acquire);
                }
                if v_idx >= v_samples.len() {
                    if tx.send(PrefetchMsg::Packets { gen: cur_gen, v_pkts: Vec::new(), a_pkts: Vec::new(), eof: true }).is_err() { break; }
                    while !stop_v.stop_flag.load(Ordering::Relaxed) && sidx_v.load(Ordering::Acquire) < 0 {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    continue;
                }
                let start_v = v_idx;
                let mut range_start = v_samples[start_v].offset;
                let mut range_end = v_samples[start_v].offset + v_samples[start_v].size as u64;
                while v_idx < v_samples.len() {
                    let s = &v_samples[v_idx];
                    let s_end = s.offset + s.size as u64;
                    if v_idx > start_v && s_end.saturating_sub(range_start) > CHUNK_BYTES {
                        break;
                    }
                    if s.offset < range_start { range_start = s.offset; }
                    if s_end > range_end { range_end = s_end; }
                    v_idx += 1;
                }
                let chunk_max_pts = v_samples[v_idx - 1].pts_secs + 0.1;
                let start_a = a_idx;
                while a_idx < a_samples.len() && a_samples[a_idx].pts_secs <= chunk_max_pts {
                    let s = &a_samples[a_idx];
                    let s_end = s.offset + s.size as u64;
                    if s.offset < range_start { range_start = s.offset; }
                    if s_end > range_end { range_end = s_end; }
                    a_idx += 1;
                }
                if range_end <= range_start { continue; }
                let chunk_res = if range_end <= head_buf.len() as u64 {
                    Ok(head_buf[range_start as usize..range_end as usize].to_vec())
                } else {
                    fetch_range_with_retry(&http_v, &url_v, range_start, range_end - 1, &stop_v.stop_flag)
                };
                match chunk_res {
                    Ok(buf) => {
                        let mut vp = VecDeque::with_capacity(v_idx - start_v);
                        let mut ap = VecDeque::with_capacity(a_idx.saturating_sub(start_a));
                        build_video_packets(&v_samples[start_v..v_idx], &buf, range_start, &avc_v, &mut vp);
                        if start_a < a_idx {
                            build_audio_packets(&a_samples[start_a..a_idx], &buf, range_start, &aac_v, &mut ap);
                        }
                        let eof = v_idx >= v_samples.len();
                        if tx.send(PrefetchMsg::Packets { gen: cur_gen, v_pkts: vp.into(), a_pkts: ap.into(), eof }).is_err() { break; }
                    }
                    Err(e) => {
                        let _ = tx.send(PrefetchMsg::Error { gen: cur_gen, msg: format!("Обрыв загрузки MP4: {}", e) });
                        break;
                    }
                }
            }
        });
        Some(rx)
    } else {
        v_eof = true;
        a_eof = true;
        None
    };

    let a_rx = if let (Some(as_ref), Some(ref ai), Some(ref at)) = (astream, &a_init_opt, &a_track) {
        if ai.is_fragmented && !ai.segments.is_empty() {
            let (tx, rx) = std::sync::mpsc::sync_channel::<PrefetchMsg>(8);
            let http_a = http.clone();
            let url_a = as_ref.url.clone();
            let segs_a = ai.segments.clone();
            let track_a = at.clone();
            let aac_a = aac.clone();
            let stop_a = shared.clone();
            let gen_a = a_seek_gen.clone();
            let sidx_a = a_seek_idx.clone();
            std::thread::spawn(move || {
                let mut idx = 0usize;
                let mut cur_gen = 0u64;
                while !stop_a.stop_flag.load(Ordering::Relaxed) {
                    let req_idx = sidx_a.swap(-1, Ordering::AcqRel);
                    if req_idx >= 0 {
                        idx = req_idx as usize;
                        cur_gen = gen_a.load(Ordering::Acquire);
                    }
                    if idx >= segs_a.len() {
                        if tx.send(PrefetchMsg::Packets { gen: cur_gen, v_pkts: Vec::new(), a_pkts: Vec::new(), eof: true }).is_err() { break; }
                        while !stop_a.stop_flag.load(Ordering::Relaxed) && sidx_a.load(Ordering::Acquire) < 0 {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        continue;
                    }
                    let seg = &segs_a[idx];
                    idx += 1;
                    match fetch_range_with_retry(&http_a, &url_a, seg.byte_offset, seg.byte_offset + seg.byte_size.saturating_sub(1), &stop_a.stop_flag) {
                        Ok(seg_bytes) => {
                            let samples = parse_fragment(&seg_bytes, &track_a);
                            let mut pkts = VecDeque::with_capacity(samples.len());
                            build_audio_packets(&samples, &seg_bytes, 0, &aac_a, &mut pkts);
                            let eof = idx >= segs_a.len();
                            if tx.send(PrefetchMsg::Packets { gen: cur_gen, v_pkts: Vec::new(), a_pkts: pkts.into(), eof }).is_err() { break; }
                        }
                        Err(e) => {
                            let _ = tx.send(PrefetchMsg::Error { gen: cur_gen, msg: format!("Обрыв аудиопотока: {}", e) });
                            break;
                        }
                    }
                }
            });
            Some(rx)
        } else {
            if !interleaved_progressive { a_eof = true; }
            None
        }
    } else {
        None
    };

    let mut cur_seek_gen = 0u64;
    let mut clock_secs = start_secs;
    let mut last_tick = Instant::now();
    let mut last_play_try = Instant::now() - Duration::from_secs(1);
    let mut last_frame_progress = Instant::now();
    let mut last_stall_recover = Instant::now() - Duration::from_secs(20);
    let mut eos_sent_at: Option<Instant> = None;
    let mut applied_speed_x100 = 0u32;
    let mut was_paused = false;
    shared.set_state(PlaybackState::Buffering);

    while !shared.stop_flag.load(Ordering::Relaxed) {
        let seek_ms = if match session { Some(ref s) => s.status.loaded.load(Ordering::Acquire) != 0, None => true } { shared.seek_target_ms.swap(-1, Ordering::Relaxed) } else { -1 };
        if seek_ms >= 0 {
            let target_s = seek_ms as f64 / 1000.0;
            v_queue.clear();
            a_queue.clear();
            eos_sent_at = None;
            cur_seek_gen += 1;
            if v_init.is_fragmented {
                let idx = v_init.segments.iter().rposition(|s| s.start_secs <= target_s).unwrap_or(0);
                v_seek_gen.store(cur_seek_gen, Ordering::Release);
                v_seek_idx.store(idx as i64, Ordering::Release);
                v_eof = false;
            } else if interleaved_progressive {
                let idx = v_track.samples.iter().rposition(|s| s.is_keyframe && s.pts_secs <= target_s).unwrap_or(0);
                v_seek_gen.store(cur_seek_gen, Ordering::Release);
                v_seek_idx.store(idx as i64, Ordering::Release);
                v_eof = false;
                a_eof = a_track.is_none();
            }
            if let Some(ref ai) = a_init_opt {
                if ai.is_fragmented {
                    let idx = ai.segments.iter().rposition(|s| s.start_secs <= target_s).unwrap_or(0);
                    a_seek_gen.store(cur_seek_gen, Ordering::Release);
                    a_seek_idx.store(idx as i64, Ordering::Release);
                    a_eof = false;
                }
            }
            if let Some(ref mut s) = session { let _ = s.seek_ms(seek_ms); }
            clock_secs = target_s;
            last_frame_progress = Instant::now();
            shared.position_ms.store(seek_ms as u64, Ordering::Relaxed);
            shared.set_state(PlaybackState::Buffering);
        }

        if shared.area_dirty.swap(false, Ordering::Relaxed) {
            if let Some(ref mut s) = session { s.set_window(shared.get_area()); }
        }

        if let Some(ref rx) = v_rx {
            while v_queue.len() < 480 {
                match rx.try_recv() {
                    Ok(PrefetchMsg::Packets { gen, v_pkts, a_pkts, eof }) => {
                        if gen == cur_seek_gen {
                            v_queue.extend(v_pkts);
                            if interleaved_progressive {
                                a_queue.extend(a_pkts);
                                if eof { a_eof = true; }
                            }
                            if eof { v_eof = true; }
                        }
                    }
                    Ok(PrefetchMsg::Error { gen, msg }) => {
                        if gen == cur_seek_gen {
                            shared.set_error(msg);
                            return;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
        if let Some(ref rx) = a_rx {
            while a_queue.len() < 900 {
                match rx.try_recv() {
                    Ok(PrefetchMsg::Packets { gen, a_pkts, eof, .. }) => {
                        if gen == cur_seek_gen {
                            a_queue.extend(a_pkts);
                            if eof { a_eof = true; }
                        }
                    }
                    Ok(PrefetchMsg::Error { gen, msg }) => {
                        if gen == cur_seek_gen {
                            shared.set_error(msg);
                            return;
                        }
                    }
                    Err(_) => break,
                }
            }
        }

        let buf_end = v_queue.back().map(|p| p.pts_secs).unwrap_or(clock_secs);
        shared.buffered_ms.store((buf_end * 1000.0) as u64, Ordering::Relaxed);
        let paused = shared.paused.load(Ordering::Relaxed);
        let speed_x100 = shared.speed_x100.load(Ordering::Relaxed);

        if let Some(ref mut s) = session {
            s.poll_display();
            if s.status.error.load(Ordering::Acquire) != 0 {
                shared.set_error("Ошибка аппаратного декодера Starfish".into());
                return;
            }
            if paused != was_paused {
                if paused { let _ = s.pause(); } else { let _ = s.play(); }
                was_paused = paused;
                last_frame_progress = Instant::now();
            }
            if s.display_bound && speed_x100 != applied_speed_x100 {
                let _ = s.set_play_rate(speed_x100 as f32 / 100.0);
                applied_speed_x100 = speed_x100;
            }

            let hw_started = s.status.frame_ns.load(Ordering::Acquire) >= 0;
            let feed_limit = clock_secs + if hw_started { 6.0 } else { 8.0 };
            let muted = shared.muted.load(Ordering::Relaxed);
            while let Some(pkt) = a_queue.front() {
                if pkt.pts_secs > feed_limit { break; }
                if muted { a_queue.pop_front(); continue; }
                match s.feed_packet(&pkt.data, pkt.pts_secs, false) {
                    Ok(true) => { a_queue.pop_front(); }
                    Ok(false) => break,
                    Err(e) => { shared.set_error(e.to_string()); return; }
                }
            }
            while let Some(pkt) = v_queue.front() {
                if pkt.pts_secs > feed_limit { break; }
                match s.feed_packet(&pkt.data, pkt.pts_secs, true) {
                    Ok(true) => { v_queue.pop_front(); }
                    Ok(false) => break,
                    Err(e) => { shared.set_error(e.to_string()); return; }
                }
            }

            if !paused && s.status.playing.load(Ordering::Acquire) == 0 && last_play_try.elapsed() >= Duration::from_millis(250) {
                let _ = s.play();
                last_play_try = Instant::now();
            }

            let frame_ns = s.status.frame_ns.load(Ordering::Acquire);
            if frame_ns >= 0 {
                let hw_secs = frame_ns as f64 / 1e9;
                if hw_secs > clock_secs {
                    clock_secs = hw_secs;
                    last_frame_progress = Instant::now();
                    shared.position_ms.store((clock_secs * 1000.0) as u64, Ordering::Relaxed);
                }
                if v_queue.is_empty() && !v_eof && !paused && last_frame_progress.elapsed() > Duration::from_millis(800) {
                    shared.set_state(PlaybackState::Buffering);
                } else {
                    shared.set_state(if paused { PlaybackState::Paused } else { PlaybackState::Playing });
                }
            }

            // Watchdog: recover if Starfish pipeline stalls mid-playback while packets are queued
            if !paused && hw_started && !v_queue.is_empty() && last_frame_progress.elapsed() > Duration::from_secs(6) {
                if last_stall_recover.elapsed() > Duration::from_secs(12) {
                    let _ = s.play();
                    let _ = s.set_play_rate(speed_x100 as f32 / 100.0);
                    if last_frame_progress.elapsed() > Duration::from_secs(10) {
                        shared.seek_target_ms.store((clock_secs * 1000.0) as i64, Ordering::Relaxed);
                    }
                    last_stall_recover = Instant::now();
                }
            }

            if v_eof && a_eof && v_queue.is_empty() && a_queue.is_empty() {
                s.push_eos();
                if eos_sent_at.is_none() {
                    eos_sent_at = Some(Instant::now());
                }
                let eos_timed_out = eos_sent_at.map(|t| t.elapsed() > Duration::from_secs(4)).unwrap_or(false);
                if s.status.ended.load(Ordering::Acquire) != 0 || eos_timed_out {
                    shared.set_state(PlaybackState::Ended);
                    return;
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
                if v_eof && v_queue.is_empty() { shared.set_state(PlaybackState::Ended); return; }
            }
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn normalize_live_pts(raw_pts: f64, origin: &Mutex<Option<f64>>) -> f64 {
    if let Ok(mut g) = origin.lock() {
        let base = match *g {
            Some(b) => b,
            None => {
                *g = Some(raw_pts);
                raw_pts
            }
        };
        let mut rel = raw_pts - base;
        if rel < -1000.0 {
            rel += MPEGTS_PTS_WRAP_SECS;
        }
        if rel < 0.0 { 0.0 } else { rel }
    } else {
        raw_pts.max(0.0)
    }
}

fn spawn_hls_fetcher(
    http: Arc<dyn HttpClient>,
    media_url: String,
    is_audio_only: bool,
    pts_origin: Arc<Mutex<Option<f64>>>,
    stop_flag: Arc<SharedState>,
) -> std::sync::mpsc::Receiver<(Vec<EsPacket>, Vec<EsPacket>, bool)> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<(Vec<EsPacket>, Vec<EsPacket>, bool)>(8);
    std::thread::spawn(move || {
        let mut seen_urls: VecDeque<String> = VecDeque::with_capacity(64);
        let mut last_seq: Option<u64> = None;
        let mut first_poll = true;
        let mut cached_map_url: Option<String> = None;
        let mut cached_init: Option<Mp4Init> = None;

        while !stop_flag.stop_flag.load(Ordering::Relaxed) {
            let mut poll_wait_ms = 1500u64;
            if let Ok(resp) = http.execute(&HttpRequest::get(&media_url).with_timeout_ms(8_000)) {
                if resp.status == 200 {
                    if let Ok(txt) = resp.text() {
                        let pl = parse_media_playlist_full(&media_url, &txt);
                        poll_wait_ms = ((pl.target_duration * 0.5).clamp(0.8, 3.0) * 1000.0) as u64;

                        // Fetch fMP4 init segment if #EXT-X-MAP is present
                        if let Some(ref map_u) = pl.map_url {
                            if cached_map_url.as_deref() != Some(map_u.as_str()) {
                                if let Ok(init_resp) = http.execute(&HttpRequest::get(map_u).with_timeout_ms(8_000)) {
                                    if init_resp.status == 200 && !init_resp.body.is_empty() {
                                        cached_init = Some(parse_init(&init_resp.body));
                                        cached_map_url = Some(map_u.clone());
                                    }
                                }
                            }
                        }

                        // Join at live edge (last 3 segments) on initial poll unless VOD/endlist
                        let start_idx = if first_poll && !pl.is_endlist && pl.segments.len() > 3 {
                            pl.segments.len() - 3
                        } else {
                            0
                        };
                        first_poll = false;

                        for seg in &pl.segments[start_idx..] {
                            if stop_flag.stop_flag.load(Ordering::Relaxed) { return; }
                            if let Some(ls) = last_seq {
                                if seg.sequence <= ls && seen_urls.iter().any(|u| u == &seg.url) {
                                    continue;
                                }
                            }
                            if seen_urls.iter().any(|u| u == &seg.url) {
                                continue;
                            }
                            let seg_resp = match http.execute(&HttpRequest::get(&seg.url).with_timeout_ms(8_000)) {
                                Ok(r) if r.status == 200 && !r.body.is_empty() => r,
                                _ => continue,
                            };
                            last_seq = Some(seg.sequence);
                            if seen_urls.len() >= 64 { seen_urls.pop_front(); }
                            seen_urls.push_back(seg.url.clone());

                            let mut v_pkts = Vec::new();
                            let mut a_pkts = Vec::new();

                            if let Some(ref init) = cached_init {
                                if !is_audio_only {
                                    if let Some(ref vt) = init.video {
                                        if let Some(ref avc) = vt.avc {
                                            let samples = parse_fragment(&seg_resp.body, vt);
                                            let mut q = VecDeque::with_capacity(samples.len());
                                            build_video_packets(&samples, &seg_resp.body, 0, avc, &mut q);
                                            for mut p in q {
                                                p.pts_secs = normalize_live_pts(p.pts_secs, &pts_origin);
                                                v_pkts.push(p);
                                            }
                                        }
                                    }
                                }
                                if let Some(ref at) = init.audio {
                                    let aac = at.aac.clone().unwrap_or(AacConfig {
                                        object_type: 2, sample_rate_index: 3, sample_rate: 48000, channels: 2,
                                    });
                                    let samples = parse_fragment(&seg_resp.body, at);
                                    let mut q = VecDeque::with_capacity(samples.len());
                                    build_audio_packets(&samples, &seg_resp.body, 0, &aac, &mut q);
                                    for mut p in q {
                                        p.pts_secs = normalize_live_pts(p.pts_secs, &pts_origin);
                                        a_pkts.push(p);
                                    }
                                }
                            } else {
                                let ts_pkts = demux_mpegts(&seg_resp.body);
                                for p in ts_pkts {
                                    let norm_pts = normalize_live_pts(p.pts_secs, &pts_origin);
                                    let ep = EsPacket { data: p.data, pts_secs: norm_pts };
                                    if p.is_video && !is_audio_only {
                                        v_pkts.push(ep);
                                    } else if !p.is_video {
                                        a_pkts.push(ep);
                                    }
                                }
                            }

                            if tx.send((v_pkts, a_pkts, false)).is_err() {
                                return;
                            }
                        }

                        if pl.is_endlist {
                            let _ = tx.send((Vec::new(), Vec::new(), true));
                            return;
                        }
                    }
                }
            }
            if interruptible_sleep(&stop_flag.stop_flag, poll_wait_ms) {
                return;
            }
        }
    });
    rx
}

fn run_hls_loop(
    http: &Arc<dyn HttpClient>,
    sf: Option<Arc<StarfishFfi>>,
    acb: Option<Arc<AcbFfi>>,
    app_id: &str,
    hls_url: &str,
    max_height: u32,
    shared: &Arc<SharedState>,
) {
    let master_txt = match http.execute(&HttpRequest::get(hls_url).with_timeout_ms(10_000)).and_then(|r| r.text()) {
        Ok(t) => t,
        Err(e) => { shared.set_error(format!("Ошибка HLS манифеста: {}", e)); return; }
    };
    let variants = parse_master_playlist(hls_url, &master_txt);
    let audio_renditions = parse_audio_renditions(hls_url, &master_txt);
    let best_var = select_best_variant(&variants, max_height);

    let media_url = best_var.map(|v| v.url.clone()).unwrap_or_else(|| hls_url.to_string());
    let width = best_var.map(|v| if v.width > 0 { v.width } else { 1920 }).unwrap_or(1920);
    let height = best_var.map(|v| if v.height > 0 { v.height } else { 1080 }).unwrap_or(1080);
    let fps = best_var.map(|v| (v.frame_rate.round() as u32).clamp(24, 60)).unwrap_or(30);
    let audio_url = best_var
        .and_then(|v| v.audio_group.as_deref())
        .and_then(|gid| select_audio_rendition(&audio_renditions, Some(gid)))
        .map(|r| r.url.clone());

    let mut session = if let Some(sf_ffi) = sf {
        match StarfishSession::open(sf_ffi, acb, app_id, "H264", width, height, fps, 0.0, 48000, 2, shared.get_area()) {
            Ok(s) => Some(s),
            Err(e) => { shared.set_error(format!("Starfish HLS HW: {}", e)); return; }
        }
    } else { None };

    let pts_origin: Arc<Mutex<Option<f64>>> = Arc::new(Mutex::new(None));
    let v_rx = spawn_hls_fetcher(http.clone(), media_url, false, pts_origin.clone(), shared.clone());
    let a_rx = audio_url.map(|u| spawn_hls_fetcher(http.clone(), u, true, pts_origin.clone(), shared.clone()));

    let mut v_queue: VecDeque<EsPacket> = VecDeque::new();
    let mut a_queue: VecDeque<EsPacket> = VecDeque::new();
    let mut v_eof = false;
    let mut a_eof = a_rx.is_none();
    let mut clock_secs = 0.0f64;
    let mut last_tick = Instant::now();
    let mut last_play_try = Instant::now() - Duration::from_secs(1);
    let mut applied_rate = false;
    let mut was_paused = false;
    shared.set_state(PlaybackState::Buffering);

    while !shared.stop_flag.load(Ordering::Relaxed) {
        if shared.area_dirty.swap(false, Ordering::Relaxed) {
            if let Some(ref mut s) = session { s.set_window(shared.get_area()); }
        }

        while v_queue.len() < 480 {
            match v_rx.try_recv() {
                Ok((vp, ap, eof)) => {
                    v_queue.extend(vp);
                    a_queue.extend(ap);
                    if eof { v_eof = true; }
                }
                Err(_) => break,
            }
        }
        if let Some(ref rx) = a_rx {
            while a_queue.len() < 900 {
                match rx.try_recv() {
                    Ok((_, ap, eof)) => {
                        a_queue.extend(ap);
                        if eof { a_eof = true; }
                    }
                    Err(_) => break,
                }
            }
        }

        let buf_end = v_queue.back().map(|p| p.pts_secs).unwrap_or(clock_secs);
        shared.buffered_ms.store((buf_end * 1000.0) as u64, Ordering::Relaxed);
        let paused = shared.paused.load(Ordering::Relaxed);
        let muted = shared.muted.load(Ordering::Relaxed);

        if let Some(ref mut s) = session {
            s.poll_display();
            if s.status.error.load(Ordering::Acquire) != 0 {
                shared.set_error("Ошибка аппаратного декодера Starfish (HLS)".into());
                return;
            }
            if paused != was_paused {
                if paused { let _ = s.pause(); } else { let _ = s.play(); }
                was_paused = paused;
            }
            if s.display_bound && !applied_rate {
                let _ = s.set_play_rate(1.0);
                applied_rate = true;
            }

            let feed_limit = clock_secs + 6.0;
            while let Some(pkt) = a_queue.front() {
                if pkt.pts_secs > feed_limit { break; }
                if muted { a_queue.pop_front(); continue; }
                match s.feed_packet(&pkt.data, pkt.pts_secs, false) {
                    Ok(true) => { a_queue.pop_front(); }
                    Ok(false) => break,
                    Err(e) => { shared.set_error(e.to_string()); return; }
                }
            }
            while let Some(pkt) = v_queue.front() {
                if pkt.pts_secs > feed_limit { break; }
                match s.feed_packet(&pkt.data, pkt.pts_secs, true) {
                    Ok(true) => { v_queue.pop_front(); }
                    Ok(false) => break,
                    Err(e) => { shared.set_error(e.to_string()); return; }
                }
            }

            if !paused && s.status.playing.load(Ordering::Acquire) == 0 && last_play_try.elapsed() >= Duration::from_millis(250) {
                let _ = s.play();
                last_play_try = Instant::now();
            }

            let frame_ns = s.status.frame_ns.load(Ordering::Acquire);
            if frame_ns >= 0 {
                let hw_secs = frame_ns as f64 / 1e9;
                if hw_secs > clock_secs {
                    clock_secs = hw_secs;
                    shared.position_ms.store((clock_secs * 1000.0) as u64, Ordering::Relaxed);
                }
                shared.set_state(if paused { PlaybackState::Paused } else { PlaybackState::Playing });
            }

            if v_eof && a_eof && v_queue.is_empty() && a_queue.is_empty() {
                s.push_eos();
                if s.status.ended.load(Ordering::Acquire) != 0 {
                    shared.set_state(PlaybackState::Ended);
                    return;
                }
            }
        } else {
            let dt = last_tick.elapsed().as_secs_f64();
            last_tick = Instant::now();
            if !paused {
                clock_secs += dt;
                shared.position_ms.store((clock_secs * 1000.0) as u64, Ordering::Relaxed);
                while v_queue.front().map(|p| p.pts_secs <= clock_secs).unwrap_or(false) { v_queue.pop_front(); }
                while a_queue.front().map(|p| p.pts_secs <= clock_secs).unwrap_or(false) { a_queue.pop_front(); }
                shared.set_state(PlaybackState::Playing);
                if v_eof && v_queue.is_empty() { shared.set_state(PlaybackState::Ended); return; }
            }
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_starfish_load_json_matches_leantube() {
        let j = build_starfish_load_json("com.rusttube.app", "H264", 1920, 1080, 60, 12.5, 48000, 2);
        assert!(j.contains(r#""mediaTransportType":"BUFFERSTREAM""#));
        assert!(j.contains(r#""seperatedPTS":true"#));
        assert!(j.contains(r#""ptsToDecode":12500000000"#));
        assert!(j.contains(r#""format":"adts""#));
        assert!(j.contains(r#""frequency":48.000"#));
        assert!(j.contains(r#""seekMode":"keep-rate""#));
        assert!(j.contains(r#""trickType":"client-side""#));
    }
}
