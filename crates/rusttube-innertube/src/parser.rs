//! InnerTube JSON response parsers for feeds, shelves, videos, players, chapters, comments, and live chat.

const MAX_WALK_DEPTH: usize = 48;

use crate::ad_filter;
use rusttube_core::error::Result;
use rusttube_core::i18n::Language;
use rusttube_core::json::JsonValue;
use rusttube_core::models::{
    AudioStream, CaptionTrack, CategoryChip, Chapter, CommentItem, FeedPage, LiveBroadcastInfo,
    LiveChatMessage, PlaybackInfo, StoryboardSpec, Shelf, VideoItem, VideoStream,
};

#[allow(dead_code)]
pub(crate) fn ensure_default_chips(feed: &mut FeedPage, lang: Language) {
    if !feed.chips.is_empty() { return; }
    let s = rusttube_core::i18n::strings(lang);
    let names = [s.chip_all, s.nav_music, "Игры", s.chip_live, s.chip_mixes, "Новости", "Спорт"];
    for (i, &t) in names.iter().enumerate() {
        feed.chips.push(CategoryChip { title: t.into(), browse_params: None, selected: i == 0 });
    }
}

pub fn parse_feed_page(root: &JsonValue) -> FeedPage {
    if root.get("error").is_some() {
        return FeedPage { chips: Vec::new(), shelves: Vec::new(), continuation_token: None };
    }
    let container = ["continuationContents", "contents", "onResponseReceivedActions", "onResponseReceivedEndpoints", "onResponseReceivedCommands"]
        .iter()
        .find_map(|k| root.get(k))
        .unwrap_or(root);
    let mut chips = Vec::new();
    let mut shelves = Vec::new();
    collect_chips(container, &mut chips);
    collect_shelves(container, &mut shelves);
    if shelves.is_empty() {
        let mut items = Vec::new();
        collect_videos(container, &mut items);
        if !items.is_empty() {
            for (idx, chunk) in items.chunks(8).enumerate() {
                let title = match idx {
                    0 => "Рекомендуемые".into(),
                    1 => "Популярное сейчас".into(),
                    2 => "Продолжить просмотр".into(),
                    _ => format!("Подборка {}", idx + 1),
                };
                shelves.push(Shelf {
                    id: format!("shelf_{}", idx),
                    title,
                    subtitle: None,
                    items: chunk.to_vec(),
                    continuation_token: None,
                });
            }
        }
    }
    let continuation_token = find_section_continuation(root).or_else(|| find_continuation_token(root));
    FeedPage { chips, shelves, continuation_token }
}

fn collect_chips(node: &JsonValue, out: &mut Vec<CategoryChip>) {
    collect_chips_depth(node, out, 0)
}

fn collect_chips_depth(node: &JsonValue, out: &mut Vec<CategoryChip>, depth: usize) {
    if depth >= MAX_WALK_DEPTH { return; }

    match node {
        JsonValue::Object(map) => {
            if let Some(chip) = map.get("chipCloudChipRenderer") {
                if let Some(title) = chip.get("text").and_then(JsonValue::yt_text) {
                    if !out.iter().any(|c| c.title == title) {
                        out.push(CategoryChip {
                            title,
                            browse_params: chip.path(&["navigationEndpoint", "browseEndpoint", "params"]).and_then(JsonValue::as_str).map(str::to_string),
                            selected: chip.get("isSelected").and_then(JsonValue::as_bool).unwrap_or(false),
                        });
                    }
                }
            }
            for v in map.values() { collect_chips_depth(v, out, depth + 1); }
        }
        JsonValue::Array(arr) => for i in arr { collect_chips_depth(i, out, depth + 1); },
        _ => {}
    }
}

fn collect_shelves(node: &JsonValue, out: &mut Vec<Shelf>) {
    collect_shelves_depth(node, out, 0)
}

