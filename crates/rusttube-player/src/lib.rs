//! `rusttube-player`: Modular playback engine, LG webOS 3.5 stream selector, and NDL DirectMedia backend.

use rusttube_core::error::Result;
use rusttube_core::models::{AudioStream, PlaybackInfo, Playlist, VideoStream};

pub mod selector {
    use super::*;
    #[derive(Debug, Clone)]
    pub struct SelectedStreams { pub video: Option<VideoStream>, pub audio: Option<AudioStream>, pub hls_live_url: Option<String> }

    pub fn select_streams(info: &PlaybackInfo, max_height: u32, prefer_avc_hw: bool) -> SelectedStreams {
        if info.is_live {
            if let Some(hls) = info.live_info.as_ref().and_then(|l| l.hls_manifest_url.clone()) {
                return SelectedStreams { video: None, audio: None, hls_live_url: Some(hls) };
            }
        }
        let video = info.video_streams.iter().filter(|s| s.height <= max_height || max_height == 0)
            .max_by_key(|s| (s.height as u64) * 10_000_000 + if prefer_avc_hw && s.codec.starts_with("avc1") { 1_000_000 } else { 0 } + (s.fps as u64) * 1000)
            .cloned().or_else(|| info.video_streams.first().cloned());
        let audio = info.audio_streams.iter()
            .max_by_key(|a| if a.is_default { 10_000_000 } else { 0 } + a.bitrate)
            .cloned();
        SelectedStreams { video, audio, hls_live_url: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState { Idle, Buffering, Playing, Paused, Ended, Error }

pub trait MediaBackend: Send {
    fn name(&self) -> &'static str;
    fn open(&mut self, video_url: &str, audio_url: Option<&str>) -> Result<()>;
    fn play(&mut self) -> Result<()>;
    fn pause(&mut self) -> Result<()>;
    fn seek_secs(&mut self, position_secs: f64) -> Result<()>;
    fn set_speed(&mut self, speed: f32) -> Result<()>;
    fn set_muted(&mut self, muted: bool) -> Result<()>;
    fn position_secs(&self) -> f64;
    fn stop(&mut self) -> Result<()>;
}

#[derive(Default)]
pub struct HeadlessMediaBackend { pub playing: bool, pub position: f64, pub speed: f32, pub muted: bool }

impl HeadlessMediaBackend { pub fn new() -> Self { Self { speed: 1.0, ..Self::default() } } }

impl MediaBackend for HeadlessMediaBackend {
    fn name(&self) -> &'static str { "headless-mock" }
    fn open(&mut self, _: &str, _: Option<&str>) -> Result<()> { self.position = 0.0; self.playing = true; Ok(()) }
    fn play(&mut self) -> Result<()> { self.playing = true; Ok(()) }
    fn pause(&mut self) -> Result<()> { self.playing = false; Ok(()) }
    fn seek_secs(&mut self, pos: f64) -> Result<()> { self.position = pos.max(0.0); Ok(()) }
    fn set_speed(&mut self, s: f32) -> Result<()> { self.speed = s.clamp(0.25, 2.0); Ok(()) }
    fn set_muted(&mut self, m: bool) -> Result<()> { self.muted = m; Ok(()) }
    fn position_secs(&self) -> f64 { self.position }
    fn stop(&mut self) -> Result<()> { self.playing = false; self.position = 0.0; Ok(()) }
}

pub struct PlayerController {
    backend: Box<dyn MediaBackend>,
    pub state: PlaybackState,
    pub current: Option<PlaybackInfo>,
    pub queue: Option<Playlist>,
    pub speed: f32,
}

impl PlayerController {
    pub fn new(backend: Box<dyn MediaBackend>) -> Self {
        Self { backend, state: PlaybackState::Idle, current: None, queue: None, speed: 1.0 }
    }
    pub fn seek_absolute(&mut self, pos: f64) -> Result<()> { self.backend.seek_secs(pos) }
    pub fn position_secs(&self) -> f64 { self.backend.position_secs() }
}
