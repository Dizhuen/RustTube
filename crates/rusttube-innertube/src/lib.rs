//! `rusttube-innertube`: Modular YouTube InnerTube v1 API client with strict zero-ad filter,
//! TVHTML5/ANDROID_VR fallback, playlists, mixes ("Джемы"), live streams, and TV OAuth2.

use rusttube_core::error::{Error, Result};
use rusttube_core::http::{url_encode, HttpClient, HttpRequest};
use rusttube_core::i18n::Language;
use rusttube_core::json::JsonValue;
use rusttube_core::models::{
    AudioStream, CaptionTrack, CategoryChip, DeviceCodePrompt, FeedPage, LiveBroadcastInfo,
    NavSection, PlaybackInfo, Playlist, Shelf, VideoItem, VideoStream,
};
use std::sync::{Arc, RwLock};

pub const INNERTUBE_BASE: &str = "https://www.youtube.com/youtubei/v1";

pub mod ad_filter {
    use rusttube_core::json::JsonValue;

    const AD_KEYS: &[&str] = &[
        "adSlotRenderer", "promotedSparklesWebRenderer", "promotedVideoRenderer",
        "compactPromotedVideoRenderer", "displayAdRenderer", "inFeedAdLayoutRenderer",
        "bannerPromoRenderer", "statementBannerRenderer", "tvMastheadRenderer", "adPlacementRenderer",
    ];

    pub fn is_ad_node(node: &JsonValue) -> bool {
        let map = match node.as_object() { Some(m) => m, None => return false };
        for key in AD_KEYS { if map.contains_key(*key) { return true; } }
        if map.contains_key("adLayoutLoggingData") || map.contains_key("adSignalsInfo") { return true; }
        if let Some(tile) = map.get("tileRenderer") {
            if tile.get("adBadge").is_some() || tile.get("isAd").and_then(JsonValue::as_bool) == Some(true) {
                return true;
            }
        }
        false
    }

    pub fn strip_player_ads(root: &mut JsonValue) -> usize {
        let mut removed = 0;
        if let JsonValue::Object(map) = root {
            for key in ["adPlacements", "playerAds", "adSlots", "adBreakHeartbeatParams"] {
                if map.remove(key).is_some() { removed += 1; }
            }
        }
        removed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientProfile { TvHtml5, TvEmbedded, AndroidVr }

impl ClientProfile {
    pub fn client_name(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 => "TVHTML5",
            ClientProfile::TvEmbedded => "TVHTML5_SIMPLY_EMBEDDED_PLAYER",
            ClientProfile::AndroidVr => "ANDROID_VR",
        }
    }
    pub fn client_version(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 => "7.20260401.14.00",
            ClientProfile::TvEmbedded => "2.0",
            ClientProfile::AndroidVr => "1.61.48",
        }
    }
    pub fn client_name_id(self) -> &'static str {
        match self { ClientProfile::TvHtml5 => "7", ClientProfile::TvEmbedded => "85", ClientProfile::AndroidVr => "28" }
    }
}

pub struct InnerTubeClient {
    http: Arc<dyn HttpClient>,
    pub language: Language,
    pub region: String,
    visitor_data: RwLock<Option<String>>,
    access_token: RwLock<Option<String>>,
}

impl InnerTubeClient {
    pub fn new(http: Arc<dyn HttpClient>, language: Language, region: impl Into<String>) -> Self {
        Self { http, language, region: region.into(), visitor_data: RwLock::new(None), access_token: RwLock::new(None) }
    }

