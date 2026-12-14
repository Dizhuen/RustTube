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
    pub description: String,
    pub length_secs: f64,
    pub view_count: Option<u64>,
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
    pub playback_url: Option<String>,
    pub watchtime_url: Option<String>,
    pub tracking_cpn: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCodePrompt {
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    pub expires_in_secs: u64,
    pub interval_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_unix: u64,
    pub account_name: Option<String>,
    pub account_handle: Option<String>,
    pub account_avatar_url: Option<String>,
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
