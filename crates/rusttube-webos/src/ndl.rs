//! Real LG webOS 3.5 `libNDL_directmedia.so.1` (API v1) hardware H.264 + AAC MediaBackend.

use rusttube_core::error::{Error, Result};
use rusttube_core::http::{HttpClient, HttpRequest};
use rusttube_core::models::{AudioStream, PlaybackInfo, VideoStream};
use rusttube_player::hls::{demux_mpegts, parse_master_playlist, parse_media_playlist, select_best_variant};
use rusttube_player::mp4::{avcc_to_annexb, parse_fragment, parse_init, wrap_adts, AacConfig, AvcConfig, Mp4Init};
use rusttube_core::config::PlaybackProfile;
use rusttube_player::selector::select_streams_with_profile;
use rusttube_player::{MediaBackend, PlaybackState};
use std::collections::{HashSet, VecDeque};
use std::ffi::{c_void, CString};
use std::os::raw::{c_char, c_int, c_uint, c_ulonglong};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(unix)]
extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[repr(C)]
struct NdlVideoInfo { width: c_int, height: c_int, source: c_int }

#[repr(C)]
struct NdlAudioInfo {
    number_of_channel: c_uint, bit_per_sample: c_uint, no_delay_mode: c_int,
    no_delay_upper_time: c_int, no_delay_lower_time: c_int, channel: c_int,
    source: c_int, frequency: c_int,
}

fn ndl_freq_enum(hz: u32) -> c_int {
    match hz {
        4000 => 1, 8000 => 2, 11025 => 3, 12000 => 4, 16000 => 5,
        22050 => 6, 24000 => 7, 32000 => 8, 44100 => 9, 48000 => 10, 64000 => 11, _ => 10,
    }
}

static RESOURCE_RELEASED: AtomicBool = AtomicBool::new(false);

extern "C" fn ndl_resource_released(_kind: *const c_char) {
    RESOURCE_RELEASED.store(true, Ordering::Relaxed);
}
extern "C" fn ndl_video_frame_cb(_userdata: c_ulonglong) {}

struct NdlV1Ffi {
    _lib: *mut c_void,
    init: unsafe extern "C" fn(*const c_char, Option<extern "C" fn(*const c_char)>) -> c_int,
    set_app_state: Option<unsafe extern "C" fn(c_int) -> c_int>,
    quit: unsafe extern "C" fn() -> c_int,
    video_open: unsafe extern "C" fn(*mut NdlVideoInfo) -> c_int,
    video_close: unsafe extern "C" fn() -> c_int,
    video_set_area: unsafe extern "C" fn(c_int, c_int, c_int, c_int) -> c_int,
    video_set_cb: unsafe extern "C" fn(Option<extern "C" fn(c_ulonglong)>) -> c_int,
    video_play_cb: unsafe extern "C" fn(*const c_void, c_uint, c_ulonglong) -> c_int,
    video_flush: Option<unsafe extern "C" fn() -> c_int>,
    audio_open: unsafe extern "C" fn(*mut NdlAudioInfo) -> c_int,
    audio_close: unsafe extern "C" fn() -> c_int,
    audio_play: unsafe extern "C" fn(*mut c_void, c_uint) -> c_int,
    audio_pause: Option<unsafe extern "C" fn() -> c_int>,
    audio_resume: Option<unsafe extern "C" fn() -> c_int>,
    audio_flush: Option<unsafe extern "C" fn() -> c_int>,
}

unsafe impl Send for NdlV1Ffi {}
unsafe impl Sync for NdlV1Ffi {}