    pub fn post(&self, endpoint: &str, profile: ClientProfile, mut extra: Vec<(&str, JsonValue)>) -> Result<JsonValue> {
        let url = format!("{}/{}?prettyPrint=false", INNERTUBE_BASE, endpoint);
        let ctx = JsonValue::object(vec![("client", JsonValue::object(vec![
            ("clientName", JsonValue::String(profile.client_name().into())),
            ("clientVersion", JsonValue::String(profile.client_version().into())),
            ("hl", JsonValue::String(self.language.code().into())),
            ("gl", JsonValue::String(self.region.clone())),
            ("platform", JsonValue::String("TV".into())),
            ("deviceMake", JsonValue::String("LG".into())),
            ("deviceModel", JsonValue::String("webOS3.5".into())),
        ]))]);
        extra.insert(0, ("context", ctx));
        let mut req = HttpRequest::post_json(url, JsonValue::object(extra).to_json_string())
            .with_header("X-YouTube-Client-Name", profile.client_name_id())
            .with_header("X-YouTube-Client-Version", profile.client_version())
            .with_header("Origin", "https://www.youtube.com");
        if let Ok(g) = self.access_token.read() {
            if let Some(tok) = g.as_ref() { req = req.with_header("Authorization", format!("Bearer {}", tok)); }
        }
        let resp = self.http.execute(&req)?;
        let text = resp.text()?;
        if resp.status < 200 || resp.status >= 300 { return Err(Error::HttpStatus { status: resp.status, body: text }); }
        let parsed = JsonValue::parse(&text)?;
        if let Some(vd) = parsed.path(&["responseContext", "visitorData"]).and_then(JsonValue::as_str) {
            if let Ok(mut g) = self.visitor_data.write() { *g = Some(vd.to_string()); }
        }
        Ok(parsed)
    }

    pub fn browse_section(&self, section: NavSection, params: Option<&str>) -> Result<FeedPage> {
        let browse_id = match section {
            NavSection::Home => "FEwhat_to_watch",
            NavSection::Shorts => "FEshorts",
            NavSection::Subscriptions => "FEsubscriptions",
            NavSection::Music => "FEmusic_home",
            NavSection::Library => "FElibrary",
            NavSection::Search | NavSection::Settings => "FEwhat_to_watch",
        };
        let mut fields = vec![("browseId", JsonValue::String(browse_id.into()))];
        if let Some(p) = params { fields.push(("params", JsonValue::String(p.into()))); }
        Ok(parse_feed_page(&self.post("browse", ClientProfile::TvHtml5, fields)?))
    }

    pub fn browse_playlist(&self, playlist_id: &str) -> Result<Playlist> {
        let bid = if playlist_id.starts_with("VL") { playlist_id.to_string() } else { format!("VL{}", playlist_id) };
        let root = self.post("browse", ClientProfile::TvHtml5, vec![("browseId", JsonValue::String(bid))])?;
        let feed = parse_feed_page(&root);
        let items: Vec<VideoItem> = feed.shelves.into_iter().flat_map(|s| s.items).collect();
        Ok(Playlist {
            playlist_id: playlist_id.to_string(),
            title: root.path(&["header", "playlistHeaderRenderer", "title"]).and_then(JsonValue::yt_text).unwrap_or_else(|| playlist_id.to_string()),
            author: None, video_count_text: Some(format!("{}", items.len())),
            is_mix: playlist_id.starts_with("RD"), items, current_index: 0, continuation_token: None,
        })
    }

    pub fn search(&self, query: &str) -> Result<FeedPage> {
        Ok(parse_feed_page(&self.post("search", ClientProfile::TvHtml5, vec![("query", JsonValue::String(query.into()))])?))
    }