fn collect_shelves_depth(node: &JsonValue, out: &mut Vec<Shelf>, depth: usize) {
    if depth >= MAX_WALK_DEPTH { return; }

    match node {
        JsonValue::Object(map) => {
            if ad_filter::is_ad_node(node) { return; }
            if let Some(tr) = map.get("tabRenderer") {
                if tr.get("selected").and_then(JsonValue::as_bool) == Some(false) {
                    return;
                }
            }
            for key in ["shelfRenderer", "richShelfRenderer", "reelShelfRenderer"] {
                if let Some(shelf) = map.get(key) {
                    let raw_title = shelf.get("title").and_then(JsonValue::yt_text)
                        .or_else(|| shelf.path(&["headerRenderer", "shelfHeaderRenderer", "title"]).and_then(JsonValue::yt_text))
                        .or_else(|| shelf.path(&["headerRenderer", "shelfHeaderRenderer", "avatarLockup", "avatarLockupRenderer", "title"]).and_then(JsonValue::yt_text))
                        .or_else(|| shelf.path(&["header", "richListHeaderRenderer", "title"]).and_then(JsonValue::yt_text))
                        .or_else(|| shelf.path(&["header", "shelfHeaderRenderer", "title"]).and_then(JsonValue::yt_text))
                        .or_else(|| shelf.path(&["headerRenderer", "tvShelfHeaderRenderer", "title"]).and_then(JsonValue::yt_text))
                        .or_else(|| shelf.get("subtitle").and_then(JsonValue::yt_text))
                        .filter(|t| !t.trim().is_empty());
                    let title = raw_title.unwrap_or_else(|| {
                        if key == "reelShelfRenderer" {
                            "Shorts".into()
                        } else {
                            match out.len() {
                                0 => "Рекомендованные".into(),
                                1 => "Недавно опубликованные".into(),
                                2 => "Популярное сейчас".into(),
                                3 => "Новые видео".into(),
                                4 => "Специально для вас".into(),
                                5 => "В тренде".into(),
                                _ => "Подборка для вас".into(),
                            }
                        }
                    });
                    let mut items = Vec::new();
                    collect_videos(shelf, &mut items);
                    if !items.is_empty() {
                        let shelf_cont = find_continuation_token(shelf);
                        out.push(Shelf { id: format!("shelf_{}", out.len()), title, subtitle: None, items, continuation_token: shelf_cont });
                    }
                    return;
                }
            }
            for v in map.values() { collect_shelves_depth(v, out, depth + 1); }
        }
        JsonValue::Array(arr) => for i in arr { collect_shelves_depth(i, out, depth + 1); },
        _ => {}
    }
}

pub(crate) fn collect_videos(node: &JsonValue, out: &mut Vec<VideoItem>) {
    collect_videos_depth(node, out, 0)
}

