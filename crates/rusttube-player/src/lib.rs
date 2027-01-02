//! `rusttube-player`: Modular playback engine, LG webOS 3.5 stream selector,
//! pure-Rust MP4/fMP4 & HLS/MPEG-TS demuxers, and pluggable MediaBackend trait.

pub mod hls;
pub mod mp4;

use rusttube_core::config::{PlaybackProfile, PreferredCodec};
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

    pub fn is_compatible_aac_audio(a: &AudioStream) -> bool {
        a.codec.starts_with("mp4a")
            || a.mime_type.contains("mp4a")
            || matches!(a.itag, 139..=141)
    }

    pub fn compatible_audio_indices(info: &PlaybackInfo) -> Vec<usize> {
        let aac: Vec<usize> = info
            .audio_streams
            .iter()
            .enumerate()
            .filter(|(_, a)| is_compatible_aac_audio(a))
            .map(|(i, _)| i)
            .collect();
        if !aac.is_empty() {
            aac
        } else {
            (0..info.audio_streams.len()).collect()
        }
    }

    pub fn default_audio_index(info: &PlaybackInfo) -> Option<usize> {
        compatible_audio_indices(info)
            .into_iter()
            .max_by_key(|&i| {
                let a = &info.audio_streams[i];
                (if a.is_default { 10_000_000 } else { 0 }) + a.bitrate
            })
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
        let profile = PlaybackProfile {
            max_height,
            max_fps: 60,
            preferred_codec: if prefer_avc_hw { PreferredCodec::Auto } else { PreferredCodec::Vp9 },
        };
        select_streams_with_profile(info, profile, audio_stream_index)
    }

    pub fn select_streams_with_profile(
        info: &PlaybackInfo,
        profile: PlaybackProfile,
        audio_stream_index: Option<usize>,
    ) -> SelectedStreams {
        if info.is_live {
            if let Some(hls) = info.live_info.as_ref().and_then(|l| l.hls_manifest_url.clone()) {
                return SelectedStreams { video: None, audio: None, hls_live_url: Some(hls) };
            }
        }
        let is_avc = |s: &&VideoStream| {
            s.codec.starts_with("avc1")
                || s.mime_type.contains("avc1")
                || matches!(s.itag, 18 | 22 | 133 | 134 | 135 | 136 | 137 | 298 | 299)
        };
        let is_vp9 = |s: &&VideoStream| {
            s.codec.starts_with("vp9")
                || s.codec.starts_with("vp09")
                || s.mime_type.contains("vp9")
                || s.mime_type.contains("webm")
        };
        let avc_only: Vec<&VideoStream> = info.video_streams.iter().filter(is_avc).collect();
        let vp9_only: Vec<&VideoStream> = info.video_streams.iter().filter(is_vp9).collect();
        let pool: Vec<&VideoStream> = match profile.preferred_codec {
            PreferredCodec::H264 => {
                if !avc_only.is_empty() { avc_only } else { info.video_streams.iter().collect() }
            }
            PreferredCodec::Vp9 => {
                if !vp9_only.is_empty() { vp9_only } else if !avc_only.is_empty() { avc_only } else { info.video_streams.iter().collect() }
            }
            PreferredCodec::Auto => {
                // On webOS 3.5, prefer hardware-decodable H.264 up to 1080p, allow VP9 when higher resolution requested
                if (profile.max_height == 0 || profile.max_height <= 1080) && !avc_only.is_empty() {
                    avc_only
                } else {
                    info.video_streams.iter().collect()
                }
            }
        };

        let height_ok = |s: &&VideoStream| profile.max_height == 0 || s.height == 0 || s.height <= profile.max_height;
        let fps_ok = |s: &&VideoStream| profile.max_fps == 0 || s.fps == 0 || s.fps <= profile.max_fps;
        let score = |s: &&VideoStream| (s.height as u64) * 10_000_000 + (s.fps as u64) * 10_000 + s.bitrate / 1000;

        let video = pool.iter()
            .filter(|s| height_ok(s) && fps_ok(s))
            .max_by_key(|s| score(s))
            .copied()
            .cloned()
            .or_else(|| {
                pool.iter()
                    .filter(|s| height_ok(s))
                    .max_by_key(|s| score(s))
                    .copied()
                    .cloned()
            })
            .or_else(|| pool.first().copied().cloned())
            .or_else(|| info.video_streams.first().cloned());

        let audio = if let Some(idx) = audio_stream_index {
            info.audio_streams.get(idx).cloned()
        } else if video.as_ref().map(|v| v.has_audio).unwrap_or(false) {
            None
        } else {
            default_audio_index(info).and_then(|i| info.audio_streams.get(i).cloned())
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
    fn open_playback_at(
        &mut self,
        info: &PlaybackInfo,
        max_height: u32,
        audio_idx: Option<usize>,
        start_secs: f64,
    ) -> Result<()> {
        self.open_playback_with_audio(info, max_height, audio_idx)?;
        if start_secs > 0.0 {
            let _ = self.seek_secs(start_secs);
        }
        Ok(())
    }
    fn set_video_area(&mut self, _x: i32, _y: i32, _w: i32, _h: i32) -> Result<()> { Ok(()) }
    fn set_audio_only(&mut self, _audio_only: bool) {}
    fn set_stream_user_agent(&mut self, _ua: &str) {}
    fn set_playback_profile(&mut self, _profile: PlaybackProfile) {}
    fn play(&mut self) -> Result<()>;
    fn pause(&mut self) -> Result<()>;
    fn seek_secs(&mut self, position_secs: f64) -> Result<()>;
    fn set_speed(&mut self, speed: f32) -> Result<()>;
    fn set_muted(&mut self, muted: bool) -> Result<()>;
    fn position_secs(&self) -> f64;
    fn buffered_secs(&self) -> f64;
    fn state(&self) -> PlaybackState;
    fn last_error(&self) -> Option<String>;
    fn abr_metrics(&self) -> (u32, u32) { (0, 0) }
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
    last_seek_at: std::time::Instant,
}

impl PlayerController {
    pub fn new(backend: Box<dyn MediaBackend>) -> Self {
        Self {
            backend,
            current: None,
            queue: None,
            speed: 1.0,
            muted: false,
            last_seek_at: std::time::Instant::now(),
        }
    }
    pub fn since_last_seek(&self) -> std::time::Duration {
        self.last_seek_at.elapsed()
    }
    pub fn backend_name(&self) -> &'static str { self.backend.name() }
    pub fn open_playback(&mut self, info: PlaybackInfo, max_height: u32) -> Result<()> {
        self.open_playback_with_audio(info, max_height, None)
    }
    pub fn set_playback_profile(&mut self, profile: PlaybackProfile) {
        self.backend.set_playback_profile(profile);
    }
    pub fn open_playback_with_audio(&mut self, info: PlaybackInfo, max_height: u32, audio_idx: Option<usize>) -> Result<()> {
        self.open_playback_at(info, max_height, audio_idx, 0.0)
    }
    pub fn open_playback_at(
        &mut self,
        info: PlaybackInfo,
        max_height: u32,
        audio_idx: Option<usize>,
        start_secs: f64,
    ) -> Result<()> {
        self.backend.set_stream_user_agent(&info.stream_user_agent);
        let res = self.backend.open_playback_at(&info, max_height, audio_idx, start_secs);
        if (self.speed - 1.0).abs() > 0.01 {
            let _ = self.backend.set_speed(self.speed);
        }
        self.current = Some(info);
        self.last_seek_at = std::time::Instant::now();
        res
    }
    pub fn set_video_area(&mut self, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
        self.backend.set_video_area(x, y, w, h)
    }
    pub fn set_audio_only(&mut self, audio_only: bool) {
        self.backend.set_audio_only(audio_only);
    }
    pub fn toggle_play_pause(&mut self) -> Result<()> {
        if self.state() == PlaybackState::Paused { self.backend.play() } else { self.backend.pause() }
    }
    pub fn play(&mut self) -> Result<()> { self.backend.play() }
    pub fn pause(&mut self) -> Result<()> { self.backend.pause() }
    pub fn seek_absolute(&mut self, pos: f64) -> Result<()> {
        self.last_seek_at = std::time::Instant::now();
        self.backend.seek_secs(pos.max(0.0))
    }
    pub fn seek_relative(&mut self, delta: f64) -> Result<()> {
        self.last_seek_at = std::time::Instant::now();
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
    pub fn abr_metrics(&self) -> (u32, u32) { self.backend.abr_metrics() }
}

/// Adaptive Bitrate (ABR) controller for LG webOS 3.5.
/// Monitors buffer stalls and download throughput, stepping quality down on
/// unstable Wi-Fi and cautiously stepping back up after sustained smooth playback.
#[derive(Debug, Clone)]
pub struct AbrController {
    pub ceiling_height: u32,
    pub current_height: u32,
    last_stall_count: u32,
    recent_stalls: Vec<f64>,
    low_bw_streak: u32,
    smooth_secs: f64,
    last_switch_secs: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbrDecision {
    Hold,
    StepDown(u32),
    StepUp(u32),
}

const ABR_LADDER: [u32; 5] = [1080, 720, 480, 360, 240];

impl AbrController {
    pub fn new(ceiling_height: u32) -> Self {
        let ceil = if ceiling_height == 0 { 1080 } else { ceiling_height };
        Self {
            ceiling_height: ceil,
            current_height: ceil,
            last_stall_count: 0,
            recent_stalls: Vec::new(),
            low_bw_streak: 0,
            smooth_secs: 0.0,
            last_switch_secs: -100.0,
        }
    }

    pub fn reset(&mut self, ceiling_height: u32) {
        *self = Self::new(ceiling_height);
    }

    /// Evaluates ABR state once per second during active playback.
    /// `now_secs`: monotonic playback clock; `stall_count`: cumulative backend stalls;
    /// `measured_kbps`: recent chunk throughput; `stream_bitrate_kbps`: current video stream bitrate.
    pub fn evaluate(
        &mut self,
        now_secs: f64,
        dt_secs: f64,
        stall_count: u32,
        measured_kbps: u32,
        stream_bitrate_kbps: u32,
    ) -> AbrDecision {
        if stall_count > self.last_stall_count {
            let delta = stall_count - self.last_stall_count;
            self.last_stall_count = stall_count;
            for _ in 0..delta.min(4) {
                self.recent_stalls.push(now_secs);
            }
            self.smooth_secs = 0.0;
        }
        // Keep stalls within 30s sliding window
        self.recent_stalls.retain(|&t| now_secs - t <= 30.0);

        if measured_kbps > 0 && stream_bitrate_kbps > 0 {
            if (measured_kbps as f64) < (stream_bitrate_kbps as f64) * 1.10 {
                self.low_bw_streak += 1;
                self.smooth_secs = 0.0;
            } else {
                self.low_bw_streak = 0;
                if self.recent_stalls.is_empty() {
                    self.smooth_secs += dt_secs.max(0.0);
                }
            }
        } else if self.recent_stalls.is_empty() {
            self.smooth_secs += dt_secs.max(0.0);
        }

        // Cooldown of 20s between quality switches to prevent oscillation
        if now_secs - self.last_switch_secs < 20.0 {
            return AbrDecision::Hold;
        }

        // Step down on >= 2 stalls in 30s OR 3 consecutive low-throughput seconds
        if self.recent_stalls.len() >= 2 || self.low_bw_streak >= 3 {
            if let Some(&lower) = ABR_LADDER.iter().find(|&&h| h < self.current_height) {
                self.current_height = lower;
                self.recent_stalls.clear();
                self.low_bw_streak = 0;
                self.smooth_secs = 0.0;
                self.last_switch_secs = now_secs;
                return AbrDecision::StepDown(lower);
            }
        }

        // Cautious step up after 90s smooth playback & ample headroom
        let bw_ok = measured_kbps == 0
            || stream_bitrate_kbps == 0
            || (measured_kbps as f64) > (stream_bitrate_kbps as f64) * 1.85;
        if self.current_height < self.ceiling_height && self.smooth_secs >= 90.0 && bw_ok {
            if let Some(&higher) = ABR_LADDER
                .iter()
                .rev()
                .find(|&&h| h > self.current_height && h <= self.ceiling_height)
            {
                self.current_height = higher;
                self.smooth_secs = 0.0;
                self.last_switch_secs = now_secs;
                return AbrDecision::StepUp(higher);
            }
        }

        AbrDecision::Hold
    }
}

#[cfg(test)]
mod abr_tests {
    use super::*;

    #[test]
    fn test_abr_steps_down_on_stalls_and_steps_up_after_smooth_playback() {
        let mut abr = AbrController::new(1080);
        assert_eq!(abr.evaluate(1.0, 1.0, 1, 2000, 3500), AbrDecision::Hold);
        assert_eq!(abr.evaluate(5.0, 1.0, 2, 1800, 3500), AbrDecision::StepDown(720));
        // Cooldown prevents immediate second switch
        assert_eq!(abr.evaluate(10.0, 1.0, 4, 500, 2000), AbrDecision::Hold);
        // Sustained smooth playback >= 90s with healthy throughput steps back up
        let mut decision = AbrDecision::Hold;
        for sec in 45..150 {
            let d = abr.evaluate(sec as f64, 1.0, 4, 6000, 2000);
            if d != AbrDecision::Hold {
                decision = d;
                break;
            }
        }
        assert_eq!(decision, AbrDecision::StepUp(1080));
    }
}

#[cfg(test)]
mod p1b_selector_tests {
    use super::*;

    #[test]
    fn test_compatible_audio_filters_out_opus_and_picks_default_aac() {
        let info = PlaybackInfo {
            video_id: "vid12345678".into(),
            title: "Test".into(),
            channel_name: "Ch".into(),
            channel_id: None,
            channel_avatar_url: None,
            description: String::new(),
            length_secs: 120.0,
            view_count: None,
            like_count_text: None,
            publish_date: None,
            is_live: false,
            live_info: None,
            video_streams: Vec::new(),
            audio_streams: vec![
                AudioStream {
                    itag: 251,
                    url: "https://example.com/opus.webm".into(),
                    mime_type: r#"audio/webm; codecs="opus""#.into(),
                    codec: "opus".into(),
                    bitrate: 160_000,
                    language: Some("en".into()),
                    is_default: true,
                },
                AudioStream {
                    itag: 140,
                    url: "https://example.com/aac_ru.m4a".into(),
                    mime_type: r#"audio/mp4; codecs="mp4a.40.2""#.into(),
                    codec: "mp4a.40.2".into(),
                    bitrate: 128_000,
                    language: Some("ru".into()),
                    is_default: false,
                },
                AudioStream {
                    itag: 140,
                    url: "https://example.com/aac_en.m4a".into(),
                    mime_type: r#"audio/mp4; codecs="mp4a.40.2""#.into(),
                    codec: "mp4a.40.2".into(),
                    bitrate: 128_000,
                    language: Some("en".into()),
                    is_default: true,
                },
            ],
            captions: Vec::new(),
            chapters: Vec::new(),
            related_videos: Vec::new(),
            mix_playlist_id: None,
            comments_continuation: None,
            stream_user_agent: String::new(),
            stream_profile: String::new(),
            playback_url: None,
            watchtime_url: None,
            tracking_cpn: String::new(),
            storyboard: None,
            is_liked: None,
            is_disliked: None,
            is_subscribed: None,
        };

        assert_eq!(selector::compatible_audio_indices(&info), vec![1, 2]);
        assert_eq!(selector::default_audio_index(&info), Some(2));
    }
}