impl NdlV1Ffi {
    #[cfg(unix)]
    fn try_load() -> Option<Self> {
        unsafe {
            let mut h = std::ptr::null_mut();
            for name in ["libNDL_directmedia.so.1", "libNDL_directmedia.so"] {
                let c = CString::new(name).unwrap();
                h = dlopen(c.as_ptr(), 1);
                if !h.is_null() { break; }
            }
            if h.is_null() { return None; }
            macro_rules! req { ($n:expr, $t:ty) => {{ let cs = CString::new($n).unwrap(); let p = dlsym(h, cs.as_ptr()); if p.is_null() { return None; } std::mem::transmute::<*mut c_void, $t>(p) }}; }
            macro_rules! opt { ($n:expr, $t:ty) => {{ let cs = CString::new($n).unwrap(); let p = dlsym(h, cs.as_ptr()); if p.is_null() { None } else { Some(std::mem::transmute::<*mut c_void, $t>(p)) } }}; }
            Some(Self {
                _lib: h,
                init: req!("NDL_DirectMediaInit", unsafe extern "C" fn(*const c_char, Option<extern "C" fn(*const c_char)>) -> c_int),
                set_app_state: opt!("NDL_DirectMediaSetAppState", unsafe extern "C" fn(c_int) -> c_int),
                quit: req!("NDL_DirectMediaQuit", unsafe extern "C" fn() -> c_int),
                video_open: req!("NDL_DirectVideoOpen", unsafe extern "C" fn(*mut NdlVideoInfo) -> c_int),
                video_close: req!("NDL_DirectVideoClose", unsafe extern "C" fn() -> c_int),
                video_set_area: req!("NDL_DirectVideoSetArea", unsafe extern "C" fn(c_int, c_int, c_int, c_int) -> c_int),
                video_set_cb: req!("NDL_DirectVideoSetCallback", unsafe extern "C" fn(Option<extern "C" fn(c_ulonglong)>) -> c_int),
                video_play_cb: req!("NDL_DirectVideoPlayWithCallback", unsafe extern "C" fn(*const c_void, c_uint, c_ulonglong) -> c_int),
                video_flush: opt!("NDL_DirectVideoFlush", unsafe extern "C" fn() -> c_int),
                audio_open: req!("NDL_DirectAudioOpen", unsafe extern "C" fn(*mut NdlAudioInfo) -> c_int),
                audio_close: req!("NDL_DirectAudioClose", unsafe extern "C" fn() -> c_int),
                audio_play: req!("NDL_DirectAudioPlay", unsafe extern "C" fn(*mut c_void, c_uint) -> c_int),
                audio_pause: opt!("NDL_DirectAudioPause", unsafe extern "C" fn() -> c_int),
                audio_resume: opt!("NDL_DirectAudioResume", unsafe extern "C" fn() -> c_int),
                audio_flush: opt!("NDL_DirectAudioFlush", unsafe extern "C" fn() -> c_int),
            })
        }
    }
}

struct NdlSession { ffi: Option<Arc<NdlV1Ffi>>, video_open: bool, audio_open: bool, frame_seq: u64 }