fn collect_videos_depth(node: &JsonValue, out: &mut Vec<VideoItem>, depth: usize) {
    if depth >= MAX_WALK_DEPTH { return; }

    match node {
        JsonValue::Object(map) => {
            if ad_filter::is_ad_node(node) { return; }
            if let Some(tile) = map.get("tileRenderer") {
                let vid_opt = tile.path(&["onSelectCommand", "watchEndpoint", "videoId"]).and_then(JsonValue::as_str)
                    .or_else(|| {
                        tile.get("contentId")
                            .and_then(JsonValue::as_str)
                            .filter(|id| id.len() == 11 && !id.starts_with("UC") && !id.starts_with("VL") && !id.starts_with("PL"))
                    });
                if let Some(vid) = vid_opt {
                    let playlist_id = tile.path(&["onSelectCommand", "watchEndpoint", "playlistId"]).and_then(JsonValue::as_str)
                        .or_else(|| tile.path(&["onSelectCommand", "browseEndpoint", "browseId"]).and_then(JsonValue::as_str).filter(|b| b.starts_with("VL")))
                        .map(str::to_string);
                    let is_mix = playlist_id.as_deref().map(|p| p.starts_with("RD")).unwrap_or(false);
                    let meta = tile.path(&["metadata", "tileMetadataRenderer"]);
                    let title = meta.and_then(|m| m.get("title")).and_then(JsonValue::yt_text).unwrap_or_else(|| vid.to_string());
                    let mut channel_name = String::new();
                    let mut views_text = None;
                    let mut published_text = None;
                    if let Some(lines) = meta.and_then(|m| m.get("lines")).and_then(JsonValue::as_array) {
                        for (idx, line) in lines.iter().enumerate() {
                            if let Some(items) = line.path(&["lineRenderer", "items"]).and_then(JsonValue::as_array) {
                                let parts: Vec<String> = items.iter()
                                    .filter_map(|it| it.path(&["lineItemRenderer", "text"]).and_then(JsonValue::yt_text))
                                    .collect();
                                if idx == 0 && !parts.is_empty() {
                                    channel_name = parts[0].clone();
                                    if parts.len() > 1 { views_text = Some(parts[1].clone()); }
                                } else if !parts.is_empty() {
                                    if views_text.is_none() { views_text = Some(parts[0].clone()); }
                                    if parts.len() > 1 { published_text = Some(parts[1].clone()); }
                                }
                            }
                        }
                    }
                    let mut duration_text = None;
                    let mut is_live = false;
                    let mut watched_progress = 0.0f32;
                    if let Some(overlays) = tile.path(&["header", "tileHeaderRenderer", "thumbnailOverlays"]).and_then(JsonValue::as_array) {
                        for ov in overlays {
                            if let Some(ts) = ov.get("thumbnailOverlayTimeStatusRenderer") {
                                if ts.get("style").and_then(JsonValue::as_str) == Some("LIVE") { is_live = true; }
                                if let Some(t) = ts.get("text").and_then(JsonValue::yt_text) {
                                    if t.to_uppercase().contains("LIVE") || t.contains("ЭФИР") { is_live = true; }
                                    duration_text = Some(t);
                                }
                            }
                            if let Some(pct) = ov.path(&["thumbnailOverlayResumePlaybackRenderer", "percentDurationWatched"]).and_then(JsonValue::as_f64)
                                .or_else(|| ov.path(&["thumbnailOverlayProgressBarViewModel", "startPercent"]).and_then(JsonValue::as_f64))
                            {
                                watched_progress = (pct as f32 / 100.0).clamp(0.0, 1.0);
                            }
                        }
                    }
                    let real_thumb = tile.path(&["header", "tileHeaderRenderer", "thumbnail", "thumbnails"])
                        .and_then(JsonValue::as_array)
                        .and_then(|arr| arr.iter().rev().find_map(|t| t.get("url").and_then(JsonValue::as_str).filter(|u| u.starts_with("http"))))
                        .map(str::to_string);
let channel_id = tile
    .path(&["onLongPressCommand", "showMenuCommand", "menu", "menuRenderer", "items"])
                        .and_then(JsonValue::as_array)
                        .and_then(|arr| arr.iter().find_map(|it| {
                            it.path(&["menuNavigationItemRenderer", "navigationEndpoint", "browseEndpoint", "browseId"])
                                .and_then(JsonValue::as_str)
                                .filter(|id| id.starts_with("UC"))
                                .map(str::to_string)
                        }))
                        .or_else(|| {
                            tile.path(&["metadata", "tileMetadataRenderer", "lines"])
                                .and_then(JsonValue::as_array)
                                .and_then(|lines| lines.iter().find_map(|l| {
                                    l.path(&["lineRenderer", "items"]).and_then(JsonValue::as_array).and_then(|items| {
                                        items.iter().find_map(|it| {
                                            it.path(&["lineItemRenderer", "text", "runs"])
                                                .and_then(JsonValue::as_array)
                                                .and_then(|runs| runs.first())
                                                .and_then(|r| r.path(&["navigationEndpoint", "browseEndpoint", "browseId"]))
                                                .and_then(JsonValue::as_str)
                                                .map(str::to_string)
                                        })
                                    })
                                }))
                        });
                    let feedback_token = extract_feedback_token(tile);
                    push_unique(out, VideoItem {
                        video_id: vid.to_string(), title, channel_name, channel_id,
                        channel_avatar_url: None, thumbnail_url: real_thumb.unwrap_or_else(|| format!("{}{}/mqdefault.jpg", concat!("https:", "/", "/i.ytimg.", "com/vi/"), vid)),
                        duration_text, duration_secs: None, views_text, published_text,
                        is_live, is_short: false, is_mix, playlist_id, watched_progress, badges: Vec::new(),
                        feedback_token,
                    });
                }
                return;
            }
            for key in ["videoRenderer", "gridVideoRenderer", "compactVideoRenderer", "playlistVideoRenderer"] {
                if let Some(vr) = map.get(key) {
                    if let Some(vid) = vr.get("videoId").and_then(JsonValue::as_str) {
                        let title = vr.get("title").and_then(JsonValue::yt_text).unwrap_or_else(|| vid.to_string());
                        let channel_name = vr.get("ownerText").and_then(JsonValue::yt_text)
                            .or_else(|| vr.get("longBylineText").and_then(JsonValue::yt_text))
                            .or_else(|| vr.get("shortBylineText").and_then(JsonValue::yt_text))
                            .unwrap_or_default();
                        let duration_text = vr.get("lengthText").and_then(JsonValue::yt_text);
                        let views_text = vr.get("shortViewCountText").and_then(JsonValue::yt_text);
                        let published_text = vr.get("publishedTimeText").and_then(JsonValue::yt_text);
                        let is_live = duration_text.is_none() && vr.get("badges").is_some();
                        let channel_id = ["ownerText", "longBylineText", "shortBylineText"]
                            .iter()
                            .find_map(|f| {
                                vr.path(&[*f, "runs"])
                                    .and_then(JsonValue::as_array)
                                    .and_then(|runs| runs.first())
                                    .and_then(|r| r.path(&["navigationEndpoint", "browseEndpoint", "browseId"]))
                                    .and_then(JsonValue::as_str)
                                    .map(str::to_string)
                            });
                        let feedback_token = extract_feedback_token(vr);
                        push_unique(out, VideoItem {
                            video_id: vid.to_string(), title, channel_name, channel_id,
                            channel_avatar_url: None, thumbnail_url: format!("{}{}/mqdefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid),
                            duration_text, duration_secs: None, views_text, published_text,
                            is_live, is_short: false, is_mix: false, playlist_id: None, watched_progress: 0.0, badges: Vec::new(),
                            feedback_token,
                        });
                    }
                    return;
                }
            }
            if let Some(reel) = map.get("reelItemRenderer") {
                if let Some(vid) = reel.get("videoId").and_then(JsonValue::as_str) {
                    let title = reel.get("headline").and_then(JsonValue::yt_text).unwrap_or_else(|| "Shorts".into());
                    let views_text = reel.get("viewCountText").and_then(JsonValue::yt_text);
                    push_unique(out, VideoItem {
                        video_id: vid.to_string(), title, channel_name: "Shorts".into(), channel_id: None,
                        channel_avatar_url: None, thumbnail_url: format!("{}{}/mqdefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid),
                        duration_text: Some("SHORTS".into()), duration_secs: Some(60), views_text, published_text: None,
                        is_live: false, is_short: true, is_mix: false, playlist_id: None, watched_progress: 0.0, badges: Vec::new(),
                        feedback_token: extract_feedback_token(reel),
                    });
                }
                return;
            }
            if let Some(vm) = map.get("lockupViewModel") {
                if let Some(vid) = vm.get("contentId").and_then(JsonValue::as_str) {
                    if vid.len() == 11 {
                        let title = vm.path(&["metadata", "lockupMetadataViewModel", "title", "content"])
                            .and_then(JsonValue::as_str).unwrap_or(vid).to_string();
                        let channel_name = vm.path(&["metadata", "lockupMetadataViewModel", "metadata", "contentMetadataViewModel", "metadataRows"])
                            .and_then(JsonValue::as_array)
                            .and_then(|rows| rows.first())
                            .and_then(|r| r.get("metadataParts")).and_then(JsonValue::as_array)
                            .and_then(|p| p.first())
                            .and_then(|p| p.path(&["text", "content"])).and_then(JsonValue::as_str)
                            .unwrap_or_default().to_string();
                        push_unique(out, VideoItem {
                            video_id: vid.to_string(), title, channel_name, channel_id: None,
                            channel_avatar_url: None, thumbnail_url: format!("{}{}/mqdefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid),
                            duration_text: None, duration_secs: None, views_text: None, published_text: None,
                            is_live: false, is_short: false, is_mix: false, playlist_id: None, watched_progress: 0.0, badges: Vec::new(),
                            feedback_token: extract_feedback_token(vm),
                        });
                    }
                }
                return;
            }
            for v in map.values() { collect_videos_depth(v, out, depth + 1); }
        }
        JsonValue::Array(arr) => for i in arr { collect_videos_depth(i, out, depth + 1); },
        _ => {}
    }
}

fn extract_feedback_token(node: &JsonValue) -> Option<String> {
    let menu_paths: [&[&str]; 2] = [
        &["onLongPressCommand", "showMenuCommand", "menu", "menuRenderer", "items"],
        &["menu", "menuRenderer", "items"],
    ];
    for path in menu_paths.iter() {
        if let Some(arr) = node.path(path).and_then(JsonValue::as_array) {
            for item in arr {
                if let Some(tok) = item
                    .path(&["menuServiceItemRenderer", "serviceEndpoint", "feedbackEndpoint", "feedbackToken"])
                    .and_then(JsonValue::as_str)
                {
                    if !tok.is_empty() {
                        return Some(tok.to_string());
                    }
                }
            }
        }
    }
    None
}

fn push_unique(out: &mut Vec<VideoItem>, item: VideoItem) {
    if !out.iter().any(|existing| existing.video_id == item.video_id) {
        out.push(item);
    }
}

pub fn extract_codec(mime: &str) -> String {
    if let Some(pos) = mime.find("codecs=\"") {
        let rest = &mime[pos + 8..];
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
    }
    String::new()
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
                let codec = extract_codec(&mime);
                let itag = f.get("itag").and_then(JsonValue::as_u64).unwrap_or(0) as u32;
                let bitrate = f.get("bitrate").and_then(JsonValue::as_u64).unwrap_or(0);
                if mime.starts_with("video/") {
                    let h = f.get("height").and_then(JsonValue::as_u64).unwrap_or(0) as u32;
                    let w = f.get("width").and_then(JsonValue::as_u64).unwrap_or(0) as u32;
                    let ql = f.get("qualityLabel").and_then(JsonValue::as_str).map(str::to_string).unwrap_or_else(|| format!("{}p", h));
                    video_streams.push(VideoStream {
                        itag, url, mime_type: mime, codec,
                        width: w, height: h,
                        fps: f.get("fps").and_then(JsonValue::as_u64).unwrap_or(30) as u32, bitrate,
                        quality_label: ql, is_hdr: false, has_audio: key == "formats",
                    });
                } else if mime.starts_with("audio/") {
                    let is_def = f.path(&["audioTrack", "audioIsDefault"]).and_then(JsonValue::as_bool).unwrap_or(true);
                    let lang = f.path(&["audioTrack", "id"]).and_then(JsonValue::as_str).map(str::to_string);
                    audio_streams.push(AudioStream { itag, url, mime_type: mime, codec, bitrate, language: lang, is_default: is_def });
                }
            }
        }
    }
    if video_streams.is_empty() && hls.is_none() {
        let status = root.path(&["playabilityStatus", "status"]).and_then(JsonValue::as_str).unwrap_or("");
        let reason = root
            .path(&["playabilityStatus", "reason"])
            .and_then(JsonValue::as_str)
            .or_else(|| {
                root.path(&["playabilityStatus", "errorScreen", "playerErrorMessageRenderer", "reason"])
                    .and_then(JsonValue::yt_text)
                    .map(|_| "")
            });
        let full_reason = if let Some(r) = reason.filter(|r| !r.is_empty()) {
            r.to_string()
        } else if let Some(t) = root
            .path(&["playabilityStatus", "errorScreen", "playerErrorMessageRenderer", "reason"])
            .and_then(JsonValue::yt_text)
        {
            t
        } else if !status.is_empty() && status != "OK" {
            format!("Видео недоступно ({})", status)
        } else {
            "Поток воспроизведения недоступен".to_string()
        };
        return Err(rusttube_core::error::Error::Api(full_reason));
    }
    let mut captions = Vec::new();
    if let Some(tracks) = root.path(&["captions", "playerCaptionsTracklistRenderer", "captionTracks"]).and_then(JsonValue::as_array) {
        for t in tracks {
            if let (Some(u), Some(l)) = (t.get("baseUrl").and_then(JsonValue::as_str), t.get("languageCode").and_then(JsonValue::as_str)) {
                captions.push(CaptionTrack {
                    base_url: u.into(), name: t.get("name").and_then(JsonValue::yt_text).unwrap_or_else(|| l.into()),
                    language_code: l.into(),
                    is_auto_generated: t.get("kind").and_then(JsonValue::as_str) == Some("asr"),
                    is_translatable: t.get("isTranslatable").and_then(JsonValue::as_bool).unwrap_or(true),
                });
            }
        }
    }
    let length_secs = details
        .and_then(|d| d.get("lengthSeconds"))
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok())))
        .unwrap_or(0.0);
    let mf = root.path(&["microformat", "playerMicroformatRenderer"]);
    let view_count = details
        .and_then(|d| d.get("viewCount"))
        .or_else(|| mf.and_then(|m| m.get("viewCount")))
        .and_then(|v| v.as_str().and_then(parse_u64_digits).or_else(|| v.as_f64().map(|f| f as u64)));
    let publish_date = mf
        .and_then(|m| m.get("publishDate").or_else(|| m.get("uploadDate")))
        .and_then(JsonValue::as_str)
        .map(|s| s.chars().take(10).collect::<String>());
    let playback_url = root.get("playbackTracking").and_then(|p| p.get("videostatsPlaybackUrl")).and_then(|u| u.get("baseUrl")).and_then(JsonValue::as_str).map(String::from);
    let watchtime_url = root.get("playbackTracking").and_then(|p| p.get("videostatsWatchtimeUrl")).and_then(|u| u.get("baseUrl")).and_then(JsonValue::as_str).map(String::from);
    Ok(PlaybackInfo {
        video_id: video_id.into(),
        title: details.and_then(|d| d.get("title")).and_then(JsonValue::as_str).unwrap_or(video_id).into(),
        channel_name: details.and_then(|d| d.get("author")).and_then(JsonValue::as_str).unwrap_or("").into(),
        channel_id: details.and_then(|d| d.get("channelId")).and_then(JsonValue::as_str).map(str::to_string),
        channel_avatar_url: None,
        description: {
            let sd = details
                .and_then(|d| d.get("shortDescription"))
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            if !sd.trim().is_empty() {
                sd.to_string()
            } else {
                mf.and_then(|m| m.get("description"))
                    .and_then(JsonValue::yt_text)
                    .unwrap_or_default()
            }
        },
        length_secs,
        view_count,
        like_count_text: None,
        publish_date,
        is_live,
        live_info: hls.map(|h| LiveBroadcastInfo { is_live_now: is_live, concurrent_viewers: None, hls_manifest_url: Some(h), dash_manifest_url: None, live_chat_continuation: None, is_low_latency: false }),
        video_streams, audio_streams, captions,
        chapters: { let mut ch = Vec::new(); collect_chapters(root, &mut ch); if ch.is_empty() { ch = parse_chapters_from_description(details.and_then(|d| d.get("shortDescription")).and_then(JsonValue::as_str).unwrap_or("")); } ch },
        related_videos: Vec::new(),
        mix_playlist_id: Some(format!("RD{}", video_id)),
        comments_continuation: None,
        stream_user_agent: String::new(),
        stream_profile: String::new(),
        playback_url,
        watchtime_url,
        tracking_cpn: String::new(),
        storyboard: if is_live {
            None
        } else {
            root.path(&["storyboards", "playerStoryboardSpecRenderer", "spec"])
                .and_then(JsonValue::as_str)
                .and_then(StoryboardSpec::parse)
        },
    })
}