    pub fn fetch_playback(&self, video_id: &str) -> Result<PlaybackInfo> {
        let mut last_err = Error::Api("No profile succeeded".into());
        for profile in [ClientProfile::TvHtml5, ClientProfile::TvEmbedded, ClientProfile::AndroidVr] {
            match self.post("player", profile, vec![("videoId", JsonValue::String(video_id.into()))]) {
                Ok(mut json) => {
                    ad_filter::strip_player_ads(&mut json);
                    if let Ok(info) = parse_player_response(video_id, &json) {
                        if !info.video_streams.is_empty() || info.is_live { return Ok(info); }
                    }
                }
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    pub fn request_device_code(&self, client_id: &str) -> Result<DeviceCodePrompt> {
        let form = format!("client_id={}&scope={}", url_encode(client_id), url_encode("https://www.googleapis.com/auth/youtube"));
        let mut req = HttpRequest::post_json("https://oauth2.googleapis.com/device/code", form);
        req.headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        let json = JsonValue::parse(&self.http.execute(&req)?.text()?)?;
        Ok(DeviceCodePrompt {
            device_code: json.get("device_code").and_then(JsonValue::as_str).unwrap_or_default().into(),
            user_code: json.get("user_code").and_then(JsonValue::as_str).unwrap_or_default().into(),
            verification_url: json.get("verification_url").and_then(JsonValue::as_str).unwrap_or("https://www.youtube.com/activate").into(),
            expires_in_secs: json.get("expires_in").and_then(JsonValue::as_u64).unwrap_or(1800),
            interval_secs: json.get("interval").and_then(JsonValue::as_u64).unwrap_or(5),
        })
    }
}

pub fn parse_feed_page(root: &JsonValue) -> FeedPage {
    let mut chips = Vec::new();
    let mut shelves = Vec::new();
    collect_chips(root, &mut chips);
    collect_shelves(root, &mut shelves);
    FeedPage { chips, shelves, continuation_token: None }
}

fn collect_chips(node: &JsonValue, out: &mut Vec<CategoryChip>) {
    match node {
        JsonValue::Object(map) => {
            if let Some(chip) = map.get("chipCloudChipRenderer") {
                if let Some(title) = chip.get("text").and_then(JsonValue::yt_text) {
                    out.push(CategoryChip {
                        title,
                        browse_params: chip.path(&["navigationEndpoint", "browseEndpoint", "params"]).and_then(JsonValue::as_str).map(str::to_string),
                        selected: chip.get("isSelected").and_then(JsonValue::as_bool).unwrap_or(false),
                    });
                }
            }
            for v in map.values() { collect_chips(v, out); }
        }
        JsonValue::Array(arr) => for i in arr { collect_chips(i, out); },
        _ => {}
    }
}

fn collect_shelves(node: &JsonValue, out: &mut Vec<Shelf>) {
    match node {
        JsonValue::Object(map) => {
            if ad_filter::is_ad_node(node) { return; }
            if let Some(shelf) = map.get("shelfRenderer") {
                let title = shelf.get("title").and_then(JsonValue::yt_text).unwrap_or_default();
                let mut items = Vec::new();
                collect_videos(shelf, &mut items);
                if !items.is_empty() {
                    out.push(Shelf { id: format!("shelf_{}", out.len()), title, subtitle: None, items, continuation_token: None });
                }
                return;
            }
            for v in map.values() { collect_shelves(v, out); }
        }
        JsonValue::Array(arr) => for i in arr { collect_shelves(i, out); },
        _ => {}
    }
}

fn collect_videos(node: &JsonValue, out: &mut Vec<VideoItem>) {
    match node {
        JsonValue::Object(map) => {
            if ad_filter::is_ad_node(node) { return; }
            if let Some(tile) = map.get("tileRenderer") {
                if let Some(vid) = tile.get("contentId").and_then(JsonValue::as_str) {
                    let playlist_id = tile.path(&["onSelectCommand", "watchEndpoint", "playlistId"]).and_then(JsonValue::as_str).map(str::to_string);
                    let is_mix = playlist_id.as_deref().map(|p| p.starts_with("RD")).unwrap_or(false);
                    let title = tile.path(&["metadata", "tileMetadataRenderer", "title"]).and_then(JsonValue::yt_text).unwrap_or_else(|| vid.to_string());
                    out.push(VideoItem {
                        video_id: vid.to_string(), title, channel_name: String::new(), channel_id: None,
                        channel_avatar_url: None, thumbnail_url: format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid),
                        duration_text: None, duration_secs: None, views_text: None, published_text: None,
                        is_live: false, is_short: false, is_mix, playlist_id, watched_progress: 0.0, badges: Vec::new(),
                    });
                }
                return;
            }
            for v in map.values() { collect_videos(v, out); }
        }
        JsonValue::Array(arr) => for i in arr { collect_videos(i, out); },
        _ => {}
    }
}

pub fn parse_player_response(video_id: &str, root: &JsonValue) -> Result<PlaybackInfo> {
    let details = root.get("videoDetails");
    let is_live = details.and_then(|d| d.get("isLive")).and_then(JsonValue::as_bool).unwrap_or(false);
    let streaming = root.get("streamingData");
    let hls = streaming.and_then(|s| s.get("hlsManifestUrl")).and_then(JsonValue::as_str).map(str::to_string);
    let mut video_streams = Vec::new();
    let mut audio_streams = Vec::new();
    for key in ["formats", "adaptiveFormats"] {
        if let Some(arr) = streaming.and_then(|s| s.get(key)).and_then(JsonValue::as_array) {
            for f in arr {
                let url = match f.get("url").and_then(JsonValue::as_str) { Some(u) => u.to_string(), None => continue };
                let mime = f.get("mimeType").and_then(JsonValue::as_str).unwrap_or("").to_string();
                let itag = f.get("itag").and_then(JsonValue::as_u64).unwrap_or(0) as u32;
                let bitrate = f.get("bitrate").and_then(JsonValue::as_u64).unwrap_or(0);
                if mime.starts_with("video/") {
                    let h = f.get("height").and_then(JsonValue::as_u64).unwrap_or(0) as u32;
                    video_streams.push(VideoStream {
                        itag, url, mime_type: mime.clone(), codec: String::new(),
                        width: f.get("width").and_then(JsonValue::as_u64).unwrap_or(0) as u32, height: h,
                        fps: f.get("fps").and_then(JsonValue::as_u64).unwrap_or(30) as u32, bitrate,
                        quality_label: format!("{}p", h), is_hdr: false, has_audio: key == "formats",
                    });
                } else if mime.starts_with("audio/") {
                    audio_streams.push(AudioStream { itag, url, mime_type: mime, codec: String::new(), bitrate, language: None, is_default: true });
                }
            }
        }
    }
    let mut captions = Vec::new();
    if let Some(tracks) = root.path(&["captions", "playerCaptionsTracklistRenderer", "captionTracks"]).and_then(JsonValue::as_array) {
        for t in tracks {
            if let (Some(u), Some(l)) = (t.get("baseUrl").and_then(JsonValue::as_str), t.get("languageCode").and_then(JsonValue::as_str)) {
                captions.push(CaptionTrack {
                    base_url: u.into(), name: t.get("name").and_then(JsonValue::yt_text).unwrap_or_else(|| l.into()),
                    language_code: l.into(), is_auto_generated: false, is_translatable: true,
                });
            }
        }
    }
    Ok(PlaybackInfo {
        video_id: video_id.into(),
        title: details.and_then(|d| d.get("title")).and_then(JsonValue::as_str).unwrap_or(video_id).into(),
        channel_name: details.and_then(|d| d.get("author")).and_then(JsonValue::as_str).unwrap_or("").into(),
        channel_id: None, description: String::new(),
        length_secs: details.and_then(|d| d.get("lengthSeconds")).and_then(JsonValue::as_f64).unwrap_or(0.0),
        view_count: None, is_live,
        live_info: hls.map(|h| LiveBroadcastInfo { is_live_now: is_live, concurrent_viewers: None, hls_manifest_url: Some(h), dash_manifest_url: None, live_chat_continuation: None, is_low_latency: false }),
        video_streams, audio_streams, captions, chapters: Vec::new(), related_videos: Vec::new(),
        mix_playlist_id: Some(format!("RD{}", video_id)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_ad_filter_and_mix_parsing() {
        let mut p = JsonValue::parse(r#"{"adPlacements":[{}],"playerAds":[{}]}"#).unwrap();
        assert_eq!(ad_filter::strip_player_ads(&mut p), 2);
        let feed = parse_feed_page(&JsonValue::parse(r#"{"contents":[{"adSlotRenderer":{}},{"shelfRenderer":{"title":{"simpleText":"Рекомендации"},"content":[{"tileRenderer":{"contentId":"abc","onSelectCommand":{"watchEndpoint":{"playlistId":"RDabc"}},"metadata":{"tileMetadataRenderer":{"title":{"simpleText":"Джем"}}}}}]}}]}"#).unwrap());
        assert_eq!(feed.shelves.len(), 1);
        assert!(feed.shelves[0].items[0].is_mix);
    }
}
