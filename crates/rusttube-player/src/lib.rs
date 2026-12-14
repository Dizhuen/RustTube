//! `rusttube-player`: Modular playback engine, LG webOS 3.5 stream selector,
//! pure-Rust MP4/fMP4 & HLS/MPEG-TS demuxers, and pluggable MediaBackend trait.

pub mod hls;
pub mod mp4;

use rusttube_core::error::Result;
use rusttube_core::models::{AudioStream, PlaybackInfo, Playlist, VideoStream};

pub mod selector {
    use super::*;

    #[derive(Debug, Clone)]
    pub struct SelectedStreams {
        pub video: Option<VideoStream>,
        pub audio: Option<AudioStream>,
        pub hls_live_url: Option<String>,
    }

    pub fn select_streams(info: &PlaybackInfo, max_height: u32, prefer_avc_hw: bool) -> SelectedStreams {
        select_streams_with_audio(info, max_height, prefer_avc_hw, None)
    }

    pub fn select_streams_with_audio(
        info: &PlaybackInfo,
        max_height: u32,
        prefer_avc_hw: bool,
        audio_stream_index: Option<usize>,
    ) -> SelectedStreams {
        if info.is_live {
            if let Some(hls) = info.live_info.as_ref().and_then(|l| l.hls_manifest_url.clone()) {
                return SelectedStreams { video: None, audio: None, hls_live_url: Some(hls) };
            }
        }
        // On webOS 3.5 (NDL v1), strictly prefer hardware-decodable H.264 (avc1) up to max_height
        let avc_only: Vec<&VideoStream> = info.video_streams.iter()
            .filter(|s| s.codec.starts_with("avc1") || s.mime_type.contains("avc1") || s.itag == 18 || s.itag == 22 || s.itag == 136 || s.itag == 137)
            .collect();
        let pool: Vec<&VideoStream> = if prefer_avc_hw && !avc_only.is_empty() {
            avc_only
        } else {
            info.video_streams.iter().collect()
        };

        let video = pool.iter()
            .filter(|s| max_height == 0 || s.height == 0 || s.height <= max_height)
            .max_by_key(|s| (s.height as u64) * 10_000_000 + (s.fps as u64) * 10_000 + s.bitrate / 1000)
            .copied()
            .cloned()
            .or_else(|| pool.first().copied().cloned())
            .or_else(|| info.video_streams.first().cloned());

        let audio = if let Some(idx) = audio_stream_index {
            info.audio_streams.get(idx).cloned()
        } else if video.as_ref().map(|v| v.has_audio).unwrap_or(false) {
            None
        } else {
            let aac_only: Vec<&AudioStream> = info.audio_streams.iter()
                .filter(|a| a.codec.starts_with("mp4a") || a.mime_type.contains("mp4a") || a.itag == 140 || a.itag == 139)
                .collect();
            let apool = if !aac_only.is_empty() { aac_only } else { info.audio_streams.iter().collect() };
            apool.into_iter()
                .max_by_key(|a| (if a.is_default { 10_000_000 } else { 0 }) + a.bitrate)
                .cloned()
        };

        // Fallback to HLS manifest if no MP4/H.264 streams exist
        let hls_live_url = if video.is_none() {
            info.live_info.as_ref().and_then(|l| l.hls_manifest_url.clone())
        } else {
            None
        };
        SelectedStreams { video, audio, hls_live_url }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState { Idle, Buffering, Playing, Paused, Ended, Error }

pub trait MediaBackend: Send {
    fn name(&self) -> &'static str;
    fn open_playback(&mut self, info: &PlaybackInfo, max_height: u32) -> Result<()>;
    fn open_playback_with_audio(&mut self, info: &PlaybackInfo, max_height: u32, _audio_idx: Option<usize>) -> Result<()> {
        self.open_playback(info, max_height)
    }
    fn set_video_area(&mut self, _x: i32, _y: i32, _w: i32, _h: i32) -> Result<()> { Ok(()) }
    fn set_stream_user_agent(&mut self, _ua: &str) {}
    fn play(&mut self) -> Result<()>;
    fn pause(&mut self) -> Result<()>;
    fn seek_secs(&mut self, position_secs: f64) -> Result<()>;
    fn set_speed(&mut self, speed: f32) -> Result<()>;
    fn set_muted(&mut self, muted: bool) -> Result<()>;
    fn position_secs(&self) -> f64;
    fn buffered_secs(&self) -> f64;
    fn state(&self) -> PlaybackState;
    fn last_error(&self) -> Option<String>;
    fn stop(&mut self) -> Result<()>;
}

#[derive(Default)]
pub struct HeadlessMediaBackend {
    pub playing: bool,
    pub position: f64,
    pub speed: f32,
    pub muted: bool,
    pub state: Option<PlaybackState>,
}

impl HeadlessMediaBackend {
    pub fn new() -> Self { Self { speed: 1.0, state: Some(PlaybackState::Idle), ..Self::default() } }
}

impl MediaBackend for HeadlessMediaBackend {
    fn name(&self) -> &'static str { "headless-test" }
    fn open_playback(&mut self, _: &PlaybackInfo, _: u32) -> Result<()> {
        self.position = 0.0; self.playing = true; self.state = Some(PlaybackState::Playing); Ok(())
    }
    fn play(&mut self) -> Result<()> { self.playing = true; self.state = Some(PlaybackState::Playing); Ok(()) }
    fn pause(&mut self) -> Result<()> { self.playing = false; self.state = Some(PlaybackState::Paused); Ok(()) }
    fn seek_secs(&mut self, pos: f64) -> Result<()> { self.position = pos.max(0.0); Ok(()) }
    fn set_speed(&mut self, s: f32) -> Result<()> { self.speed = s.clamp(0.25, 2.0); Ok(()) }
    fn set_muted(&mut self, m: bool) -> Result<()> { self.muted = m; Ok(()) }
    fn position_secs(&self) -> f64 { self.position }
    fn buffered_secs(&self) -> f64 { self.position + 30.0 }
    fn state(&self) -> PlaybackState { self.state.unwrap_or(PlaybackState::Idle) }
    fn last_error(&self) -> Option<String> { None }
    fn stop(&mut self) -> Result<()> { self.playing = false; self.position = 0.0; self.state = Some(PlaybackState::Idle); Ok(()) }
}

pub struct PlayerController {
    backend: Box<dyn MediaBackend>,
    pub current: Option<PlaybackInfo>,
    pub queue: Option<Playlist>,
    pub speed: f32,
    pub muted: bool,
}

impl PlayerController {
    pub fn new(backend: Box<dyn MediaBackend>) -> Self {
        Self { backend, current: None, queue: None, speed: 1.0, muted: false }
    }
    pub fn backend_name(&self) -> &'static str { self.backend.name() }
    pub fn open_playback(&mut self, info: PlaybackInfo, max_height: u32) -> Result<()> {
        self.open_playback_with_audio(info, max_height, None)
    }
    pub fn open_playback_with_audio(&mut self, info: PlaybackInfo, max_height: u32, audio_idx: Option<usize>) -> Result<()> {
        self.speed = 1.0;
        self.backend.set_stream_user_agent(&info.stream_user_agent);
        let res = self.backend.open_playback_with_audio(&info, max_height, audio_idx);
        self.current = Some(info);
        res
    }
    pub fn set_video_area(&mut self, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
        self.backend.set_video_area(x, y, w, h)
    }
    pub fn toggle_play_pause(&mut self) -> Result<()> {
        if self.state() == PlaybackState::Paused { self.backend.play() } else { self.backend.pause() }
    }
    pub fn play(&mut self) -> Result<()> { self.backend.play() }
    pub fn pause(&mut self) -> Result<()> { self.backend.pause() }
    pub fn seek_absolute(&mut self, pos: f64) -> Result<()> { self.backend.seek_secs(pos.max(0.0)) }
    pub fn seek_relative(&mut self, delta: f64) -> Result<()> {
        let target = (self.position_secs() + delta).max(0.0);
        self.backend.seek_secs(target)
    }
    pub fn set_speed(&mut self, s: f32) -> Result<()> { self.speed = s.clamp(0.25, 2.0); self.backend.set_speed(self.speed) }
    pub fn set_muted(&mut self, m: bool) -> Result<()> { self.muted = m; self.backend.set_muted(m) }
    pub fn stop(&mut self) -> Result<()> { self.backend.stop() }
    pub fn position_secs(&self) -> f64 { self.backend.position_secs() }
    pub fn buffered_secs(&self) -> f64 { self.backend.buffered_secs() }
    pub fn state(&self) -> PlaybackState { self.backend.state() }
    pub fn is_paused(&self) -> bool { self.backend.state() == PlaybackState::Paused }
    pub fn last_error(&self) -> Option<String> { self.backend.last_error() }
}