#[derive(Debug, Clone, Default)]
pub struct NextDetails {
    pub related: Vec<VideoItem>,
    pub chapters: Vec<Chapter>,
    pub comments_token: Option<String>,
    pub live_chat_token: Option<String>,
    pub view_count: Option<u64>,
    pub like_count_text: Option<String>,
    pub publish_date: Option<String>,
    pub description: Option<String>,
    pub channel_avatar_url: Option<String>,
}

fn parse_u64_digits(s: &str) -> Option<u64> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() { None } else { digits.parse::<u64>().ok() }
}

pub(crate) fn collect_primary_info(
    node: &JsonValue,
) -> (Option<u64>, Option<String>, Option<String>, Option<String>, Option<String>) {
    let mut out = (None, None, None, None, None);
    collect_primary_info_depth(node, &mut out, 0);
    out
}

fn collect_primary_info_depth(
    node: &JsonValue,
    out: &mut (Option<u64>, Option<String>, Option<String>, Option<String>, Option<String>),
    depth: usize,
) {
    if depth >= MAX_WALK_DEPTH { return; }
    match node {
        JsonValue::Object(map) => {
            if let Some(p) = map.get("videoPrimaryInfoRenderer") {
                if out.0.is_none() {
                    out.0 = p.path(&["viewCount", "videoViewCountRenderer", "viewCount"])
                        .and_then(JsonValue::yt_text)
                        .and_then(|s| parse_u64_digits(&s));
                }
                if out.2.is_none() {
                    out.2 = p.get("dateText").and_then(JsonValue::yt_text);
                }
                if out.1.is_none() {
                    if let Some(btns) = p.path(&["videoActions", "menuRenderer", "topLevelButtons"]).and_then(JsonValue::as_array) {
                        for b in btns {
                            let modern = b.path(&[
                                "segmentedLikeDislikeButtonViewModel",
                                "likeButtonViewModel",
                                "likeButtonViewModel",
                                "toggleButtonViewModel",
                                "toggleButtonViewModel",
                                "defaultButtonViewModel",
                                "buttonViewModel",
                                "title",
                            ]).and_then(JsonValue::as_str).map(String::from);
                            let legacy = b.path(&[
                                "segmentedLikeDislikeButtonRenderer",
                                "likeButton",
                                "toggleButtonRenderer",
                                "defaultText",
                            ]).and_then(JsonValue::yt_text);
                            if let Some(t) = modern.or(legacy).filter(|s| !s.is_empty()) {
                                out.1 = Some(t);
                                break;
                            }
                        }
                    }
                }
                return;
            }
            if let Some(sec) = map.get("videoSecondaryInfoRenderer") {
                let candidate = sec
                    .path(&["attributedDescription", "content"])
                    .and_then(JsonValue::as_str)
                    .map(String::from)
                    .or_else(|| sec.get("description").and_then(JsonValue::yt_text));
                if let Some(d) = candidate {
                    if !d.trim().is_empty() && out.3.as_ref().map(|cur| d.len() > cur.len()).unwrap_or(true) {
                        out.3 = Some(d);
                    }
                }
                if out.4.is_none() {
                    if let Some(url) = sec
                        .path(&["owner", "videoOwnerRenderer", "thumbnail", "thumbnails"])
                        .and_then(JsonValue::as_array)
                        .and_then(|arr| arr.last())
                        .and_then(|t| t.get("url"))
                        .and_then(JsonValue::as_str)
                    {
                        if !url.is_empty() {
                            out.4 = Some(url.to_string());
                        }
                    }
                }
            }
            if let Some(exp) = map.get("expandableVideoDescriptionBodyRenderer") {
                let candidate = exp
                    .path(&["attributedDescriptionBodyText", "content"])
                    .and_then(JsonValue::as_str)
                    .map(String::from)
                    .or_else(|| exp.get("descriptionBodyText").and_then(JsonValue::yt_text));
                if let Some(d) = candidate {
                    if !d.trim().is_empty() && out.3.as_ref().map(|cur| d.len() > cur.len()).unwrap_or(true) {
                        out.3 = Some(d);
                    }
                }
            }
            for v in map.values() {
                collect_primary_info_depth(v, out, depth + 1);
                if out.0.is_some() && out.1.is_some() && out.2.is_some() && out.3.is_some() && out.4.is_some() { return; }
            }
        }
        JsonValue::Array(arr) => {
            for i in arr {
                collect_primary_info_depth(i, out, depth + 1);
                if out.0.is_some() && out.1.is_some() && out.2.is_some() && out.3.is_some() && out.4.is_some() { return; }
            }
        }
        _ => {}
    }
}

