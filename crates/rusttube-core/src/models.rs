//! Core domain models shared across all RustTube modules.

#[derive(Debug, Clone, PartialEq)]
pub struct VideoItem {
    pub video_id: String,
    pub title: String,
    pub channel_name: String,
    pub channel_id: Option<String>,
    pub channel_avatar_url: Option<String>,
    pub thumbnail_url: String,
    pub duration_text: Option<String>,
    pub duration_secs: Option<u64>,
    pub views_text: Option<String>,
    pub published_text: Option<String>,
    pub is_live: bool,
    pub is_short: bool,
    pub is_mix: bool,
    pub playlist_id: Option<String>,
    pub watched_progress: f32,
    pub badges: Vec<String>,
    pub feedback_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CategoryChip {
    pub title: String,
    pub browse_params: Option<String>,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shelf {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub items: Vec<VideoItem>,
    pub continuation_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FeedPage {
    pub chips: Vec<CategoryChip>,
    pub shelves: Vec<Shelf>,
    pub continuation_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Playlist {
    pub playlist_id: String,
    pub title: String,
    pub author: Option<String>,
    pub video_count_text: Option<String>,
    pub is_mix: bool,
    pub items: Vec<VideoItem>,
    pub current_index: usize,
    pub continuation_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelPage {
    pub channel_id: String,
    pub title: String,
    pub handle: Option<String>,
    pub subscriber_count: Option<String>,
    pub description: String,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub is_subscribed: bool,
    pub shelves: Vec<Shelf>,
    pub tabs: Vec<(String, String)>, // (tab_title, browse_params)
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommentItem {
    pub author: String,
    pub text: String,
    pub published_text: String,
    pub likes_text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveChatMessage {
    pub author: String,
    pub message: String,
    pub timestamp_text: String,
    pub is_moderator: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchFilter {
    All,
    Videos,
    Channels,
    Playlists,
    Live,
}

impl SearchFilter {
    pub const ALL: [SearchFilter; 5] = [
        SearchFilter::All,
        SearchFilter::Videos,
        SearchFilter::Channels,
        SearchFilter::Playlists,
        SearchFilter::Live,
    ];

    pub fn label_ru(self) -> &'static str {
        match self {
            SearchFilter::All => "Все",
            SearchFilter::Videos => "Видео",
            SearchFilter::Channels => "Каналы",
            SearchFilter::Playlists => "Плейлисты",
            SearchFilter::Live => "Эфиры",
        }
    }

    /// Official YouTube InnerTube search `params` protobuf base64 strings.
    pub fn innertube_params(self) -> Option<&'static str> {
        match self {
            SearchFilter::All => None,
            SearchFilter::Videos => Some("EgIQAQ=="),
            SearchFilter::Channels => Some("EgIQAg=="),
            SearchFilter::Playlists => Some("EgIQAw=="),
            SearchFilter::Live => Some("EgJAAQ=="),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    Off,
    SingleVideo,
    Playlist,
}

impl LoopMode {
    pub fn next(self) -> Self {
        match self {
            LoopMode::Off => LoopMode::SingleVideo,
            LoopMode::SingleVideo => LoopMode::Playlist,
            LoopMode::Playlist => LoopMode::Off,
        }
    }
    pub fn label_ru(self) -> &'static str {
        match self {
            LoopMode::Off => "Повтор: Выкл",
            LoopMode::SingleVideo => "Повтор: Видео",
            LoopMode::Playlist => "Повтор: Плейлист",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoStream {
    pub itag: u32,
    pub url: String,
    pub mime_type: String,
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u64,
    pub quality_label: String,
    pub is_hdr: bool,
    pub has_audio: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AudioStream {
    pub itag: u32,
    pub url: String,
    pub mime_type: String,
    pub codec: String,
    pub bitrate: u64,
    pub language: Option<String>,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CaptionTrack {
    pub base_url: String,
    pub name: String,
    pub language_code: String,
    pub is_auto_generated: bool,
    pub is_translatable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub title: String,
    pub start_secs: f64,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveBroadcastInfo {
    pub is_live_now: bool,
    pub concurrent_viewers: Option<String>,
    pub hls_manifest_url: Option<String>,
    pub dash_manifest_url: Option<String>,
    pub live_chat_continuation: Option<String>,
    pub is_low_latency: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackInfo {
    pub video_id: String,
    pub title: String,
    pub channel_name: String,
    pub channel_id: Option<String>,
    pub channel_avatar_url: Option<String>,
    pub description: String,
    pub length_secs: f64,
    pub view_count: Option<u64>,
    pub like_count_text: Option<String>,
    pub publish_date: Option<String>,
    pub is_live: bool,
    pub live_info: Option<LiveBroadcastInfo>,
    pub video_streams: Vec<VideoStream>,
    pub audio_streams: Vec<AudioStream>,
    pub captions: Vec<CaptionTrack>,
    pub chapters: Vec<Chapter>,
    pub related_videos: Vec<VideoItem>,
    pub mix_playlist_id: Option<String>,
    pub comments_continuation: Option<String>,
    pub stream_user_agent: String,
    pub stream_profile: String,
    pub playback_url: Option<String>,
    pub watchtime_url: Option<String>,
    pub tracking_cpn: String,
    pub storyboard: Option<StoryboardSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCodePrompt {
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    pub expires_in_secs: u64,
    pub interval_secs: u64,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AuthTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_unix: u64,
    pub account_name: Option<String>,
    pub account_handle: Option<String>,
    pub account_avatar_url: Option<String>,
}

impl std::fmt::Debug for AuthTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthTokens")
            .field("access_token", &"[REDACTED]")
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "[REDACTED]"))
            .field("expires_at_unix", &self.expires_at_unix)
            .field("account_name", &self.account_name)
            .field("account_handle", &self.account_handle)
            .field("account_avatar_url", &self.account_avatar_url)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavSection {
    Search,
    Home,
    Shorts,
    Subscriptions,
    Library,
    Gaming,
    Music,
    Sports,
    Settings,
}

impl NavSection {
    pub const ALL: [NavSection; 9] = [
        NavSection::Search,
        NavSection::Home,
        NavSection::Shorts,
        NavSection::Subscriptions,
        NavSection::Library,
        NavSection::Gaming,
        NavSection::Music,
        NavSection::Sports,
        NavSection::Settings,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepTimerPreset {
    Off,
    Min15,
    Min30,
    Min45,
    Min60,
    Min90,
    EndOfVideo,
}

impl SleepTimerPreset {
    pub const ALL: [SleepTimerPreset; 7] = [
        SleepTimerPreset::Off,
        SleepTimerPreset::Min15,
        SleepTimerPreset::Min30,
        SleepTimerPreset::Min45,
        SleepTimerPreset::Min60,
        SleepTimerPreset::Min90,
        SleepTimerPreset::EndOfVideo,
    ];

    pub fn next(self) -> Self {
        let pos = Self::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Self::ALL[(pos + 1) % Self::ALL.len()]
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            SleepTimerPreset::Off => "Выключен",
            SleepTimerPreset::Min15 => "15 минут",
            SleepTimerPreset::Min30 => "30 минут",
            SleepTimerPreset::Min45 => "45 минут",
            SleepTimerPreset::Min60 => "60 минут",
            SleepTimerPreset::Min90 => "90 минут",
            SleepTimerPreset::EndOfVideo => "До конца видео",
        }
    }

    pub fn duration_secs(self) -> Option<u64> {
        match self {
            SleepTimerPreset::Min15 => Some(15 * 60),
            SleepTimerPreset::Min30 => Some(30 * 60),
            SleepTimerPreset::Min45 => Some(45 * 60),
            SleepTimerPreset::Min60 => Some(60 * 60),
            SleepTimerPreset::Min90 => Some(90 * 60),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepScreenFilter {
    Off,
    Warm,
    RedShift,
    Grayscale,
    WarmGrayscale,
}

impl SleepScreenFilter {
    pub const ALL: [SleepScreenFilter; 5] = [
        SleepScreenFilter::Off,
        SleepScreenFilter::Warm,
        SleepScreenFilter::RedShift,
        SleepScreenFilter::Grayscale,
        SleepScreenFilter::WarmGrayscale,
    ];

    pub fn from_str(s: &str) -> Self {
        match s {
            "warm" => SleepScreenFilter::Warm,
            "red_shift" => SleepScreenFilter::RedShift,
            "grayscale" => SleepScreenFilter::Grayscale,
            "warm_grayscale" => SleepScreenFilter::WarmGrayscale,
            _ => SleepScreenFilter::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SleepScreenFilter::Off => "off",
            SleepScreenFilter::Warm => "warm",
            SleepScreenFilter::RedShift => "red_shift",
            SleepScreenFilter::Grayscale => "grayscale",
            SleepScreenFilter::WarmGrayscale => "warm_grayscale",
        }
    }

    pub fn next(self) -> Self {
        let pos = Self::ALL.iter().position(|&f| f == self).unwrap_or(0);
        Self::ALL[(pos + 1) % Self::ALL.len()]
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            SleepScreenFilter::Off => "Выкл",
            SleepScreenFilter::Warm => "Тёплый (W40)",
            SleepScreenFilter::RedShift => "Ночной красный",
            SleepScreenFilter::Grayscale => "Чёрно-белый",
            SleepScreenFilter::WarmGrayscale => "Тёплый Ч/Б",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoryboardLevel {
    pub level_index: usize,
    pub url_template: String,
    pub frame_width: u32,
    pub frame_height: u32,
    pub frame_count: u32,
    pub cols: u32,
    pub rows: u32,
    pub interval_ms: u32,
    pub name: String,
    pub sigh: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoryboardSpec {
    pub levels: Vec<StoryboardLevel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryboardFrame {
    pub level_index: usize,
    pub sheet_idx: u32,
    pub sheet_url: String,
    pub col: u32,
    pub row: u32,
    pub cols: u32,
    pub rows: u32,
    pub frame_width: u32,
    pub frame_height: u32,
}

impl StoryboardSpec {
    /// Parses YouTube `playerStoryboardSpecRenderer.spec` string:
    /// `https://i.ytimg.com/sb/.../storyboard3_L$L/$N.jpg?sqp=...|<w>#<h>#<count>#<cols>#<rows>#<interval>#<name>#<sigh>|...`
    pub fn parse(spec: &str) -> Option<Self> {
        let mut parts = spec.split('|');
        let raw_base = parts.next()?.trim();
        if raw_base.is_empty() {
            return None;
        }
        let base_template = if raw_base.starts_with("//") {
            format!("https:{}", raw_base)
        } else {
            raw_base.to_string()
        };
        let mut levels = Vec::new();
        for (idx, seg) in parts.enumerate() {
            let fields: Vec<&str> = seg.split('#').collect();
            if fields.len() < 7 {
                continue;
            }
            let frame_width = fields[0].parse::<u32>().unwrap_or(0);
            let frame_height = fields[1].parse::<u32>().unwrap_or(0);
            let frame_count = fields[2].parse::<u32>().unwrap_or(0);
            let cols = fields[3].parse::<u32>().unwrap_or(0);
            let rows = fields[4].parse::<u32>().unwrap_or(0);
            let interval_ms = fields[5].parse::<u32>().unwrap_or(0);
            let name = fields[6].trim().to_string();
            let sigh = if fields.len() >= 8 {
                fields[7].trim().to_string()
            } else {
                String::new()
            };
            if frame_width == 0 || frame_height == 0 || cols == 0 || rows == 0 || name.is_empty() {
                continue;
            }
            levels.push(StoryboardLevel {
                level_index: idx,
                url_template: base_template.clone(),
                frame_width,
                frame_height,
                frame_count,
                cols,
                rows,
                interval_ms,
                name,
                sigh,
            });
        }
        if levels.is_empty() {
            None
        } else {
            Some(Self { levels })
        }
    }

    /// Selects a TV-friendly medium resolution level (preferring 120..=200px wide, e.g. L2 160x90)
    /// to avoid decoding oversized 320x180 sheets on Mali-450 / webOS 3.5.
    pub fn select_level(&self) -> Option<&StoryboardLevel> {
        if self.levels.is_empty() {
            return None;
        }
        if let Some(l) = self
            .levels
            .iter()
            .filter(|l| l.frame_width >= 120 && l.frame_width <= 200)
            .max_by_key(|l| l.frame_width)
        {
            return Some(l);
        }
        if let Some(l) = self
            .levels
            .iter()
            .filter(|l| l.frame_width >= 80 && l.frame_width < 120)
            .max_by_key(|l| l.frame_width)
        {
            return Some(l);
        }
        if let Some(l) = self
            .levels
            .iter()
            .filter(|l| l.frame_width > 200 && l.frame_width <= 320)
            .min_by_key(|l| l.frame_width)
        {
            return Some(l);
        }
        self.levels.first()
    }

    pub fn build_sheet_url(&self, level: &StoryboardLevel, sheet_idx: u32) -> String {
        let resolved_name = level.name.replace("$M", &sheet_idx.to_string());
        let mut url = level
            .url_template
            .replace("$L", &level.level_index.to_string())
            .replace("$N", &resolved_name);
        if !level.sigh.is_empty() && !url.contains("sigh=") {
            let sep = if url.contains('?') { '&' } else { '?' };
            url.push(sep);
            url.push_str("sigh=");
            url.push_str(&level.sigh);
        }
        url
    }

    /// Computes the exact sprite sheet URL and tile `(col, row)` for `time_secs`.
    pub fn frame_at(&self, time_secs: f64, duration_secs: f64) -> Option<StoryboardFrame> {
        if !time_secs.is_finite() || !duration_secs.is_finite() {
            return None;
        }
        let level = self.select_level()?;
        if level.cols == 0 || level.rows == 0 {
            return None;
        }
        let mut t = time_secs.max(0.0);
        if duration_secs > 0.0 {
            t = t.min(duration_secs);
        }
        let frame_idx = if level.interval_ms > 0 {
            ((t * 1000.0) / level.interval_ms as f64).floor() as u32
        } else if duration_secs > 0.0 && level.frame_count > 1 {
            ((t / duration_secs).clamp(0.0, 1.0) * (level.frame_count - 1) as f64).floor() as u32
        } else {
            0
        };
        let clamped_idx = if level.frame_count > 0 {
            frame_idx.min(level.frame_count.saturating_sub(1))
        } else {
            frame_idx
        };
        let per_sheet = level.cols.saturating_mul(level.rows).max(1);
        let sheet_idx = clamped_idx / per_sheet;
        let in_sheet = clamped_idx % per_sheet;
        let row = in_sheet / level.cols;
        let col = in_sheet % level.cols;
        let url = self.build_sheet_url(level, sheet_idx);
        Some(StoryboardFrame {
            level_index: level.level_index,
            sheet_idx,
            sheet_url: url,
            col,
            row,
            cols: level.cols,
            rows: level.rows,
            frame_width: level.frame_width,
            frame_height: level.frame_height,
        })
    }

    /// Returns the URL of an adjacent sheet (`sheet_idx + delta`) for background prefetching.
    pub fn adjacent_sheet_url(&self, current_sheet_idx: u32, delta: i32) -> Option<String> {
        let level = self.select_level()?;
        if level.cols == 0 || level.rows == 0 {
            return None;
        }
        let target = (current_sheet_idx as i64) + (delta as i64);
        if target < 0 {
            return None;
        }
        let target_u32 = target as u32;
        if level.frame_count > 0 {
            let per_sheet = level.cols.saturating_mul(level.rows).max(1);
            let max_sheet = level.frame_count.saturating_sub(1) / per_sheet;
            if target_u32 > max_sheet {
                return None;
            }
        }
        Some(self.build_sheet_url(level, target_u32))
    }
}

#[cfg(test)]
mod storyboard_tests {
    use super::*;

    #[test]
    fn test_storyboard_parse_and_frame_at() {
        let spec = "https://i.ytimg.com/sb/abc/storyboard3_L$L/$N.jpg?sqp=123|48#27#100#10#10#0#default#sig0|80#45#90#10#10#2000#M$M#sig1|160#90#90#5#5#2000#M$M#sig2";
        let sb = StoryboardSpec::parse(spec).unwrap();
        assert_eq!(sb.levels.len(), 3);
        let f = sb.frame_at(52.0, 180.0).unwrap();
        assert_eq!(f.level_index, 2);
        assert_eq!(f.sheet_idx, 1);
        assert_eq!(f.frame_width, 160);
        assert_eq!(f.frame_height, 90);
        // 52s / 2s = frame 26; per_sheet = 25 -> sheet 1, in_sheet = 1 -> row 0, col 1
        assert_eq!(f.col, 1);
        assert_eq!(f.row, 0);
        assert_eq!(f.sheet_url, "https://i.ytimg.com/sb/abc/storyboard3_L2/M1.jpg?sqp=123&sigh=sig2");
        assert_eq!(
            sb.adjacent_sheet_url(1, 1).as_deref(),
            Some("https://i.ytimg.com/sb/abc/storyboard3_L2/M2.jpg?sqp=123&sigh=sig2")
        );
    }

    #[test]
    fn test_storyboard_protocol_relative_and_level_guard() {
        // Only L0 (48x27), L1 (80x45), L3 (320x180) -> should prefer L1 (80x45) over huge L3 (320x180)
        let spec = "//i.ytimg.com/sb/xyz/storyboard3_L$L/$N.jpg?sigh=already|48#27#10#10#10#0#default#s0|80#45#50#10#10#5000#M$M#s1|320#180#50#3#3#5000#M$M#s3";
        let sb = StoryboardSpec::parse(spec).unwrap();
        let f = sb.frame_at(15.0, 250.0).unwrap();
        assert_eq!(f.frame_width, 80);
        assert_eq!(f.sheet_url, "https://i.ytimg.com/sb/xyz/storyboard3_L1/M0.jpg?sigh=already");
    }
}