impl NdlSession {
    fn open(ffi: Option<Arc<NdlV1Ffi>>, app_id: &str, width: u32, height: u32, area: (i32, i32, i32, i32), aac: Option<&AacConfig>) -> Self {
        RESOURCE_RELEASED.store(false, Ordering::Relaxed);
        let mut s = Self { ffi, video_open: false, audio_open: false, frame_seq: 0 };
        if let Some(ref f) = s.ffi {
            unsafe {
                let c_id = CString::new(app_id).unwrap_or_else(|_| CString::new("com.rusttube.app").unwrap());
                if (f.init)(c_id.as_ptr(), Some(ndl_resource_released)) == 0 {
                    if let Some(set_state) = f.set_app_state { let _ = set_state(0); }
                    let mut vinfo = NdlVideoInfo { width: width.max(320) as c_int, height: height.max(180) as c_int, source: 1 };
                    if (f.video_open)(&mut vinfo) == 0 {
                        s.video_open = true;
                        let _ = (f.video_set_cb)(Some(ndl_video_frame_cb));
                        let _ = (f.video_set_area)(area.0, area.1, area.2, area.3);
                    }
                    if let Some(ac) = aac {
                        let mut ainfo = NdlAudioInfo {
                            number_of_channel: ac.channels.max(2) as c_uint, bit_per_sample: 16,
                            no_delay_mode: -1, no_delay_upper_time: 0, no_delay_lower_time: 0,
                            channel: 0, source: 3, frequency: ndl_freq_enum(ac.sample_rate),
                        };
                        if (f.audio_open)(&mut ainfo) == 0 { s.audio_open = true; }
                    }
                }
            }
        }
        s
    }
    fn set_area(&self, x: i32, y: i32, w: i32, h: i32) {
        if !self.video_open { return; }
        if let Some(ref f) = self.ffi {
            unsafe { let _ = (f.video_set_area)(x as c_int, y as c_int, w as c_int, h as c_int); }
        }
    }
    fn flush_on_seek(&self) {
        if let Some(ref f) = self.ffi {
            unsafe {
                if self.video_open {
                    if let Some(vf) = f.video_flush { let _ = vf(); }
                }
                if self.audio_open {
                    if let Some(p) = f.audio_pause { let _ = p(); }
                    if let Some(af) = f.audio_flush { let _ = af(); }
                    if let Some(r) = f.audio_resume { let _ = r(); }
                }
            }
        }
    }
    fn feed_video(&mut self, annexb: &[u8]) {
        if annexb.is_empty() || !self.video_open || RESOURCE_RELEASED.load(Ordering::Relaxed) { return; }
        if let Some(ref f) = self.ffi {
            self.frame_seq += 1;
            for _ in 0..40 {
                if RESOURCE_RELEASED.load(Ordering::Relaxed) { break; }
                if unsafe { (f.video_play_cb)(annexb.as_ptr() as *const c_void, annexb.len() as c_uint, self.frame_seq) } == 0 { break; }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    fn feed_audio(&mut self, adts: &[u8], muted: bool) {
        if muted || adts.is_empty() || !self.audio_open || RESOURCE_RELEASED.load(Ordering::Relaxed) { return; }
        if let Some(ref f) = self.ffi {
            for _ in 0..25 {
                if RESOURCE_RELEASED.load(Ordering::Relaxed) { break; }
                if unsafe { (f.audio_play)(adts.as_ptr() as *mut c_void, adts.len() as c_uint) } == 0 { break; }
                std::thread::sleep(Duration::from_millis(4));
            }
        }
    }
    fn set_audio_paused(&self, paused: bool) {
        if !self.audio_open { return; }
        if let Some(ref f) = self.ffi {
            unsafe {
                if paused { if let Some(p) = f.audio_pause { let _ = p(); } }
                else if let Some(r) = f.audio_resume { let _ = r(); }
            }
        }
    }
}

impl Drop for NdlSession {
    fn drop(&mut self) {
        if let Some(ref f) = self.ffi {
            unsafe {
                if self.video_open { let _ = (f.video_close)(); }
                if self.audio_open { let _ = (f.audio_close)(); }
                let _ = (f.quit)();
            }
        }
    }
}

struct SharedState {
    position_ms: AtomicU64, buffered_ms: AtomicU64, state: AtomicU32, paused: AtomicBool,
    muted: AtomicBool, speed_x100: AtomicU32, stop_flag: AtomicBool, seek_target_ms: AtomicI64,
    last_error: Mutex<Option<String>>,
    video_area: Mutex<(i32, i32, i32, i32)>,
    area_dirty: AtomicBool,
}

impl SharedState {
    fn new(area: (i32, i32, i32, i32)) -> Self {
        Self {
            position_ms: AtomicU64::new(0), buffered_ms: AtomicU64::new(0), state: AtomicU32::new(0),
            paused: AtomicBool::new(false), muted: AtomicBool::new(false), speed_x100: AtomicU32::new(100),
            stop_flag: AtomicBool::new(false), seek_target_ms: AtomicI64::new(-1), last_error: Mutex::new(None),
            video_area: Mutex::new(area), area_dirty: AtomicBool::new(false),
        }
    }
    fn set_state(&self, s: PlaybackState) {
        let code = match s { PlaybackState::Idle => 0, PlaybackState::Buffering => 1, PlaybackState::Playing => 2, PlaybackState::Paused => 3, PlaybackState::Ended => 4, PlaybackState::Error => 5 };
        self.state.store(code, Ordering::Relaxed);
    }
    fn get_state(&self) -> PlaybackState {
        match self.state.load(Ordering::Relaxed) { 1 => PlaybackState::Buffering, 2 => PlaybackState::Playing, 3 => PlaybackState::Paused, 4 => PlaybackState::Ended, 5 => PlaybackState::Error, _ => PlaybackState::Idle }
    }
    fn get_area(&self) -> (i32, i32, i32, i32) { self.video_area.lock().map(|g| *g).unwrap_or((0, 0, 1920, 1080)) }
    fn set_error(&self, msg: String) {
        if let Ok(mut g) = self.last_error.lock() { *g = Some(msg); }
        self.set_state(PlaybackState::Error);
    }
}

pub struct NdlMediaBackend {
    http: Arc<dyn HttpClient>, ffi: Option<Arc<NdlV1Ffi>>, app_id: String,
    shared: Arc<SharedState>, worker: Option<JoinHandle<()>>,
    desired_area: (i32, i32, i32, i32),
    playback_profile: PlaybackProfile,
}

impl NdlMediaBackend {
    pub fn new(http: Arc<dyn HttpClient>) -> Self {
        let app_id = std::env::var("APPID").or_else(|_| std::env::var("WEBOS_APP_ID")).unwrap_or_else(|_| "com.rusttube.app".into());
        let desired_area = (0, 0, 1920, 1080);
        Self { http, ffi: NdlV1Ffi::try_load().map(Arc::new), app_id, shared: Arc::new(SharedState::new(desired_area)), worker: None, desired_area, playback_profile: PlaybackProfile::default() }
    }
    pub fn has_hardware_ndl(&self) -> bool { self.ffi.is_some() }
}

impl MediaBackend for NdlMediaBackend {
    fn name(&self) -> &'static str { if self.ffi.is_some() { "NDL DirectMedia v1 (HW H.264/AAC)" } else { "RustTube Stream Demuxer (Host)" } }
    fn open_playback(&mut self, info: &PlaybackInfo, max_height: u32) -> Result<()> {
        self.open_playback_with_audio(info, max_height, None)
    }
    fn open_playback_with_audio(&mut self, info: &PlaybackInfo, max_height: u32, audio_idx: Option<usize>) -> Result<()> {
        let _ = self.stop();
        let mut prof = self.playback_profile;
        prof.max_height = max_height;
        let selected = select_streams_with_profile(info, prof, audio_idx);
        if selected.video.is_none() && selected.hls_live_url.is_none() { return Err(Error::Media("No playable H.264 or HLS stream found".into())); }
        self.shared = Arc::new(SharedState::new(self.desired_area));
        self.shared.set_state(PlaybackState::Buffering);
        let (shared, http, ffi, app_id) = (self.shared.clone(), self.http.clone(), self.ffi.clone(), self.app_id.clone());
        self.worker = Some(std::thread::spawn(move || {
            if let Some(hls_url) = selected.hls_live_url { run_hls_loop(&http, ffi, &app_id, &hls_url, max_height, &shared); }
            else if let Some(vstream) = selected.video { run_mp4_loop(&http, ffi, &app_id, &vstream, selected.audio.as_ref(), &shared); }
        }));
        Ok(())
    }
    fn set_playback_profile(&mut self, profile: PlaybackProfile) { self.playback_profile = profile; }
    fn set_video_area(&mut self, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
        self.desired_area = (x, y, w, h);
        if let Ok(mut g) = self.shared.video_area.lock() {
            *g = (x, y, w, h);
        }
        self.shared.area_dirty.store(true, Ordering::Relaxed);
        Ok(())
    }
    fn play(&mut self) -> Result<()> { self.shared.paused.store(false, Ordering::Relaxed); if self.shared.get_state() == PlaybackState::Paused { self.shared.set_state(PlaybackState::Playing); } Ok(()) }
    fn pause(&mut self) -> Result<()> { self.shared.paused.store(true, Ordering::Relaxed); self.shared.set_state(PlaybackState::Paused); Ok(()) }
    fn seek_secs(&mut self, position_secs: f64) -> Result<()> {
        let ms = (position_secs.max(0.0) * 1000.0) as i64;
        self.shared.seek_target_ms.store(ms, Ordering::Relaxed);
        self.shared.position_ms.store(ms as u64, Ordering::Relaxed);
        Ok(())
    }
    fn set_speed(&mut self, speed: f32) -> Result<()> { self.shared.speed_x100.store((speed.clamp(0.25, 2.0) * 100.0) as u32, Ordering::Relaxed); Ok(()) }
    fn set_muted(&mut self, muted: bool) -> Result<()> { self.shared.muted.store(muted, Ordering::Relaxed); Ok(()) }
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

impl Drop for NdlMediaBackend { fn drop(&mut self) { let _ = self.stop(); } }

fn check_area_and_pause(shared: &SharedState, session: &NdlSession) -> bool {
    if shared.area_dirty.swap(false, Ordering::Relaxed) {
        let (x, y, w, h) = shared.get_area();
        session.set_area(x, y, w, h);
    }
    if RESOURCE_RELEASED.load(Ordering::Relaxed) {
        shared.paused.store(true, Ordering::Relaxed);
    }
    if !shared.paused.load(Ordering::Relaxed) { return false; }
    session.set_audio_paused(true);
    shared.set_state(PlaybackState::Paused);
    while shared.paused.load(Ordering::Relaxed) && !shared.stop_flag.load(Ordering::Relaxed) {
        if shared.seek_target_ms.load(Ordering::Relaxed) >= 0 { break; }
        std::thread::sleep(Duration::from_millis(25));
    }
    session.set_audio_paused(false);
    if !shared.stop_flag.load(Ordering::Relaxed) && !shared.paused.load(Ordering::Relaxed) { shared.set_state(PlaybackState::Playing); }
    true
}

fn fetch_range_with_retry(http: &Arc<dyn HttpClient>, url: &str, start: u64, end: u64, timeout_ms: u64) -> Option<Vec<u8>> {
    for attempt in 0..2 {
        if let Ok(r) = http.execute(&HttpRequest::get_range(url, start, end).with_timeout_ms(timeout_ms)) {
            if r.status == 200 || r.status == 206 {
                return Some(r.body);
            }
        }
        if attempt == 0 {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    None
}

fn run_mp4_loop(
    http: &Arc<dyn HttpClient>,
    ffi: Option<Arc<NdlV1Ffi>>,
    app_id: &str,
    vstream: &VideoStream,
    astream: Option<&AudioStream>,
    shared: &SharedState,
) {
    // Download MP4 init header (moov + sidx), expanding to 1 MB if needed for long videos
    let mut v_hdr_resp = match http.execute(&HttpRequest::get_range(&vstream.url, 0, 524_287).with_timeout_ms(12_000)) {
        Ok(r) if r.status == 200 || r.status == 206 => r.body,
        Ok(r) => { shared.set_error(format!("HTTP {} при загрузке видеопотока", r.status)); return; }
        Err(e) => { shared.set_error(format!("Ошибка сети: {}", e)); return; }
    };
    let mut v_init = parse_init(&v_hdr_resp);
    if (v_init.video.is_none() || (v_init.is_fragmented && v_init.segments.is_empty())) && v_hdr_resp.len() >= 524_288 {
        if let Ok(r2) = http.execute(&HttpRequest::get_range(&vstream.url, 524_288, 1_048_575).with_timeout_ms(12_000)) {
            if r2.status == 206 || r2.status == 200 {
                v_hdr_resp.extend_from_slice(&r2.body);
                v_init = parse_init(&v_hdr_resp);
            }
        }
    }

    // Download audio init header (256 KB, expanding to 1 MB if needed for long videos)
    let a_init: Option<Mp4Init> = astream.and_then(|a| {
        let mut a_hdr = http
            .execute(&HttpRequest::get_range(&a.url, 0, 262_143).with_timeout_ms(12_000))
            .ok()
            .filter(|r| r.status == 200 || r.status == 206)?
            .body;
        let mut parsed = parse_init(&a_hdr);
        if (parsed.audio.is_none() || parsed.segments.is_empty()) && a_hdr.len() >= 262_144 {
            if let Ok(r2) = http.execute(&HttpRequest::get_range(&a.url, 262_144, 1_048_575).with_timeout_ms(12_000)) {
                if r2.status == 206 || r2.status == 200 {
                    a_hdr.extend_from_slice(&r2.body);
                    parsed = parse_init(&a_hdr);
                }
            }
        }
        Some(parsed)
    });

    let avc_cfg: AvcConfig = match v_init.video.as_ref().and_then(|t| t.avc.clone()) {
        Some(c) => c,
        None => { shared.set_error("Видеопоток не содержит H.264 (avcC)".into()); return; }
    };
    let aac_cfg: Option<AacConfig> = a_init.as_ref()
        .and_then(|ai| ai.audio.as_ref().and_then(|t| t.aac.clone()))
        .or_else(|| v_init.audio.as_ref().and_then(|t| t.aac.clone()));

    let has_hw = ffi.is_some();
    let mut session = NdlSession::open(
        ffi,
        app_id,
        if avc_cfg.width > 0 { avc_cfg.width } else { vstream.width },
        if avc_cfg.height > 0 { avc_cfg.height } else { vstream.height },
        shared.get_area(),
        aac_cfg.as_ref(),
    );
    if has_hw && !session.video_open {
        shared.set_error("Не удалось открыть аппаратный видеодекодер webOS (NDL)".into());
        return;
    }

    if v_init.is_fragmented && !v_init.segments.is_empty() {
        run_fmp4_segments(http, &mut session, vstream, &v_init, &avc_cfg, astream, a_init.as_ref(), aac_cfg.as_ref(), shared);
    } else {
        run_progressive_mp4(http, &mut session, vstream, &v_init, &avc_cfg, aac_cfg.as_ref(), shared);
    }
    if !shared.stop_flag.load(Ordering::Relaxed) && shared.get_state() != PlaybackState::Error {
        shared.set_state(PlaybackState::Ended);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_fmp4_segments(
    http: &Arc<dyn HttpClient>,
    session: &mut NdlSession,
    vstream: &VideoStream,
    v_init: &Mp4Init,
    avc_cfg: &AvcConfig,
    astream: Option<&AudioStream>,
    a_init: Option<&Mp4Init>,
    aac_cfg: Option<&AacConfig>,
    shared: &SharedState,
) {
    let v_track = match v_init.video.as_ref() { Some(t) => t, None => return };
    let mut seg_idx = 0usize;
    let mut a_seg_cursor = 0usize;
    let mut last_audio_dts = -1.0f64;
    let mut consecutive_failures = 0u32;
    let mut wall_anchor = Instant::now();
    let mut pts_anchor = 0.0f64;
    let mut anchor_set = false;

    while seg_idx < v_init.segments.len() && !shared.stop_flag.load(Ordering::Relaxed) {
        let seek_ms = shared.seek_target_ms.swap(-1, Ordering::Relaxed);
        if seek_ms >= 0 {
            let target_s = seek_ms as f64 / 1000.0;
            seg_idx = v_init.segments.iter().rposition(|s| s.start_secs <= target_s).unwrap_or(0);
            if let Some(ai) = a_init {
                a_seg_cursor = ai.segments.iter().rposition(|s| s.start_secs <= target_s).unwrap_or(0);
            }
            last_audio_dts = v_init.segments[seg_idx].start_secs - 0.001;
            session.flush_on_seek();
            anchor_set = false;
        }
        let vseg = &v_init.segments[seg_idx];
        let v_bytes = match fetch_range_with_retry(
            http,
            &vstream.url,
            vseg.byte_offset,
            vseg.byte_offset + vseg.byte_size.saturating_sub(1),
            15_000,
        ) {
            Some(b) => {
                consecutive_failures = 0;
                b
            }
            None => {
                consecutive_failures += 1;
                if consecutive_failures >= 5 {
                    shared.set_error("Превышено число ошибок загрузки видеосегментов".into());
                    return;
                }
                seg_idx += 1;
                continue;
            }
        };
        let v_samples = parse_fragment(&v_bytes, v_track);
        let seg_end_secs = vseg.start_secs + vseg.duration_secs;

        // Fetch matching audio segment(s) using monotonic cursor + deduplicating by `last_audio_dts`
        let mut a_frames: Vec<(f64, Vec<u8>)> = Vec::new();
        if let (Some(ast), Some(ai), Some(acfg)) = (astream, a_init, aac_cfg) {
            if let Some(atrack) = ai.audio.as_ref() {
                while a_seg_cursor < ai.segments.len()
                    && ai.segments[a_seg_cursor].start_secs + ai.segments[a_seg_cursor].duration_secs <= vseg.start_secs
                {
                    a_seg_cursor += 1;
                }
                let mut scan = a_seg_cursor;
                while scan < ai.segments.len() && ai.segments[scan].start_secs < seg_end_secs {
                    let aseg = &ai.segments[scan];
                    if let Some(body) = fetch_range_with_retry(
                        http,
                        &ast.url,
                        aseg.byte_offset,
                        aseg.byte_offset + aseg.byte_size.saturating_sub(1),
                        12_000,
                    ) {
                        for s in parse_fragment(&body, atrack) {
                            if s.dts_secs <= last_audio_dts || s.dts_secs >= seg_end_secs {
                                continue;
                            }
                            let off = s.offset as usize;
                            let end = off + s.size as usize;
                            if end <= body.len() {
                                a_frames.push((s.dts_secs, wrap_adts(acfg, &body[off..end])));
                            }
                        }
                    }
                    scan += 1;
                }
            }
        }
        a_frames.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut a_idx = 0usize;

        shared.buffered_ms.store((seg_end_secs * 1000.0) as u64, Ordering::Relaxed);
        if !shared.paused.load(Ordering::Relaxed) {
            shared.set_state(PlaybackState::Playing);
        }

        for s in &v_samples {
            if shared.stop_flag.load(Ordering::Relaxed) || shared.seek_target_ms.load(Ordering::Relaxed) >= 0 { break; }
            if check_area_and_pause(shared, session) { anchor_set = false; }
            if !anchor_set {
                wall_anchor = Instant::now();
                pts_anchor = s.dts_secs;
                anchor_set = true;
            }
            let muted = shared.muted.load(Ordering::Relaxed);
            while a_idx < a_frames.len() && a_frames[a_idx].0 <= s.dts_secs + 0.04 {
                session.feed_audio(&a_frames[a_idx].1, muted);
                last_audio_dts = a_frames[a_idx].0;
                a_idx += 1;
            }
            let off = s.offset as usize;
            let end = off + s.size as usize;
            if end <= v_bytes.len() {
                let annexb = avcc_to_annexb(avc_cfg, &v_bytes[off..end], s.is_keyframe);
                let speed = (shared.speed_x100.load(Ordering::Relaxed).max(25) as f64) / 100.0;
                let target_elapsed = (s.dts_secs - pts_anchor).max(0.0) / speed;
                let cur_elapsed = wall_anchor.elapsed().as_secs_f64();
                if target_elapsed > cur_elapsed + 0.002 {
                    std::thread::sleep(Duration::from_secs_f64((target_elapsed - cur_elapsed).min(0.25)));
                }
                session.feed_video(&annexb);
                shared.position_ms.store((s.pts_secs.max(0.0) * 1000.0) as u64, Ordering::Relaxed);
            }
        }
        seg_idx += 1;
    }
}

fn run_progressive_mp4(
    http: &Arc<dyn HttpClient>,
    session: &mut NdlSession,
    vstream: &VideoStream,
    v_init: &Mp4Init,
    avc_cfg: &AvcConfig,
    aac_cfg: Option<&AacConfig>,
    shared: &SharedState,
) {
    let mut all_samples = Vec::new();
    if let Some(ref v) = v_init.video { all_samples.extend(v.samples.iter().cloned()); }
    if let Some(ref a) = v_init.audio { all_samples.extend(a.samples.iter().cloned()); }
    all_samples.sort_by(|a, b| a.dts_secs.partial_cmp(&b.dts_secs).unwrap_or(std::cmp::Ordering::Equal));
    if all_samples.is_empty() {
        shared.set_error("MP4-поток не содержит сэмплов".into());
        return;
    }

    let mut idx = 0usize;
    let mut chunk_start = 0u64;
    let mut chunk_buf: Vec<u8> = Vec::new();
    let mut consecutive_failures = 0u32;
    let mut wall_anchor = Instant::now();
    let mut pts_anchor = 0.0f64;
    let mut anchor_set = false;

    while idx < all_samples.len() && !shared.stop_flag.load(Ordering::Relaxed) {
        let seek_ms = shared.seek_target_ms.swap(-1, Ordering::Relaxed);
        if seek_ms >= 0 {
            let target_s = seek_ms as f64 / 1000.0;
            idx = all_samples.iter().rposition(|s| s.is_video && s.is_keyframe && s.dts_secs <= target_s).unwrap_or(0);
            session.flush_on_seek();
            anchor_set = false;
        }
        if check_area_and_pause(shared, session) { anchor_set = false; }

        let s = &all_samples[idx];
        let s_end = s.offset + s.size as u64;
        if s.offset < chunk_start || s_end > chunk_start + chunk_buf.len() as u64 {
            let fetch_end = s.offset + 524_287;
            match fetch_range_with_retry(http, &vstream.url, s.offset, fetch_end, 15_000) {
                Some(body) => {
                    consecutive_failures = 0;
                    chunk_start = s.offset;
                    chunk_buf = body;
                    if !shared.paused.load(Ordering::Relaxed) { shared.set_state(PlaybackState::Playing); }
                }
                None => {
                    consecutive_failures += 1;
                    if consecutive_failures >= 5 {
                        shared.set_error("Превышено число ошибок загрузки MP4-потока".into());
                        return;
                    }
                    idx += 1;
                    continue;
                }
            }
        }
        let rel = (s.offset - chunk_start) as usize;
        let rel_end = rel + s.size as usize;
        if rel_end <= chunk_buf.len() {
            if !anchor_set {
                wall_anchor = Instant::now();
                pts_anchor = s.dts_secs;
                anchor_set = true;
            }
            let speed = (shared.speed_x100.load(Ordering::Relaxed).max(25) as f64) / 100.0;
            let target_elapsed = (s.dts_secs - pts_anchor).max(0.0) / speed;
            let cur_elapsed = wall_anchor.elapsed().as_secs_f64();
            if target_elapsed > cur_elapsed + 0.002 {
                std::thread::sleep(Duration::from_secs_f64((target_elapsed - cur_elapsed).min(0.25)));
            }
            if s.is_video {
                let annexb = avcc_to_annexb(avc_cfg, &chunk_buf[rel..rel_end], s.is_keyframe);
                session.feed_video(&annexb);
                shared.position_ms.store((s.pts_secs.max(0.0) * 1000.0) as u64, Ordering::Relaxed);
                shared.buffered_ms.store(((s.pts_secs + 12.0) * 1000.0) as u64, Ordering::Relaxed);
            } else if let Some(acfg) = aac_cfg {
                let adts = wrap_adts(acfg, &chunk_buf[rel..rel_end]);
                session.feed_audio(&adts, shared.muted.load(Ordering::Relaxed));
            }
        }
        idx += 1;
    }
}

fn run_hls_loop(
    http: &Arc<dyn HttpClient>,
    ffi: Option<Arc<NdlV1Ffi>>,
    app_id: &str,
    hls_url: &str,
    max_height: u32,
    shared: &SharedState,
) {
    let master_txt = match http.execute(&HttpRequest::get(hls_url).with_timeout_ms(10_000)).and_then(|r| r.text()) {
        Ok(t) => t,
        Err(e) => { shared.set_error(format!("Ошибка HLS: {}", e)); return; }
    };
    let variants = parse_master_playlist(hls_url, &master_txt);
    let (media_url, vw, vh) = if let Some(v) = select_best_variant(&variants, max_height) {
        (v.url.clone(), v.width.max(1280), v.height.max(720))
    } else {
        (hls_url.to_string(), 1280, 720)
    };
    let default_aac = AacConfig { object_type: 2, sample_rate_index: 3, sample_rate: 48000, channels: 2 };
    let has_hw = ffi.is_some();
    let mut session = NdlSession::open(ffi, app_id, vw, vh, shared.get_area(), Some(&default_aac));
    if has_hw && !session.video_open {
        shared.set_error("Не удалось открыть аппаратный видеодекодер webOS (NDL)".into());
        return;
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut seen_order: VecDeque<String> = VecDeque::new();
    let mut elapsed_secs = 0.0f64;

    while !shared.stop_flag.load(Ordering::Relaxed) {
        check_area_and_pause(shared, &session);
        let media_txt = match http.execute(&HttpRequest::get(&media_url).with_timeout_ms(10_000)).and_then(|r| r.text()) {
            Ok(t) => t,
            Err(_) => { std::thread::sleep(Duration::from_secs(1)); continue; }
        };
        let segs = parse_media_playlist(&media_url, &media_txt);
        let mut played_any = false;
        for seg in segs {
            if shared.stop_flag.load(Ordering::Relaxed) { break; }
            if !seen.insert(seg.url.clone()) { continue; }
            seen_order.push_back(seg.url.clone());
            while seen_order.len() > 256 {
                if let Some(old) = seen_order.pop_front() {
                    seen.remove(&old);
                }
            }
            played_any = true;
            if let Ok(r) = http.execute(&HttpRequest::get(&seg.url).with_timeout_ms(10_000)) {
                if r.status == 200 {
                    if !shared.paused.load(Ordering::Relaxed) { shared.set_state(PlaybackState::Playing); }
                    let packets = demux_mpegts(&r.body);
                    let muted = shared.muted.load(Ordering::Relaxed);
                    for p in packets {
                        if shared.stop_flag.load(Ordering::Relaxed) { break; }
                        if p.is_video { session.feed_video(&p.data); } else { session.feed_audio(&p.data, muted); }
                    }
                    elapsed_secs += seg.duration_secs;
                    shared.position_ms.store((elapsed_secs * 1000.0) as u64, Ordering::Relaxed);
                    shared.buffered_ms.store(((elapsed_secs + seg.duration_secs) * 1000.0) as u64, Ordering::Relaxed);
                }
            }
        }
        if !played_any {
            std::thread::sleep(Duration::from_millis(800));
        }
    }
}