pub fn parse_chapters_from_description(desc: &str) -> Vec<Chapter> {
    let mut out = Vec::new();
    for line in desc.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() { continue; }
        let no_open = trimmed.trim_start_matches(|c: char| c == '[' || c == '(').trim_start(); let (first, rest_raw) = match no_open.find(|c: char| c.is_whitespace() || c == ']' || c == ')') { Some(pos) => (&no_open[..pos], &no_open[pos..]), None => continue };
        
        let clean = first.trim_matches(|c: char| !c.is_ascii_digit() && c != ':');
        if let Some(secs) = parse_timestamp_secs(clean) {
            let rest = rest_raw.trim_start_matches(|c: char| c == ']' || c == ')' || c.is_whitespace()).trim_start_matches(|c: char| c == '-' || c == '—' || c == '–' || c == '|' || c == ':').trim();
            if !rest.is_empty() {
                out.push(Chapter { title: rest.to_string(), start_secs: secs, thumbnail_url: None });
            }
        }
    }
    if out.len() >= 2 { out } else { Vec::new() }
}

fn parse_timestamp_secs(s: &str) -> Option<f64> {
    let nums: Vec<u64> = s.split(':').map(|p| p.parse::<u64>().ok()).collect::<Option<Vec<_>>>()?;
    match nums.len() {
        2 if nums[1] < 60 => Some((nums[0] * 60 + nums[1]) as f64),
        3 if nums[1] < 60 && nums[2] < 60 => Some((nums[0] * 3600 + nums[1] * 60 + nums[2]) as f64),
        _ => None,
    }
}

pub(crate) fn collect_chapters(node: &JsonValue, out: &mut Vec<Chapter>) {
    collect_chapters_depth(node, out, 0)
}

fn collect_chapters_depth(node: &JsonValue, out: &mut Vec<Chapter>, depth: usize) {
    if depth >= MAX_WALK_DEPTH { return; }

    match node {
        JsonValue::Object(map) => {
            if let Some(cm) = map.get("chapterRenderer").or_else(|| map.get("macroMarkersListItemRenderer")) {
                if let Some(secs) = cm.get("timeRangeStartMillis").and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))).map(|ms| ms / 1000.0).or_else(|| cm.get("timeDescription").and_then(JsonValue::yt_text).and_then(|s| parse_timestamp_secs(s.trim()))) {
                    let title = cm.get("title").and_then(JsonValue::yt_text).unwrap_or_default();
                    if !title.is_empty() {
                        let thumbnail_url = cm.path(&["thumbnail", "thumbnails"]).and_then(JsonValue::as_array).and_then(|arr| arr.first()).and_then(|t| t.get("url")).and_then(JsonValue::as_str).map(str::to_string); out.push(Chapter { title, start_secs: secs, thumbnail_url });
                    }
                }
                return;
            }
            for v in map.values() { collect_chapters_depth(v, out, depth + 1); }
        }
        JsonValue::Array(arr) => for i in arr { collect_chapters_depth(i, out, depth + 1); },
        _ => {}
    }
}

pub(crate) fn find_continuation_token(node: &JsonValue) -> Option<String> {
    find_continuation_token_depth(node, 0)
}

fn find_continuation_token_depth(node: &JsonValue, depth: usize) -> Option<String> {
    if depth >= MAX_WALK_DEPTH { return None; }

    match node {
        JsonValue::Object(map) => {
            if let Some(ci) = map.get("continuationItemRenderer") {
                if let Some(tok) = ci.path(&["continuationEndpoint", "continuationCommand", "token"]).and_then(JsonValue::as_str) {
                    return Some(tok.to_string());
                }
            }
            if let Some(tok) = node.path(&["nextContinuationData", "continuation"]).and_then(JsonValue::as_str) {
                return Some(tok.to_string());
            }
            if let Some(tok) = node.path(&["continuationCommand", "token"]).and_then(JsonValue::as_str) {
                return Some(tok.to_string());
            }
            for v in map.values() {
                if let Some(t) = find_continuation_token_depth(v, depth + 1) { return Some(t); }
            }
            None
        }
        JsonValue::Array(arr) => {
            for i in arr {
                if let Some(t) = find_continuation_token_depth(i, depth + 1) { return Some(t); }
            }
            None
        }
        _ => None,
    }
}

fn find_section_continuation(node: &JsonValue) -> Option<String> {
    find_section_continuation_depth(node, 0)
}

fn find_section_continuation_depth(node: &JsonValue, depth: usize) -> Option<String> {
    if depth >= MAX_WALK_DEPTH { return None; }

    match node {
        JsonValue::Object(map) => {
            for sec_key in ["sectionListRenderer", "sectionListContinuation", "richGridRenderer", "tvSurfaceContentRenderer"] {
                if let Some(sec) = map.get(sec_key) {
                    if let Some(conts) = sec.get("continuations") {
                        if let Some(t) = find_continuation_token(conts) {
                            return Some(t);
                        }
                    }
                    if let Some(contents) = sec.get("contents").and_then(JsonValue::as_array) {
                        for item in contents.iter().rev() {
                            if item.get("continuationItemRenderer").is_some() {
                                if let Some(t) = find_continuation_token(item) {
                                    return Some(t);
                                }
                            }
                        }
                    }
                }
            }
            for v in map.values() {
                if let Some(t) = find_section_continuation_depth(v, depth + 1) { return Some(t); }
            }
            None
        }
        JsonValue::Array(arr) => {
            for i in arr {
                if let Some(t) = find_section_continuation_depth(i, depth + 1) { return Some(t); }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn find_continuation_for(node: &JsonValue, hint: &str) -> Option<String> {
    find_continuation_for_depth(node, hint, 0)
}

fn find_continuation_for_depth(node: &JsonValue, hint: &str, depth: usize) -> Option<String> {
    if depth >= MAX_WALK_DEPTH { return None; }

    match node {
        JsonValue::Object(map) => {
            if hint == "comment" {
                if let Some(panel) = map.get("engagementPanelSectionListRenderer") {
                    if panel.get("panelIdentifier").and_then(JsonValue::as_str) == Some("engagement-panel-comments-section") {
                        return find_continuation_token(panel);
                    }
                    return None;
                }
                if let Some(ep) = map.get("engagementPanels") {
                    return find_continuation_for_depth(ep, hint, depth + 1);
                }
            } else if let Some(tok) = node.path(&["continuationCommand", "token"]).and_then(JsonValue::as_str) {
                return Some(tok.to_string());
            }
            for v in map.values() {
                if let Some(t) = find_continuation_for_depth(v, hint, depth + 1) { return Some(t); }
            }
            None
        }
        JsonValue::Array(arr) => {
            for i in arr {
                if let Some(t) = find_continuation_for_depth(i, hint, depth + 1) { return Some(t); }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn find_live_chat_token(node: &JsonValue) -> Option<String> {
    find_live_chat_token_depth(node, 0)
}

fn find_live_chat_token_depth(node: &JsonValue, depth: usize) -> Option<String> {
    if depth >= MAX_WALK_DEPTH { return None; }

    match node {
        JsonValue::Object(map) => {
            for k in ["invalidationContinuationData", "timedContinuationData", "reloadContinuationData"] {
                if let Some(tok) = map.get(k).and_then(|d| d.get("continuation")).and_then(JsonValue::as_str) {
                    return Some(tok.to_string());
                }
            }
            for v in map.values() {
                if let Some(t) = find_live_chat_token_depth(v, depth + 1) { return Some(t); }
            }
            None
        }
        JsonValue::Array(arr) => {
            for i in arr {
                if let Some(t) = find_live_chat_token_depth(i, depth + 1) { return Some(t); }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn collect_comments(node: &JsonValue, out: &mut Vec<CommentItem>) {
    collect_comments_depth(node, out, 0)
}

fn collect_comments_depth(node: &JsonValue, out: &mut Vec<CommentItem>, depth: usize) {
    if depth >= MAX_WALK_DEPTH { return; }

    match node {
        JsonValue::Object(map) => {
            if let Some(cp) = map.get("commentEntityPayload") {
                let author = cp.path(&["author", "displayName"]).and_then(JsonValue::as_str).unwrap_or("Пользователь").to_string();
                let text = cp.path(&["properties", "content", "content"]).and_then(JsonValue::as_str).unwrap_or("").to_string();
                let published = cp.path(&["properties", "publishedTime"]).and_then(JsonValue::as_str).unwrap_or("").to_string();
                let likes = cp.path(&["toolbar", "likeCountNotliked"]).and_then(JsonValue::as_str).unwrap_or("").to_string();
                if !text.is_empty() {
                    out.push(CommentItem { author, text, published_text: published, likes_text: likes });
                }
                return;
            }
            if let Some(cr) = map.get("commentRenderer") {
                let author = cr.get("authorText").and_then(JsonValue::yt_text).unwrap_or_else(|| "Пользователь".into());
                let text = cr.get("contentText").and_then(JsonValue::yt_text).unwrap_or_default();
                let published = cr.get("publishedTimeText").and_then(JsonValue::yt_text).unwrap_or_default();
                let likes = cr.get("voteCount").and_then(JsonValue::yt_text).unwrap_or_default();
                if !text.is_empty() {
                    out.push(CommentItem { author, text, published_text: published, likes_text: likes });
                }
                return;
            }
            for v in map.values() { collect_comments_depth(v, out, depth + 1); }
        }
        JsonValue::Array(arr) => for i in arr { collect_comments_depth(i, out, depth + 1); },
        _ => {}
    }
}

pub(crate) fn collect_live_chat(node: &JsonValue, out: &mut Vec<LiveChatMessage>) {
    collect_live_chat_depth(node, out, 0)
}

fn collect_live_chat_depth(node: &JsonValue, out: &mut Vec<LiveChatMessage>, depth: usize) {
    if depth >= MAX_WALK_DEPTH { return; }

    match node {
        JsonValue::Object(map) => {
            if let Some(msg) = map.get("liveChatTextMessageRenderer") {
                let author = msg.get("authorName").and_then(JsonValue::yt_text).unwrap_or_else(|| "Зритель".into());
                let text = msg.get("message").and_then(JsonValue::yt_text).unwrap_or_default();
                let ts = msg.get("timestampText").and_then(JsonValue::yt_text).unwrap_or_default();
                if !text.is_empty() {
                    out.push(LiveChatMessage { author, message: text, timestamp_text: ts, is_moderator: false });
                }
                return;
            }
            for v in map.values() { collect_live_chat_depth(v, out, depth + 1); }
        }
        JsonValue::Array(arr) => for i in arr { collect_live_chat_depth(i, out, depth + 1); },
        _ => {}
    }
}
