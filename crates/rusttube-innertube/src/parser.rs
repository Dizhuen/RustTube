//! InnerTube JSON response parsers for feeds, shelves, videos, players, chapters, comments, and live chat.

const MAX_WALK_DEPTH: usize = 48;

use crate::ad_filter;
use rusttube_core::error::Result;
use rusttube_core::i18n::Language;
use rusttube_core::json::JsonValue;
use rusttube_core::models::{
    AudioStream, CaptionTrack, CategoryChip, ChannelPage, Chapter, CommentItem, FeedPage,
    LiveBroadcastInfo, LiveChatMessage, PlaybackInfo, Playlist, Shelf, StoryboardSpec,
    SubscribedChannel, VideoItem,
    VideoStream,
};

pub(crate) fn normalize_yt_url(u: &str) -> String {
    let trimmed = u.trim();
    if trimmed.starts_with("//") {
        format!("https:{}", trimmed)
    } else {
        trimmed.to_string()
    }
}

fn extract_thumb_from_array(arr: &[JsonValue]) -> Option<String> {
    arr.iter()
        .rev()
        .find_map(|t| {
            t.get("url")
                .and_then(JsonValue::as_str)
                .filter(|u| u.starts_with("http") || u.starts_with("//"))
                .map(normalize_yt_url)
        })
}

fn extract_largest_thumb(node: &JsonValue) -> Option<String> {
    if let Some(arr) = node.get("thumbnails").and_then(JsonValue::as_array) {
        if let Some(u) = extract_thumb_from_array(arr) {
            return Some(u);
        }
        // Nested thumbnails array (e.g. playlistRenderer.thumbnails: [{ thumbnails: [...] }])
        for inner in arr {
            if let Some(sub) = inner.get("thumbnails").and_then(JsonValue::as_array) {
                if let Some(u) = extract_thumb_from_array(sub) {
                    return Some(u);
                }
            }
        }
    }
    if let Some(arr) = node.get("sources").and_then(JsonValue::as_array) {
        if let Some(u) = extract_thumb_from_array(arr) {
            return Some(u);
        }
    }
    None
}

fn extract_channel_avatar(node: &JsonValue) -> Option<String> {
    node.path(&["channelThumbnailSupportedRenderers", "channelThumbnailWithLinkRenderer", "thumbnail"])
        .and_then(extract_largest_thumb)
        .or_else(|| node.path(&["channelThumbnail"]).and_then(extract_largest_thumb))
        .or_else(|| node.path(&["decoratedAvatarViewModel", "avatar", "avatarViewModel", "image"]).and_then(extract_largest_thumb))
        .or_else(|| node.path(&["avatar", "decoratedAvatarViewModel", "avatar", "avatarViewModel", "image"]).and_then(extract_largest_thumb))
        .or_else(|| node.path(&["image", "decoratedAvatarViewModel", "avatar", "avatarViewModel", "image"]).and_then(extract_largest_thumb))
        .or_else(|| node.path(&["avatar", "avatarViewModel", "image"]).and_then(extract_largest_thumb))
        .or_else(|| node.path(&["avatar"]).and_then(extract_largest_thumb))
        .or_else(|| node.path(&["image"]).and_then(extract_largest_thumb))
}

fn extract_watched_progress(overlays: Option<&JsonValue>) -> f32 {
    let arr = match overlays.and_then(JsonValue::as_array) {
        Some(a) => a,
        None => return 0.0,
    };
    for ov in arr {
        if let Some(pct) = ov
            .path(&["thumbnailOverlayResumePlaybackRenderer", "percentDurationWatched"])
            .and_then(JsonValue::as_f64)
            .or_else(|| {
                ov.path(&["thumbnailOverlayProgressBarViewModel", "startPercent"])
                    .and_then(JsonValue::as_f64)
            })
            .or_else(|| {
                ov.path(&["thumbnailOverlayProgressBarViewModel", "percentDurationWatched"])
                    .and_then(JsonValue::as_f64)
            })
            .or_else(|| {
                ov.path(&["thumbnailBottomOverlayViewModel", "progressBar", "thumbnailOverlayProgressBarViewModel", "startPercent"])
                    .and_then(JsonValue::as_f64)
            })
            .or_else(|| {
                ov.path(&["thumbnailBottomOverlayViewModel", "progressBar", "thumbnailOverlayProgressBarViewModel", "percentDurationWatched"])
                    .and_then(JsonValue::as_f64)
            })
        {
            return (pct as f32 / 100.0).clamp(0.0, 1.0);
        }
    }
    0.0
}

fn extract_byline_channel_id(node: &JsonValue, fields: &[&str]) -> Option<String> {
    for f in fields {
        if let Some(cid) = node
            .path(&[*f, "runs"])
            .and_then(JsonValue::as_array)
            .and_then(|runs| {
                runs.iter().find_map(|r| {
                    r.path(&["navigationEndpoint", "browseEndpoint", "browseId"])
                        .and_then(JsonValue::as_str)
                        .filter(|id| id.starts_with("UC"))
                        .map(str::to_string)
                })
            })
        {
            return Some(cid);
        }
    }
    None
}

fn clean_meta_segment(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(['•', '·', '∙', '|'])
        .trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn split_clean_meta_parts(raw: &str) -> Vec<String> {
    raw.split(['•', '·', '∙'])
        .filter_map(clean_meta_segment)
        .collect()
}

fn assign_row_metadata(
    row_idx: usize,
    raw_parts: &[String],
    channel_name: &mut String,
    views_text: &mut Option<String>,
    published_text: &mut Option<String>,
) {
    let mut parts: Vec<String> = Vec::new();
    for raw in raw_parts {
        parts.extend(split_clean_meta_parts(raw));
    }
    if parts.is_empty() {
        return;
    }
    let mut iter = parts.into_iter();
    if row_idx == 0 && channel_name.is_empty() {
        if let Some(ch) = iter.next() {
            *channel_name = ch;
        }
    }
    for seg in iter {
        if views_text.is_none() {
            *views_text = Some(seg);
        } else if published_text.is_none() {
            *published_text = Some(seg);
        }
    }
}

fn strip_vl_prefix(pid: &str) -> String {
    if let Some(stripped) = pid.strip_prefix("VL") {
        stripped.to_string()
    } else {
        pid.to_string()
    }
}

#[allow(dead_code)]
pub(crate) fn ensure_default_chips(feed: &mut FeedPage, lang: Language) {
    if !feed.chips.is_empty() { return; }
    let s = rusttube_core::i18n::strings(lang);
    let names = [s.chip_all, s.nav_music, "Игры", s.chip_live, s.chip_mixes, "Новости", "Спорт"];
    for (i, &t) in names.iter().enumerate() {
        feed.chips.push(CategoryChip { title: t.into(), browse_params: None, selected: i == 0 });
    }
}

fn push_subscribed_channel_cap(
    out: &mut Vec<SubscribedChannel>,
    channel_id: String,
    name: String,
    avatar_url: Option<String>,
    cap: usize,
) {
    if !channel_id.starts_with("UC") || name.trim().is_empty() {
        return;
    }
    if let Some(existing) = out.iter_mut().find(|c| c.channel_id == channel_id) {
        if existing.avatar_url.is_none() && avatar_url.is_some() {
            existing.avatar_url = avatar_url;
        }
        return;
    }
    if out.len() < cap {
        out.push(SubscribedChannel { channel_id, name, avatar_url });
    }
}

fn push_subscribed_channel(
    out: &mut Vec<SubscribedChannel>,
    channel_id: String,
    name: String,
    avatar_url: Option<String>,
) {
    push_subscribed_channel_cap(out, channel_id, name, avatar_url, 24);
}

pub(crate) fn collect_subscribed_channels_all(node: &JsonValue) -> Vec<SubscribedChannel> {
    let mut out = Vec::new();
    collect_subscribed_channels_depth_cap(node, &mut out, 0, 250);
    out
}

fn collect_subscribed_channels_depth(node: &JsonValue, out: &mut Vec<SubscribedChannel>, depth: usize) {
    collect_subscribed_channels_depth_cap(node, out, depth, 24);
}

fn collect_subscribed_channels_depth_cap(node: &JsonValue, out: &mut Vec<SubscribedChannel>, depth: usize, cap: usize) {
    if depth >= MAX_WALK_DEPTH || out.len() >= cap {
        return;
    }
    match node {
        JsonValue::Object(map) => {
            if ad_filter::is_ad_node(node) {
                return;
            }
            for key in ["channelRenderer", "gridChannelRenderer"] {
                if let Some(cr) = map.get(key) {
                    if let Some(cid) = cr.get("channelId").and_then(JsonValue::as_str) {
                        let name = cr.get("title").and_then(JsonValue::yt_text).unwrap_or_default();
                        let av = cr.get("thumbnail").and_then(extract_largest_thumb);
                        push_subscribed_channel_cap(out, cid.to_string(), name, av, cap);
                    }
                }
            }
            for key in ["avatarLockupRenderer", "avatarLockup"] {
                if let Some(al) = map.get(key) {
                    let cid = al
                        .path(&["navigationEndpoint", "browseEndpoint", "browseId"])
                        .or_else(|| al.path(&["onSelectCommand", "browseEndpoint", "browseId"]))
                        .or_else(|| al.path(&["endpoint", "browseEndpoint", "browseId"]))
                        .and_then(JsonValue::as_str)
                        .filter(|id| id.starts_with("UC"));
                    if let Some(cid) = cid {
                        let name = al.get("title").and_then(JsonValue::yt_text).unwrap_or_default();
                        let av = al
                            .get("thumbnail")
                            .and_then(extract_largest_thumb)
                            .or_else(|| extract_channel_avatar(al));
                        push_subscribed_channel_cap(out, cid.to_string(), name, av, cap);
                    }
                }
            }
            if let Some(tile) = map.get("tileRenderer") {
                if let Some(cid) = tile
                    .path(&["onSelectCommand", "browseEndpoint", "browseId"])
                    .and_then(JsonValue::as_str)
                    .filter(|id| id.starts_with("UC"))
                {
                    let name = tile
                        .path(&["metadata", "tileMetadataRenderer", "title"])
                        .and_then(JsonValue::yt_text)
                        .unwrap_or_default();
                    let av = tile
                        .path(&["header", "tileHeaderRenderer", "thumbnail"])
                        .and_then(extract_largest_thumb)
                        .or_else(|| tile.path(&["header", "tileHeaderRenderer"]).and_then(extract_channel_avatar));
                    push_subscribed_channel_cap(out, cid.to_string(), name, av, cap);
                }
            }
            for v in map.values() {
                collect_subscribed_channels_depth_cap(v, out, depth + 1, cap);
            }
        }
        JsonValue::Array(arr) => {
            for item in arr {
                collect_subscribed_channels_depth_cap(item, out, depth + 1, cap);
            }
        }
        _ => {}
    }
}

pub fn parse_feed_page(root: &JsonValue) -> FeedPage {
    if root.get("error").is_some() {
        return FeedPage {
            chips: Vec::new(),
            shelves: Vec::new(),
            continuation_token: None,
            subscribed_channels: Vec::new(),
        };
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
    let mut subscribed_channels = Vec::new();
    collect_subscribed_channels_depth(container, &mut subscribed_channels, 0);
    for sh in &shelves {
        for it in &sh.items {
            if let Some(ref cid) = it.channel_id {
                push_subscribed_channel(
                    &mut subscribed_channels,
                    cid.clone(),
                    it.channel_name.clone(),
                    it.channel_avatar_url.clone(),
                );
            }
        }
    }
    let continuation_token = find_section_continuation(root).or_else(|| find_continuation_token(root));
    FeedPage { chips, shelves, continuation_token, subscribed_channels }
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
            if let Some(tr) = map.get("tabRenderer") {
                if tr.get("selected").and_then(JsonValue::as_bool) == Some(false) {
                    return;
                }
            }
            if let Some(tile) = map.get("tileRenderer") {
                let raw_pl = tile
                    .path(&["onSelectCommand", "watchEndpoint", "playlistId"])
                    .and_then(JsonValue::as_str)
                    .or_else(|| {
                        tile.path(&["onSelectCommand", "browseEndpoint", "browseId"])
                            .and_then(JsonValue::as_str)
                            .filter(|b| b.starts_with("VL") || b.starts_with("PL") || b.starts_with("OLAK"))
                    })
                    .map(strip_vl_prefix);
                let reel_vid = tile
                    .path(&["onSelectCommand", "reelWatchEndpoint", "videoId"])
                    .and_then(JsonValue::as_str)
                    .map(str::to_string);
                let is_reel_tile = reel_vid.is_some();
                let vid_opt = tile
                    .path(&["onSelectCommand", "watchEndpoint", "videoId"])
                    .and_then(JsonValue::as_str)
                    .map(str::to_string)
                    .or(reel_vid)
                    .or_else(|| {
                        tile.get("contentId")
                            .and_then(JsonValue::as_str)
                            .filter(|id| id.len() == 11 && !id.starts_with("UC") && !id.starts_with("VL") && !id.starts_with("PL"))
                            .map(str::to_string)
                    })
                    .or_else(|| raw_pl.as_ref().map(|p| format!("pl:{}", p)));
                if let Some(vid) = vid_opt {
                    let playlist_id = raw_pl;
                    let is_mix = playlist_id.as_deref().map(|p| p.starts_with("RD")).unwrap_or(false);
                    let meta = tile.path(&["metadata", "tileMetadataRenderer"]);
                    let title = meta.and_then(|m| m.get("title")).and_then(JsonValue::yt_text).unwrap_or_else(|| vid.clone());
                    let mut channel_name = String::new();
                    let mut views_text = None;
                    let mut published_text = None;
                    if let Some(lines) = meta.and_then(|m| m.get("lines")).and_then(JsonValue::as_array) {
                        for (idx, line) in lines.iter().enumerate() {
                            if let Some(items) = line.path(&["lineRenderer", "items"]).and_then(JsonValue::as_array) {
                                let parts: Vec<String> = items.iter()
                                    .filter_map(|it| it.path(&["lineItemRenderer", "text"]).and_then(JsonValue::yt_text))
                                    .collect();
                                assign_row_metadata(idx, &parts, &mut channel_name, &mut views_text, &mut published_text);
                            }
                        }
                    }
                    let mut duration_text = None;
                    let mut is_live = false;
                    let overlays = tile.path(&["header", "tileHeaderRenderer", "thumbnailOverlays"]);
                    let watched_progress = extract_watched_progress(overlays);
                    if let Some(ov_arr) = overlays.and_then(JsonValue::as_array) {
                        for ov in ov_arr {
                            if let Some(ts) = ov.get("thumbnailOverlayTimeStatusRenderer") {
                                if ts.get("style").and_then(JsonValue::as_str) == Some("LIVE") { is_live = true; }
                                if let Some(t) = ts.get("text").and_then(JsonValue::yt_text) {
                                    if t.to_uppercase().contains("LIVE") || t.contains("ЭФИР") { is_live = true; }
                                    duration_text = Some(t);
                                }
                            }
                        }
                    }
                    let real_thumb = tile.path(&["header", "tileHeaderRenderer", "thumbnail"])
                        .and_then(extract_largest_thumb);
                    let channel_avatar_url = tile
                        .path(&["header", "tileHeaderRenderer"])
                        .and_then(extract_channel_avatar)
                        .or_else(|| meta.and_then(extract_channel_avatar))
                        .or_else(|| extract_channel_avatar(tile));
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
                            meta.and_then(|m| m.get("lines"))
                                .and_then(JsonValue::as_array)
                                .and_then(|lines| lines.iter().find_map(|l| {
                                    l.path(&["lineRenderer", "items"]).and_then(JsonValue::as_array).and_then(|items| {
                                        items.iter().find_map(|it| {
                                            it.path(&["lineItemRenderer", "text", "runs"])
                                                .and_then(JsonValue::as_array)
                                                .and_then(|runs| runs.first())
                                                .and_then(|r| r.path(&["navigationEndpoint", "browseEndpoint", "browseId"]))
                                                .and_then(JsonValue::as_str)
                                                .filter(|id| id.starts_with("UC"))
                                                .map(str::to_string)
                                        })
                                    })
                                }))
                        })
                        .or_else(|| {
                            tile.path(&["header", "tileHeaderRenderer", "onSelectCommand", "browseEndpoint", "browseId"])
                                .and_then(JsonValue::as_str)
                                .filter(|id| id.starts_with("UC"))
                                .map(str::to_string)
                        });
                    let feedback_token = extract_feedback_token(tile);
                    let fallback_thumb = if vid.len() == 11 {
                        if is_reel_tile {
                            format!("{}{}/oardefault.jpg", concat!("https:", "/", "/i.ytimg.", "com/vi/"), vid)
                        } else {
                            format!("{}{}/mqdefault.jpg", concat!("https:", "/", "/i.ytimg.", "com/vi/"), vid)
                        }
                    } else {
                        String::new()
                    };
                    if is_reel_tile && duration_text.is_none() {
                        duration_text = Some("SHORTS".into());
                    }
                    push_unique(out, VideoItem {
                        video_id: vid, title, channel_name, channel_id,
                        channel_avatar_url, thumbnail_url: real_thumb.unwrap_or(fallback_thumb),
                        duration_text, duration_secs: if is_reel_tile { Some(60) } else { None }, views_text, published_text,
                        is_live, is_short: is_reel_tile, is_mix, playlist_id, watched_progress, badges: Vec::new(),
                        feedback_token,
                    });
                }
                return;
            }
            if let Some(pvr) = map.get("playlistPanelVideoRenderer") {
                if let Some(vid) = pvr.get("videoId").and_then(JsonValue::as_str) {
                    let title = pvr.get("title").and_then(JsonValue::yt_text).unwrap_or_else(|| vid.to_string());
                    let channel_name = pvr.get("longBylineText").and_then(JsonValue::yt_text)
                        .or_else(|| pvr.get("shortBylineText").and_then(JsonValue::yt_text))
                        .unwrap_or_default();
                    let channel_id = extract_byline_channel_id(pvr, &["longBylineText", "shortBylineText"]);
                    let duration_text = pvr.get("lengthText").and_then(JsonValue::yt_text);
                    let thumbnail_url = pvr.get("thumbnail")
                        .and_then(extract_largest_thumb)
                        .unwrap_or_else(|| format!("{}{}/mqdefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid));
                    let watched_progress = extract_watched_progress(pvr.get("thumbnailOverlays"));
                    let is_live = duration_text.as_deref().map(|d| d.to_uppercase().contains("LIVE") || d.contains("ЭФИР")).unwrap_or(false);
                    push_unique(out, VideoItem {
                        video_id: vid.to_string(), title, channel_name, channel_id,
                        channel_avatar_url: None, thumbnail_url,
                        duration_text, duration_secs: None, views_text: None, published_text: None,
                        is_live, is_short: false, is_mix: false, playlist_id: None, watched_progress,
                        badges: Vec::new(), feedback_token: extract_feedback_token(pvr),
                    });
                }
                return;
            }
            for key in ["radioRenderer", "compactRadioRenderer"] {
                if let Some(rr) = map.get(key) {
                    if let Some(pid_raw) = rr.get("playlistId").and_then(JsonValue::as_str) {
                        let pid = strip_vl_prefix(pid_raw);
                        let seed_vid = rr
                            .path(&["navigationEndpoint", "watchEndpoint", "videoId"])
                            .and_then(JsonValue::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("pl:{}", pid));
                        let title = rr.get("title").and_then(JsonValue::yt_text).unwrap_or_else(|| "Джем YouTube".into());
                        let channel_name = rr.get("longBylineText").and_then(JsonValue::yt_text)
                            .or_else(|| rr.get("shortBylineText").and_then(JsonValue::yt_text))
                            .unwrap_or_else(|| "Джем YouTube".into());
                        let duration_text = rr.get("videoCountText").and_then(JsonValue::yt_text)
                            .or_else(|| rr.get("videoCountShortText").and_then(JsonValue::yt_text));
                        let thumbnail_url = rr.get("thumbnail").and_then(extract_largest_thumb)
                            .or_else(|| extract_largest_thumb(rr))
                            .unwrap_or_else(|| {
                                if seed_vid.len() == 11 {
                                    format!("{}{}/mqdefault.jpg", concat!("https", "://i.ytimg.com/vi/"), seed_vid)
                                } else {
                                    String::new()
                                }
                            });
                        push_unique(out, VideoItem {
                            video_id: seed_vid, title, channel_name, channel_id: None,
                            channel_avatar_url: None, thumbnail_url,
                            duration_text, duration_secs: None, views_text: None, published_text: None,
                            is_live: false, is_short: false, is_mix: true, playlist_id: Some(pid),
                            watched_progress: 0.0, badges: Vec::new(), feedback_token: extract_feedback_token(rr),
                        });
                    }
                    return;
                }
            }
            for key in ["playlistRenderer", "gridPlaylistRenderer"] {
                if let Some(pr) = map.get(key) {
                    if let Some(pid_raw) = pr.get("playlistId").and_then(JsonValue::as_str) {
                        let pid = strip_vl_prefix(pid_raw);
                        let seed_vid = pr
                            .path(&["navigationEndpoint", "watchEndpoint", "videoId"])
                            .and_then(JsonValue::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("pl:{}", pid));
                        let title = pr.get("title").and_then(JsonValue::yt_text).unwrap_or_else(|| pid.clone());
                        let channel_name = pr.get("longBylineText").and_then(JsonValue::yt_text)
                            .or_else(|| pr.get("shortBylineText").and_then(JsonValue::yt_text))
                            .unwrap_or_default();
                        let channel_id = extract_byline_channel_id(pr, &["longBylineText", "shortBylineText"]);
                        let duration_text = pr.get("videoCountText").and_then(JsonValue::yt_text)
                            .or_else(|| pr.get("videoCountShortText").and_then(JsonValue::yt_text))
                            .or_else(|| pr.get("videoCount").and_then(JsonValue::as_str).map(|c| format!("{} видео", c)));
                        let thumbnail_url = pr.get("thumbnail").and_then(extract_largest_thumb)
                            .or_else(|| extract_largest_thumb(pr))
                            .unwrap_or_else(|| {
                                if seed_vid.len() == 11 {
                                    format!("{}{}/mqdefault.jpg", concat!("https", "://i.ytimg.com/vi/"), seed_vid)
                                } else {
                                    String::new()
                                }
                            });
                        let is_mix = pid.starts_with("RD");
                        push_unique(out, VideoItem {
                            video_id: seed_vid, title, channel_name, channel_id,
                            channel_avatar_url: None, thumbnail_url,
                            duration_text, duration_secs: None, views_text: None, published_text: None,
                            is_live: false, is_short: false, is_mix, playlist_id: Some(pid),
                            watched_progress: 0.0, badges: Vec::new(), feedback_token: extract_feedback_token(pr),
                        });
                    }
                    return;
                }
            }
            for key in ["channelRenderer", "gridChannelRenderer"] {
                if let Some(cr) = map.get(key) {
                    if let Some(cid) = cr.get("channelId").and_then(JsonValue::as_str) {
                        let title = cr.get("title").and_then(JsonValue::yt_text).unwrap_or_else(|| cid.to_string());
                        let thumbnail_url = cr.get("thumbnail").and_then(extract_largest_thumb).unwrap_or_default();
                        let sub_text = cr.get("subscriberCountText").and_then(JsonValue::yt_text);
                        let vid_text = cr.get("videoCountText").and_then(JsonValue::yt_text);
                        let views_text = match (sub_text, vid_text) {
                            (Some(s), Some(v)) if s.starts_with('@') => Some(format!("{} • {}", s, v)),
                            (Some(s), _) => Some(s),
                            (None, Some(v)) => Some(v),
                            (None, None) => None,
                        };
                        let channel_avatar_url = if thumbnail_url.is_empty() { None } else { Some(thumbnail_url.clone()) };
                        push_unique(out, VideoItem {
                            video_id: format!("ch:{}", cid),
                            title: title.clone(),
                            channel_name: title,
                            channel_id: Some(cid.to_string()),
                            channel_avatar_url,
                            thumbnail_url,
                            duration_text: Some("КАНАЛ".into()),
                            duration_secs: None,
                            views_text,
                            published_text: None,
                            is_live: false,
                            is_short: false,
                            is_mix: false,
                            playlist_id: None,
                            watched_progress: 0.0,
                            badges: Vec::new(),
                            feedback_token: None,
                        });
                    }
                    return;
                }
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
                        let mut views_text = vr.get("shortViewCountText").and_then(JsonValue::yt_text)
                            .or_else(|| vr.get("viewCountText").and_then(JsonValue::yt_text))
                            .and_then(|t| clean_meta_segment(&t));
                        let mut published_text = vr.get("publishedTimeText").and_then(JsonValue::yt_text)
                            .and_then(|t| clean_meta_segment(&t));
                        // Split combined "views • date" strings if present in views_text
                        if published_text.is_none() {
                            if let Some(ref vt) = views_text.clone() {
                                let split = split_clean_meta_parts(vt);
                                if split.len() >= 2 {
                                    views_text = Some(split[0].clone());
                                    published_text = Some(split[1].clone());
                                }
                            }
                        }
                        // playlistVideoRenderer often carries views & publish date in videoInfo.runs
                        if (views_text.is_none() || published_text.is_none()) && vr.get("videoInfo").is_some() {
                            if let Some(vi) = vr.get("videoInfo").and_then(JsonValue::yt_text) {
                                for seg in split_clean_meta_parts(&vi) {
                                    if views_text.is_none() {
                                        views_text = Some(seg);
                                    } else if published_text.is_none() {
                                        published_text = Some(seg);
                                    }
                                }
                            }
                        }
                        let is_live = (duration_text.is_none() && vr.get("badges").is_some())
                            || duration_text.as_deref().map(|d| d.to_uppercase().contains("LIVE") || d.contains("ЭФИР")).unwrap_or(false);
                        let channel_id = extract_byline_channel_id(vr, &["ownerText", "longBylineText", "shortBylineText"]);
                        let channel_avatar_url = extract_channel_avatar(vr);
                        let thumbnail_url = vr.get("thumbnail")
                            .and_then(extract_largest_thumb)
                            .unwrap_or_else(|| format!("{}{}/mqdefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid));
                        let watched_progress = extract_watched_progress(vr.get("thumbnailOverlays"));
                        let feedback_token = extract_feedback_token(vr);
                        push_unique(out, VideoItem {
                            video_id: vid.to_string(), title, channel_name, channel_id,
                            channel_avatar_url, thumbnail_url,
                            duration_text, duration_secs: None, views_text, published_text,
                            is_live, is_short: false, is_mix: false, playlist_id: None, watched_progress, badges: Vec::new(),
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
                    let thumbnail_url = reel.get("thumbnail").and_then(extract_largest_thumb)
                        .unwrap_or_else(|| format!("{}{}/oardefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid));
                    push_unique(out, VideoItem {
                        video_id: vid.to_string(), title, channel_name: "Shorts".into(), channel_id: None,
                        channel_avatar_url: None, thumbnail_url,
                        duration_text: Some("SHORTS".into()), duration_secs: Some(60), views_text, published_text: None,
                        is_live: false, is_short: true, is_mix: false, playlist_id: None, watched_progress: 0.0, badges: Vec::new(),
                        feedback_token: extract_feedback_token(reel),
                    });
                }
                return;
            }
            if let Some(sl) = map.get("shortsLockupViewModel") {
                let vid = sl
                    .path(&["onTap", "innertubeCommand", "reelWatchEndpoint", "videoId"])
                    .and_then(JsonValue::as_str)
                    .or_else(|| {
                        sl.get("entityId")
                            .and_then(JsonValue::as_str)
                            .and_then(|eid| eid.strip_prefix("shorts-shelf-item-"))
                            .filter(|s| s.len() == 11)
                    });
                if let Some(vid) = vid {
                    let title = sl
                        .path(&["overlayMetadata", "primaryText", "content"])
                        .and_then(JsonValue::as_str)
                        .or_else(|| sl.get("accessibilityText").and_then(JsonValue::as_str))
                        .unwrap_or("Shorts")
                        .to_string();
                    let views_text = sl
                        .path(&["overlayMetadata", "secondaryText", "content"])
                        .and_then(JsonValue::as_str)
                        .map(str::to_string);
                    let thumbnail_url = sl
                        .get("thumbnail")
                        .and_then(extract_largest_thumb)
                        .or_else(|| {
                            sl.path(&["onTap", "innertubeCommand", "reelWatchEndpoint", "thumbnail"])
                                .and_then(extract_largest_thumb)
                        })
                        .unwrap_or_else(|| format!("{}{}/mqdefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid));
                    push_unique(out, VideoItem {
                        video_id: vid.to_string(),
                        title,
                        channel_name: "Shorts".into(),
                        channel_id: None,
                        channel_avatar_url: None,
                        thumbnail_url,
                        duration_text: Some("SHORTS".into()),
                        duration_secs: Some(60),
                        views_text,
                        published_text: None,
                        is_live: false,
                        is_short: true,
                        is_mix: false,
                        playlist_id: None,
                        watched_progress: 0.0,
                        badges: Vec::new(),
                        feedback_token: extract_feedback_token(sl),
                    });
                }
                return;
            }
            if let Some(vm) = map.get("lockupViewModel") {
                let content_id = vm.get("contentId").and_then(JsonValue::as_str).unwrap_or("");
                let content_type = vm.get("contentType").and_then(JsonValue::as_str).unwrap_or("");
                let cmd = vm.path(&["rendererContext", "commandContext", "onTap", "innertubeCommand"]);
                let watch_vid = cmd.and_then(|c| c.path(&["watchEndpoint", "videoId"])).and_then(JsonValue::as_str);
                let watch_pid = cmd.and_then(|c| c.path(&["watchEndpoint", "playlistId"])).and_then(JsonValue::as_str);
                let browse_id = cmd.and_then(|c| c.path(&["browseEndpoint", "browseId"])).and_then(JsonValue::as_str);

                let is_playlist_type = content_type == "LOCKUP_CONTENT_TYPE_PLAYLIST"
                    || content_type == "LOCKUP_CONTENT_TYPE_PODCAST"
                    || content_id.starts_with("RD")
                    || content_id.starts_with("PL")
                    || content_id.starts_with("OLAK");

                let playlist_id = watch_pid
                    .map(strip_vl_prefix)
                    .or_else(|| {
                        browse_id
                            .filter(|b| b.starts_with("VL") || b.starts_with("PL") || b.starts_with("OLAK"))
                            .map(strip_vl_prefix)
                    })
                    .or_else(|| {
                        if is_playlist_type && !content_id.is_empty() {
                            Some(strip_vl_prefix(content_id))
                        } else {
                            None
                        }
                    });
                let is_mix = playlist_id.as_deref().map(|p| p.starts_with("RD")).unwrap_or(false);
                let vid_opt = watch_vid
                    .map(str::to_string)
                    .or_else(|| {
                        if !is_playlist_type && content_id.len() == 11 {
                            Some(content_id.to_string())
                        } else {
                            None
                        }
                    })
                    .or_else(|| playlist_id.as_ref().map(|p| format!("pl:{}", p)));

                if let Some(vid) = vid_opt {
                    let meta = vm.path(&["metadata", "lockupMetadataViewModel"]);
                    let title = meta
                        .and_then(|m| m.path(&["title", "content"]))
                        .and_then(JsonValue::as_str)
                        .unwrap_or(&vid)
                        .to_string();
                    let mut channel_name = String::new();
                    let mut views_text = None;
                    let mut published_text = None;
                    let mut channel_id = meta
                        .and_then(|m| m.path(&["image", "decoratedAvatarViewModel", "rendererContext", "commandContext", "onTap", "innertubeCommand", "browseEndpoint", "browseId"]))
                        .and_then(JsonValue::as_str)
                        .filter(|id| id.starts_with("UC"))
                        .map(str::to_string);
                    let channel_avatar_url = meta.and_then(extract_channel_avatar);

                    if let Some(rows) = meta
                        .and_then(|m| m.path(&["metadata", "contentMetadataViewModel", "metadataRows"]))
                        .and_then(JsonValue::as_array)
                    {
                        for (r_idx, row) in rows.iter().enumerate() {
                            if let Some(parts) = row.get("metadataParts").and_then(JsonValue::as_array) {
                                let texts: Vec<String> = parts
                                    .iter()
                                    .filter_map(|p| p.path(&["text", "content"]).and_then(JsonValue::as_str).map(str::to_string))
                                    .collect();
                                if channel_id.is_none() {
                                    for p in parts {
                                        if let Some(cid) = p
                                            .path(&["text", "commandRuns"])
                                            .and_then(JsonValue::as_array)
                                            .and_then(|cr| cr.first())
                                            .and_then(|r| r.path(&["onTap", "innertubeCommand", "browseEndpoint", "browseId"]))
                                            .and_then(JsonValue::as_str)
                                            .filter(|id| id.starts_with("UC"))
                                        {
                                            channel_id = Some(cid.to_string());
                                            break;
                                        }
                                    }
                                }
                                assign_row_metadata(r_idx, &texts, &mut channel_name, &mut views_text, &mut published_text);
                            }
                        }
                    }

                    let thumb_vm = vm
                        .path(&["contentImage", "collectionThumbnailViewModel", "primaryThumbnail", "thumbnailViewModel"])
                        .or_else(|| vm.path(&["contentImage", "thumbnailViewModel"]));
                    let thumbnail_url = thumb_vm
                        .and_then(|tv| tv.get("image"))
                        .and_then(extract_largest_thumb)
                        .unwrap_or_else(|| {
                            if vid.len() == 11 {
                                format!("{}{}/mqdefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid)
                            } else {
                                String::new()
                            }
                        });

                    let mut duration_text = None;
                    let mut is_live = false;
                    let overlays = thumb_vm.and_then(|tv| tv.get("overlays"));
                    let watched_progress = extract_watched_progress(overlays);
                    if let Some(ov_arr) = overlays.and_then(JsonValue::as_array) {
                        for ov in ov_arr {
                            if let Some(badges) = ov
                                .path(&["thumbnailOverlayBadgeViewModel", "thumbnailBadges"])
                                .and_then(JsonValue::as_array)
                            {
                                for b in badges {
                                    if let Some(txt) = b.path(&["thumbnailBadgeViewModel", "text"]).and_then(JsonValue::as_str) {
                                        if !txt.is_empty() {
                                            if txt.to_uppercase().contains("LIVE") || txt.contains("ЭФИР") {
                                                is_live = true;
                                            }
                                            duration_text = Some(txt.to_string());
                                        }
                                    }
                                }
                            }
                        }
                    }

                    push_unique(out, VideoItem {
                        video_id: vid, title, channel_name, channel_id,
                        channel_avatar_url, thumbnail_url,
                        duration_text, duration_secs: None, views_text, published_text,
                        is_live, is_short: false, is_mix, playlist_id, watched_progress, badges: Vec::new(),
                        feedback_token: extract_feedback_token(vm),
                    });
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
        mix_playlist_id: None,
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
        is_liked: None,
        is_disliked: None,
        is_subscribed: None,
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
    pub is_liked: Option<bool>,
    pub is_disliked: Option<bool>,
    pub is_subscribed: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct PrimaryInfo {
    pub view_count: Option<u64>,
    pub like_count_text: Option<String>,
    pub publish_date: Option<String>,
    pub description: Option<String>,
    pub channel_avatar_url: Option<String>,
    pub is_liked: Option<bool>,
    pub is_disliked: Option<bool>,
    pub is_subscribed: Option<bool>,
}

fn parse_u64_digits(s: &str) -> Option<u64> {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() { None } else { digits.parse::<u64>().ok() }
}

fn apply_like_status_str(status: &str, out: &mut PrimaryInfo) {
    match status {
        "LIKE" => {
            out.is_liked = Some(true);
            out.is_disliked = Some(false);
        }
        "DISLIKE" => {
            out.is_liked = Some(false);
            out.is_disliked = Some(true);
        }
        "INDIFFERENT" => {
            if out.is_liked.is_none() {
                out.is_liked = Some(false);
            }
            if out.is_disliked.is_none() {
                out.is_disliked = Some(false);
            }
        }
        _ => {}
    }
}

pub fn collect_primary_info(node: &JsonValue) -> PrimaryInfo {
    let mut out = PrimaryInfo::default();
    collect_primary_info_depth(node, &mut out, 0);
    out
}

fn collect_primary_info_depth(node: &JsonValue, out: &mut PrimaryInfo, depth: usize) {
    if depth >= MAX_WALK_DEPTH { return; }
    match node {
        JsonValue::Object(map) => {
            if let Some(ls) = map.get("likeStatus").and_then(JsonValue::as_str) {
                apply_like_status_str(ls, out);
            }
            if let Some(ls) = node
                .path(&["likeStatusEntity", "likeStatus"])
                .and_then(JsonValue::as_str)
            {
                apply_like_status_str(ls, out);
            }
            if let Some(sb) = map.get("subscribeButton") {
                if out.is_subscribed.is_none() {
                    out.is_subscribed = find_is_subscribed(sb, 0);
                }
            }
            if let Some(sbr) = map.get("subscribeButtonRenderer") {
                if out.is_subscribed.is_none() {
                    out.is_subscribed = sbr.get("subscribed").and_then(JsonValue::as_bool);
                }
            }
            if let Some(svm) = map.get("subscribeButtonViewModel") {
                if out.is_subscribed.is_none() {
                    out.is_subscribed = svm
                        .get("isSubscribed")
                        .or_else(|| svm.get("subscribed"))
                        .and_then(JsonValue::as_bool)
                        .or_else(|| svm.path(&["subscribeButtonContent", "isSubscribed"]).and_then(JsonValue::as_bool));
                }
            }
            if let Some(tb) = map.get("toggleButtonRenderer") {
                if let Some(toggled) = tb.get("isToggled").and_then(JsonValue::as_bool) {
                    let target_status = tb
                        .path(&["defaultServiceEndpoint", "likeEndpoint", "status"])
                        .and_then(JsonValue::as_str);
                    if target_status == Some("LIKE") && out.is_liked.is_none() {
                        out.is_liked = Some(toggled);
                    } else if target_status == Some("DISLIKE") && out.is_disliked.is_none() {
                        out.is_disliked = Some(toggled);
                    }
                }
            }
            if let Some(p) = map.get("videoPrimaryInfoRenderer") {
                if out.view_count.is_none() {
                    out.view_count = p.path(&["viewCount", "videoViewCountRenderer", "viewCount"])
                        .and_then(JsonValue::yt_text)
                        .and_then(|s| parse_u64_digits(&s));
                }
                if out.publish_date.is_none() {
                    out.publish_date = p.get("dateText").and_then(JsonValue::yt_text);
                }
                if let Some(btns) = p.path(&["videoActions", "menuRenderer", "topLevelButtons"]).and_then(JsonValue::as_array) {
                    for b in btns {
                        if let Some(ls) = b
                            .path(&[
                                "segmentedLikeDislikeButtonViewModel",
                                "likeButtonViewModel",
                                "likeButtonViewModel",
                                "likeStatusEntity",
                                "likeStatus",
                            ])
                            .and_then(JsonValue::as_str)
                        {
                            apply_like_status_str(ls, out);
                        }
                        if out.is_liked.is_none() {
                            if let Some(toggled) = b
                                .path(&[
                                    "segmentedLikeDislikeButtonViewModel",
                                    "likeButtonViewModel",
                                    "likeButtonViewModel",
                                    "toggleButtonViewModel",
                                    "toggleButtonViewModel",
                                    "isToggled",
                                ])
                                .and_then(JsonValue::as_bool)
                                .or_else(|| {
                                    b.path(&[
                                        "segmentedLikeDislikeButtonRenderer",
                                        "likeButton",
                                        "toggleButtonRenderer",
                                        "isToggled",
                                    ])
                                    .and_then(JsonValue::as_bool)
                                })
                                .or_else(|| {
                                    b.path(&[
                                        "likeButtonViewModel",
                                        "toggleButtonViewModel",
                                        "toggleButtonViewModel",
                                        "isToggled",
                                    ])
                                    .and_then(JsonValue::as_bool)
                                })
                            {
                                out.is_liked = Some(toggled);
                            }
                        }
                        if out.is_disliked.is_none() {
                            if let Some(toggled) = b
                                .path(&[
                                    "segmentedLikeDislikeButtonViewModel",
                                    "dislikeButtonViewModel",
                                    "dislikeButtonViewModel",
                                    "toggleButtonViewModel",
                                    "toggleButtonViewModel",
                                    "isToggled",
                                ])
                                .and_then(JsonValue::as_bool)
                                .or_else(|| {
                                    b.path(&[
                                        "segmentedLikeDislikeButtonRenderer",
                                        "dislikeButton",
                                        "toggleButtonRenderer",
                                        "isToggled",
                                    ])
                                    .and_then(JsonValue::as_bool)
                                })
                            {
                                out.is_disliked = Some(toggled);
                            }
                        }
                        if out.like_count_text.is_none() {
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
                                out.like_count_text = Some(t);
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
                    if !d.trim().is_empty() && out.description.as_ref().map(|cur| d.len() > cur.len()).unwrap_or(true) {
                        out.description = Some(d);
                    }
                }
                if out.channel_avatar_url.is_none() {
                    if let Some(url) = sec
                        .path(&["owner", "videoOwnerRenderer", "thumbnail", "thumbnails"])
                        .and_then(JsonValue::as_array)
                        .and_then(|arr| arr.last())
                        .and_then(|t| t.get("url"))
                        .and_then(JsonValue::as_str)
                    {
                        if !url.is_empty() {
                            out.channel_avatar_url = Some(normalize_yt_url(url));
                        }
                    }
                }
                if out.is_subscribed.is_none() {
                    if let Some(sb) = sec.get("subscribeButton") {
                        out.is_subscribed = find_is_subscribed(sb, 0);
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
                    if !d.trim().is_empty() && out.description.as_ref().map(|cur| d.len() > cur.len()).unwrap_or(true) {
                        out.description = Some(d);
                    }
                }
            }
            for v in map.values() {
                collect_primary_info_depth(v, out, depth + 1);
            }
        }
        JsonValue::Array(arr) => {
            for i in arr {
                collect_primary_info_depth(i, out, depth + 1);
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

pub fn find_live_chat_token_in_next(root: &JsonValue) -> Option<String> {
    find_live_chat_token_in_next_depth(root, 0)
}

fn find_live_chat_token_in_next_depth(node: &JsonValue, depth: usize) -> Option<String> {
    if depth >= MAX_WALK_DEPTH {
        return None;
    }
    match node {
        JsonValue::Object(map) => {
            if let Some(lcr) = map.get("liveChatRenderer") {
                if let Some(t) = find_live_chat_token_depth(lcr, depth + 1) {
                    return Some(t);
                }
            }
            if let Some(cb) = map.get("conversationBar") {
                if let Some(t) = find_live_chat_token_in_next_depth(cb, depth + 1) {
                    return Some(t);
                }
            }
            for (k, v) in map {
                if k == "liveChatRenderer" || k == "conversationBar" {
                    continue;
                }
                if let Some(t) = find_live_chat_token_in_next_depth(v, depth + 1) {
                    return Some(t);
                }
            }
            None
        }
        JsonValue::Array(arr) => {
            for item in arr {
                if let Some(t) = find_live_chat_token_in_next_depth(item, depth + 1) {
                    return Some(t);
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn find_live_chat_token(node: &JsonValue) -> Option<String> {
    let lc = node.path(&["continuationContents", "liveChatContinuation"])?;
    find_live_chat_token_depth(lc, 0)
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

fn find_node_by_key<'a>(node: &'a JsonValue, target_key: &str, depth: usize) -> Option<&'a JsonValue> {
    if depth >= MAX_WALK_DEPTH {
        return None;
    }
    match node {
        JsonValue::Object(map) => {
            if let Some(found) = map.get(target_key) {
                return Some(found);
            }
            for v in map.values() {
                if let Some(found) = find_node_by_key(v, target_key, depth + 1) {
                    return Some(found);
                }
            }
            None
        }
        JsonValue::Array(arr) => {
            for item in arr {
                if let Some(found) = find_node_by_key(item, target_key, depth + 1) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

/// Parses a Mix (`RD*`) or watch-queue playlist from `/youtubei/v1/next` (`playlistPanelRenderer`).
pub fn parse_next_playlist(root: &JsonValue, playlist_id: &str) -> Option<Playlist> {
    let panel = root
        .path(&["contents", "twoColumnWatchNextResults", "playlist", "playlist"])
        .or_else(|| find_node_by_key(root, "playlistPanelRenderer", 0))?;
    let title = panel
        .get("title")
        .and_then(|v| v.as_str().map(str::to_string).or_else(|| v.yt_text()))
        .or_else(|| panel.get("titleText").and_then(JsonValue::yt_text))
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| {
            if playlist_id.starts_with("RD") {
                "Джем YouTube".to_string()
            } else {
                playlist_id.to_string()
            }
        });
    let author = panel
        .get("ownerName")
        .and_then(JsonValue::yt_text)
        .or_else(|| panel.get("longBylineText").and_then(JsonValue::yt_text))
        .or_else(|| panel.get("shortBylineText").and_then(JsonValue::yt_text))
        .filter(|a| !a.trim().is_empty());
    let mut items = Vec::new();
    collect_videos(panel, &mut items);
    let continuation_token = find_continuation_token(panel).or_else(|| find_continuation_token(root));
    let is_infinite = panel.get("isInfinite").and_then(JsonValue::as_bool).unwrap_or(false);
    let is_mix = playlist_id.starts_with("RD") || is_infinite;
    let video_count_text = panel
        .get("totalVideosText")
        .and_then(JsonValue::yt_text)
        .or_else(|| Some(format!("{} видео", items.len())));
    Some(Playlist {
        playlist_id: playlist_id.to_string(),
        title,
        author,
        video_count_text,
        is_mix,
        items,
        current_index: 0,
        continuation_token,
    })
}

/// Parses a regular playlist (`PL*`, `OLAK*`, `UU*`, `WL`, `LL`) from `/youtubei/v1/browse`.
pub fn parse_browse_playlist(root: &JsonValue, playlist_id: &str) -> Playlist {
    let container = ["continuationContents", "contents", "onResponseReceivedActions"]
        .iter()
        .find_map(|k| root.get(k))
        .unwrap_or(root);
    let mut items = Vec::new();
    collect_videos(container, &mut items);

    let ph = root.path(&["header", "playlistHeaderRenderer"]);
    let page_hdr = root.path(&["header", "pageHeaderRenderer"]);
    let page_vm = page_hdr.and_then(|h| h.path(&["content", "pageHeaderViewModel"]));
    let sidebar_primary = find_node_by_key(root, "playlistSidebarPrimaryInfoRenderer", 0);
    let sidebar_secondary = find_node_by_key(root, "playlistSidebarSecondaryInfoRenderer", 0);

    let title = ph
        .and_then(|h| h.get("title"))
        .and_then(JsonValue::yt_text)
        .or_else(|| {
            page_vm
                .and_then(|vm| vm.path(&["title", "dynamicTextViewModel", "text", "content"]))
                .and_then(JsonValue::as_str)
                .map(str::to_string)
        })
        .or_else(|| page_hdr.and_then(|h| h.get("pageTitle")).and_then(JsonValue::as_str).map(str::to_string))
        .or_else(|| sidebar_primary.and_then(|sp| sp.get("title")).and_then(JsonValue::yt_text))
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| playlist_id.to_string());

    let mut author = ph
        .and_then(|h| h.get("ownerText"))
        .and_then(JsonValue::yt_text)
        .or_else(|| {
            sidebar_secondary
                .and_then(|ss| ss.path(&["videoOwner", "videoOwnerRenderer", "title"]))
                .and_then(JsonValue::yt_text)
        })
        .filter(|a| !a.trim().is_empty());

    let mut video_count_text = ph
        .and_then(|h| h.get("numVideosText"))
        .and_then(JsonValue::yt_text)
        .or_else(|| {
            ph.and_then(|h| h.get("stats"))
                .and_then(JsonValue::as_array)
                .and_then(|arr| arr.first())
                .and_then(JsonValue::yt_text)
        })
        .or_else(|| {
            sidebar_primary
                .and_then(|sp| sp.get("stats"))
                .and_then(JsonValue::as_array)
                .and_then(|arr| arr.first())
                .and_then(JsonValue::yt_text)
        });

    if let Some(rows) = page_vm
        .and_then(|vm| vm.path(&["metadata", "contentMetadataViewModel", "metadataRows"]))
        .and_then(JsonValue::as_array)
    {
        for (ri, row) in rows.iter().enumerate() {
            if let Some(parts) = row.get("metadataParts").and_then(JsonValue::as_array) {
                for p in parts {
                    if let Some(txt) = p.path(&["text", "content"]).and_then(JsonValue::as_str) {
                        let t = txt.trim();
                        if t.is_empty() {
                            continue;
                        }
                        if ri == 0 && author.is_none() {
                            author = Some(t.to_string());
                        } else if video_count_text.is_none()
                            && (t.contains("видео") || t.contains("video") || t.chars().any(|c| c.is_ascii_digit()))
                        {
                            video_count_text = Some(t.to_string());
                        }
                    }
                }
            }
        }
    }

    let video_count_text = video_count_text.or_else(|| Some(format!("{} видео", items.len())));
    let continuation_token = find_section_continuation(root).or_else(|| find_continuation_token(root));

    Playlist {
        playlist_id: playlist_id.to_string(),
        title,
        author,
        video_count_text,
        is_mix: playlist_id.starts_with("RD"),
        items,
        current_index: 0,
        continuation_token,
    }
}

pub(crate) fn find_is_subscribed(node: &JsonValue, depth: usize) -> Option<bool> {
    if depth >= MAX_WALK_DEPTH {
        return None;
    }
    match node {
        JsonValue::Object(map) => {
            if let Some(sb) = map.get("subscribeButtonRenderer") {
                if let Some(sub) = sb.get("subscribed").and_then(JsonValue::as_bool) {
                    return Some(sub);
                }
            }
            if let Some(svm) = map.get("subscribeButtonViewModel") {
                if let Some(sub) = svm.get("isSubscribed").or_else(|| svm.get("subscribed")).and_then(JsonValue::as_bool) {
                    return Some(sub);
                }
                if let Some(sub) = svm
                    .path(&["subscribeButtonContent", "isSubscribed"])
                    .and_then(JsonValue::as_bool)
                {
                    return Some(sub);
                }
                if let Some(lbl) = svm
                    .path(&["subscribeButtonContent", "buttonText"])
                    .and_then(JsonValue::as_str)
                {
                    let lower = lbl.to_lowercase();
                    if lower.contains("вы подписаны") || lower.contains("subscribed") {
                        return Some(true);
                    }
                }
            }
            if let Some(tb) = map.get("toggleButtonRenderer") {
                if let Some(toggled) = tb.get("isToggled").and_then(JsonValue::as_bool) {
                    return Some(toggled);
                }
            }
            for v in map.values() {
                if let Some(b) = find_is_subscribed(v, depth + 1) {
                    return Some(b);
                }
            }
            None
        }
        JsonValue::Array(arr) => {
            for item in arr {
                if let Some(b) = find_is_subscribed(item, depth + 1) {
                    return Some(b);
                }
            }
            None
        }
        _ => None,
    }
}

fn is_non_video_channel_tab(title: &str) -> bool {
    let lower = title.trim().to_lowercase();
    matches!(
        lower.as_str(),
        "поиск"
            | "search"
            | "сообщество"
            | "community"
            | "записи"
            | "posts"
            | "магазин"
            | "store"
            | "о канале"
            | "about"
            | "каналы"
            | "channels"
            | "курсы"
            | "courses"
    )
}

/// Parses a YouTube channel browse response (supporting modern `pageHeaderViewModel`,
/// legacy `c4TabbedHeaderRenderer`, `richGridRenderer`, `shortsLockupViewModel`, and dynamic tabs).
pub fn parse_channel_page(root: &JsonValue, channel_id: &str, tab_params: Option<&str>) -> ChannelPage {
    let page_vm = root.path(&["header", "pageHeaderRenderer", "content", "pageHeaderViewModel"]);
    let page_hdr = root.path(&["header", "pageHeaderRenderer"]);
    let c4 = root.path(&["header", "c4TabbedHeaderRenderer"]);
    let meta = root.path(&["metadata", "channelMetadataRenderer"]);
    let mf = root.path(&["microformat", "microformatDataRenderer"]);

    let title = page_vm
        .and_then(|vm| vm.path(&["title", "dynamicTextViewModel", "text", "content"]))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .or_else(|| page_hdr.and_then(|h| h.get("pageTitle")).and_then(JsonValue::as_str).map(str::trim).filter(|t| !t.is_empty()))
        .or_else(|| meta.and_then(|m| m.get("title")).and_then(JsonValue::as_str).map(str::trim).filter(|t| !t.is_empty()))
        .or_else(|| c4.and_then(|h| h.get("title")).and_then(JsonValue::as_str).map(str::trim).filter(|t| !t.is_empty()))
        .or_else(|| mf.and_then(|m| m.get("title")).and_then(JsonValue::as_str).map(str::trim).filter(|t| !t.is_empty()))
        .unwrap_or(channel_id)
        .to_string();

    let mut handle: Option<String> = c4
        .and_then(|h| h.get("channelHandleText"))
        .and_then(JsonValue::yt_text)
        .filter(|h| !h.trim().is_empty());

    let mut subscriber_count: Option<String> = c4
        .and_then(|h| h.get("subscriberCountText"))
        .and_then(JsonValue::yt_text)
        .filter(|s| !s.trim().is_empty());

    let mut video_count_part: Option<String> = c4
        .and_then(|h| h.get("videosCountText"))
        .and_then(JsonValue::yt_text)
        .filter(|s| !s.trim().is_empty());

    if let Some(rows) = page_vm
        .and_then(|vm| vm.path(&["metadata", "contentMetadataViewModel", "metadataRows"]))
        .and_then(JsonValue::as_array)
    {
        for row in rows {
            if let Some(parts) = row.get("metadataParts").and_then(JsonValue::as_array) {
                for p in parts {
                    if let Some(raw) = p.path(&["text", "content"]).and_then(JsonValue::as_str) {
                        let t = raw.trim();
                        if t.is_empty() {
                            continue;
                        }
                        if t.starts_with('@') {
                            if handle.is_none() {
                                handle = Some(t.to_string());
                            }
                        } else if t.to_lowercase().contains("подпис")
                            || t.to_lowercase().contains("subscriber")
                        {
                            if subscriber_count.is_none() {
                                subscriber_count = Some(t.to_string());
                            }
                        } else if (t.to_lowercase().contains("видео")
                            || t.to_lowercase().contains("video"))
                            && video_count_part.is_none()
                        {
                            video_count_part = Some(t.to_string());
                        }
                    }
                }
            }
        }
    }

    if let (Some(sub), Some(vc)) = (subscriber_count.as_ref(), video_count_part.as_ref()) {
        if !sub.contains(vc) {
            subscriber_count = Some(format!("{} • {}", sub, vc));
        }
    }

    let description = page_vm
        .and_then(|vm| vm.path(&["description", "descriptionPreviewViewModel", "description", "content"]))
        .and_then(JsonValue::as_str)
        .or_else(|| meta.and_then(|m| m.get("description")).and_then(JsonValue::as_str))
        .unwrap_or("")
        .to_string();

    if handle.is_none() {
        if let Some(vanity) = meta.and_then(|m| m.get("vanityChannelUrl")).and_then(JsonValue::as_str) {
            if let Some(pos) = vanity.find('@') {
                let h = vanity[pos..].trim_end_matches('/').trim();
                if h.len() > 1 {
                    handle = Some(h.to_string());
                }
            }
        }
    }

    let avatar_url = page_vm
        .and_then(|vm| vm.path(&["image", "decoratedAvatarViewModel", "avatar", "avatarViewModel", "image"]))
        .and_then(extract_largest_thumb)
        .or_else(|| meta.and_then(|m| m.get("avatar")).and_then(extract_largest_thumb))
        .or_else(|| c4.and_then(|h| h.get("avatar")).and_then(extract_largest_thumb))
        .or_else(|| mf.and_then(|m| m.get("thumbnail")).and_then(extract_largest_thumb));

    let banner_url = page_vm
        .and_then(|vm| vm.path(&["banner", "imageBannerViewModel", "image"]))
        .and_then(extract_largest_thumb)
        .or_else(|| c4.and_then(|h| h.get("banner")).and_then(extract_largest_thumb))
        .or_else(|| c4.and_then(|h| h.get("tvBanner")).and_then(extract_largest_thumb))
        .or_else(|| c4.and_then(|h| h.get("mobileBanner")).and_then(extract_largest_thumb));

    let is_subscribed = root
        .get("header")
        .and_then(|h| find_is_subscribed(h, 0));

    let mut tabs: Vec<(String, String)> = Vec::new();
    let mut active_tab_title = String::new();
    let mut active_tab_node: Option<&JsonValue> = None;

    if let Some(arr) = root
        .path(&["contents", "twoColumnBrowseResultsRenderer", "tabs"])
        .and_then(JsonValue::as_array)
    {
        for t in arr {
            if let Some(tr) = t.get("tabRenderer") {
                if let Some(tt) = tr.get("title").and_then(JsonValue::as_str) {
                    if is_non_video_channel_tab(tt) {
                        continue;
                    }
                    let tp = tr
                        .path(&["endpoint", "browseEndpoint", "params"])
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .to_string();
                    let is_sel = tr.get("selected").and_then(JsonValue::as_bool) == Some(true);
                    if is_sel {
                        active_tab_title = tt.to_string();
                        active_tab_node = tr.get("content");
                    }
                    tabs.push((tt.to_string(), tp));
                }
            }
        }
    }
    if tabs.is_empty() {
        tabs = vec![
            ("Главная".into(), "".into()),
            ("Видео".into(), "EgZ2aWRlb3PyBgQKAjoA".into()),
            ("Shorts".into(), "EgZzaG9ydHPyBgUKA5oBAA==".into()),
            ("Трансляции".into(), "EgdzdHJlYW1z8gYECgJ6AA==".into()),
            ("Плейлисты".into(), "EglwbGF5bGlzdHPyBgQKAkIA".into()),
        ];
    }
    if active_tab_title.is_empty() {
        active_tab_title = tabs
            .first()
            .map(|(t, _)| t.clone())
            .unwrap_or_else(|| "Видео канала".to_string());
    }

    let scan_root = active_tab_node.unwrap_or_else(|| {
        ["continuationContents", "contents", "onResponseReceivedActions"]
            .iter()
            .find_map(|k| root.get(k))
            .unwrap_or(root)
    });

    let mut shelves = Vec::new();
    collect_shelves(scan_root, &mut shelves);

    let tab_continuation = find_section_continuation(scan_root).or_else(|| find_continuation_token(scan_root));
    let mut is_grid = false;

    if shelves.is_empty() {
        let mut items = Vec::new();
        collect_videos(scan_root, &mut items);
        if !items.is_empty() {
            is_grid = true;
            shelves.push(Shelf {
                id: "channel_grid".into(),
                title: active_tab_title.clone(),
                subtitle: None,
                items,
                continuation_token: tab_continuation.clone(),
            });
        }
    } else if shelves.len() == 1 && tab_params.is_some() {
        let lower_tab = active_tab_title.to_lowercase();
        if lower_tab != "главная" && lower_tab != "home" {
            is_grid = true;
        }
    }

    ChannelPage {
        channel_id: channel_id.to_string(),
        title,
        handle,
        subscriber_count,
        description,
        avatar_url,
        banner_url,
        is_subscribed,
        shelves,
        tabs,
        is_grid,
        continuation_token: tab_continuation,
    }
}

/// Collects Shorts items along with optional `reelWatchEndpoint.params` from a browse response
/// (such as `FEwhat_to_watch` Shorts shelves).
pub fn collect_shorts_with_params(node: &JsonValue) -> Vec<(VideoItem, Option<String>)> {
    let mut out = Vec::new();
    collect_shorts_with_params_depth(node, &mut out, 0);
    out
}

fn push_unique_short(out: &mut Vec<(VideoItem, Option<String>)>, item: VideoItem, params: Option<String>) {
    if !out.iter().any(|(existing, _)| existing.video_id == item.video_id) {
        out.push((item, params));
    }
}

fn collect_shorts_with_params_depth(
    node: &JsonValue,
    out: &mut Vec<(VideoItem, Option<String>)>,
    depth: usize,
) {
    if depth >= MAX_WALK_DEPTH {
        return;
    }
    match node {
        JsonValue::Object(map) => {
            if ad_filter::is_ad_node(node) {
                return;
            }
            if let Some(sl) = map.get("shortsLockupViewModel") {
                let rwe = sl.path(&["onTap", "innertubeCommand", "reelWatchEndpoint"]);
                let vid = rwe
                    .and_then(|r| r.get("videoId"))
                    .and_then(JsonValue::as_str)
                    .or_else(|| {
                        sl.get("entityId")
                            .and_then(JsonValue::as_str)
                            .and_then(|eid| eid.strip_prefix("shorts-shelf-item-"))
                            .filter(|s| s.len() == 11)
                    });
                if let Some(vid) = vid {
                    let params = rwe
                        .and_then(|r| r.get("params"))
                        .and_then(JsonValue::as_str)
                        .filter(|p| !p.is_empty())
                        .map(str::to_string);
                    let title = sl
                        .path(&["overlayMetadata", "primaryText", "content"])
                        .and_then(JsonValue::as_str)
                        .or_else(|| sl.get("accessibilityText").and_then(JsonValue::as_str))
                        .unwrap_or("Shorts")
                        .to_string();
                    let views_text = sl
                        .path(&["overlayMetadata", "secondaryText", "content"])
                        .and_then(JsonValue::as_str)
                        .map(str::to_string);
                    let thumbnail_url = sl
                        .get("thumbnail")
                        .and_then(extract_largest_thumb)
                        .or_else(|| rwe.and_then(|r| r.get("thumbnail")).and_then(extract_largest_thumb))
                        .unwrap_or_else(|| format!("{}{}/oardefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid));
                    push_unique_short(
                        out,
                        VideoItem {
                            video_id: vid.to_string(),
                            title,
                            channel_name: "Shorts".into(),
                            channel_id: None,
                            channel_avatar_url: None,
                            thumbnail_url,
                            duration_text: Some("SHORTS".into()),
                            duration_secs: Some(60),
                            views_text,
                            published_text: None,
                            is_live: false,
                            is_short: true,
                            is_mix: false,
                            playlist_id: None,
                            watched_progress: 0.0,
                            badges: Vec::new(),
                            feedback_token: extract_feedback_token(sl),
                        },
                        params,
                    );
                }
                return;
            }
            if let Some(reel) = map.get("reelItemRenderer") {
                if let Some(vid) = reel.get("videoId").and_then(JsonValue::as_str) {
                    let params = reel
                        .path(&["navigationEndpoint", "reelWatchEndpoint", "params"])
                        .and_then(JsonValue::as_str)
                        .filter(|p| !p.is_empty())
                        .map(str::to_string);
                    let title = reel.get("headline").and_then(JsonValue::yt_text).unwrap_or_else(|| "Shorts".into());
                    let views_text = reel.get("viewCountText").and_then(JsonValue::yt_text);
                    let thumbnail_url = reel
                        .get("thumbnail")
                        .and_then(extract_largest_thumb)
                        .unwrap_or_else(|| format!("{}{}/oardefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid));
                    push_unique_short(
                        out,
                        VideoItem {
                            video_id: vid.to_string(),
                            title,
                            channel_name: "Shorts".into(),
                            channel_id: None,
                            channel_avatar_url: None,
                            thumbnail_url,
                            duration_text: Some("SHORTS".into()),
                            duration_secs: Some(60),
                            views_text,
                            published_text: None,
                            is_live: false,
                            is_short: true,
                            is_mix: false,
                            playlist_id: None,
                            watched_progress: 0.0,
                            badges: Vec::new(),
                            feedback_token: extract_feedback_token(reel),
                        },
                        params,
                    );
                }
                return;
            }
            if let Some(tile) = map.get("tileRenderer") {
                if let Some(rwe) = tile.path(&["onSelectCommand", "reelWatchEndpoint"]) {
                    if let Some(vid) = rwe.get("videoId").and_then(JsonValue::as_str) {
                        let params = rwe
                            .get("params")
                            .and_then(JsonValue::as_str)
                            .filter(|p| !p.is_empty())
                            .map(str::to_string);
                        let meta = tile.path(&["metadata", "tileMetadataRenderer"]);
                        let title = meta
                            .and_then(|m| m.get("title"))
                            .and_then(JsonValue::yt_text)
                            .unwrap_or_else(|| "Shorts".into());
                        let thumbnail_url = tile
                            .path(&["header", "tileHeaderRenderer", "thumbnail"])
                            .and_then(extract_largest_thumb)
                            .or_else(|| rwe.get("thumbnail").and_then(extract_largest_thumb))
                            .unwrap_or_else(|| format!("{}{}/oardefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid));
                        push_unique_short(
                            out,
                            VideoItem {
                                video_id: vid.to_string(),
                                title,
                                channel_name: "Shorts".into(),
                                channel_id: None,
                                channel_avatar_url: None,
                                thumbnail_url,
                                duration_text: Some("SHORTS".into()),
                                duration_secs: Some(60),
                                views_text: None,
                                published_text: None,
                                is_live: false,
                                is_short: true,
                                is_mix: false,
                                playlist_id: None,
                                watched_progress: 0.0,
                                badges: Vec::new(),
                                feedback_token: extract_feedback_token(tile),
                            },
                            params,
                        );
                    }
                    return;
                }
            }
            for v in map.values() {
                collect_shorts_with_params_depth(v, out, depth + 1);
            }
        }
        JsonValue::Array(arr) => {
            for item in arr {
                collect_shorts_with_params_depth(item, out, depth + 1);
            }
        }
        _ => {}
    }
}

/// Parses `/youtubei/v1/reel/reel_watch_sequence` response into Shorts `VideoItem`s and optional continuation token.
pub fn parse_reel_watch_sequence(root: &JsonValue) -> (Vec<VideoItem>, Option<String>) {
    let mut items = Vec::new();
    if let Some(entries) = root.get("entries").and_then(JsonValue::as_array) {
        for entry in entries {
            if ad_filter::is_ad_node(entry) {
                continue;
            }
            let rwe = match entry
                .path(&["command", "reelWatchEndpoint"])
                .or_else(|| entry.get("reelWatchEndpoint"))
            {
                Some(r) => r,
                None => continue,
            };
            let vid = match rwe.get("videoId").and_then(JsonValue::as_str).filter(|v| !v.is_empty()) {
                Some(v) => v,
                None => continue,
            };
            let hdr = rwe.path(&[
                "overlay",
                "reelPlayerOverlayRenderer",
                "reelPlayerHeaderSupportedRenderers",
                "reelPlayerHeaderRenderer",
            ]);
            let title = hdr
                .and_then(|h| h.get("reelTitleText"))
                .and_then(JsonValue::yt_text)
                .or_else(|| rwe.get("title").and_then(JsonValue::yt_text))
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Shorts".to_string());
            let channel_name = hdr
                .and_then(|h| h.get("channelTitleText"))
                .and_then(JsonValue::yt_text)
                .filter(|c| !c.trim().is_empty())
                .unwrap_or_else(|| "Shorts".to_string());
            let channel_id = hdr
                .and_then(|h| h.path(&["channelNavigationEndpoint", "browseEndpoint", "browseId"]))
                .and_then(JsonValue::as_str)
                .filter(|id| id.starts_with("UC"))
                .map(str::to_string);
            let channel_avatar_url = hdr
                .and_then(|h| h.get("channelThumbnail"))
                .and_then(extract_largest_thumb);
            let thumbnail_url = rwe
                .get("thumbnail")
                .and_then(extract_largest_thumb)
                .unwrap_or_else(|| {
                    format!("{}{}/oardefault.jpg", concat!("https", "://i.ytimg.com/vi/"), vid)
                });
            push_unique(
                &mut items,
                VideoItem {
                    video_id: vid.to_string(),
                    title,
                    channel_name,
                    channel_id,
                    channel_avatar_url,
                    thumbnail_url,
                    duration_text: Some("SHORTS".into()),
                    duration_secs: Some(60),
                    views_text: None,
                    published_text: None,
                    is_live: false,
                    is_short: true,
                    is_mix: false,
                    playlist_id: None,
                    watched_progress: 0.0,
                    badges: Vec::new(),
                    feedback_token: None,
                },
            );
        }
    }
    let cont = root
        .get("continuation")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            root.path(&["continuationEndpoint", "continuationCommand", "token"])
                .and_then(JsonValue::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| find_continuation_token(root));
    (items, cont)
}

#[cfg(test)]
mod p3_2_published_text_tests {
    use super::*;
    

    #[test]
    fn parses_published_text_from_lockup_view_model_variants() {
        // Variant A: separate metadataParts with literal bullet separator
        let json_a = r#"{
            "contents": {
                "lockupViewModel": {
                    "contentId": "abc12345678",
                    "metadata": {
                        "lockupMetadataViewModel": {
                            "title": { "content": "Test Video A" },
                            "metadata": {
                                "contentMetadataViewModel": {
                                    "metadataRows": [
                                        { "metadataParts": [ { "text": { "content": "Tech Channel" } } ] },
                                        { "metadataParts": [
                                            { "text": { "content": "120 тыс. просмотров" } },
                                            { "text": { "content": "•" } },
                                            { "text": { "content": "2 дня назад" } }
                                        ] }
                                    ]
                                }
                            }
                        }
                    }
                }
            }
        }"#;
        let root_a = JsonValue::parse(json_a).unwrap();
        let mut out_a = Vec::new();
        collect_videos(&root_a, &mut out_a);
        assert_eq!(out_a.len(), 1);
        assert_eq!(out_a[0].channel_name, "Tech Channel");
        assert_eq!(out_a[0].views_text.as_deref(), Some("120 тыс. просмотров"));
        assert_eq!(out_a[0].published_text.as_deref(), Some("2 дня назад"));

        // Variant B: combined single string with bullet + 3-row layout
        let json_b = r#"{
            "contents": {
                "lockupViewModel": {
                    "contentId": "def12345678",
                    "metadata": {
                        "lockupMetadataViewModel": {
                            "title": { "content": "Test Video B" },
                            "metadata": {
                                "contentMetadataViewModel": {
                                    "metadataRows": [
                                        { "metadataParts": [ { "text": { "content": "News TV" } }, { "text": { "content": "50K views" } } ] },
                                        { "metadataParts": [ { "text": { "content": "3 hours ago" } } ] }
                                    ]
                                }
                            }
                        }
                    }
                }
            }
        }"#;
        let root_b = JsonValue::parse(json_b).unwrap();
        let mut out_b = Vec::new();
        collect_videos(&root_b, &mut out_b);
        assert_eq!(out_b.len(), 1);
        assert_eq!(out_b[0].channel_name, "News TV");
        assert_eq!(out_b[0].views_text.as_deref(), Some("50K views"));
        assert_eq!(out_b[0].published_text.as_deref(), Some("3 hours ago"));
    }

    #[test]
    fn parses_published_text_from_video_renderer_and_playlist_video_renderer() {
        let json = r#"{
            "contents": [
                {
                    "videoRenderer": {
                        "videoId": "vid12345678",
                        "title": { "simpleText": "Regular Video" },
                        "ownerText": { "simpleText": "Author 1" },
                        "shortViewCountText": { "simpleText": "10 тыс. просмотров" },
                        "publishedTimeText": { "simpleText": "5 часов назад" }
                    }
                },
                {
                    "playlistVideoRenderer": {
                        "videoId": "plv12345678",
                        "title": { "simpleText": "Playlist Video" },
                        "shortBylineText": { "simpleText": "Author 2" },
                        "videoInfo": {
                            "runs": [
                                { "text": "84 тыс. просмотров" },
                                { "text": " • " },
                                { "text": "1 неделю назад" }
                            ]
                        }
                    }
                }
            ]
        }"#;
        let root = JsonValue::parse(json).unwrap();
        let mut out = Vec::new();
        collect_videos(&root, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].views_text.as_deref(), Some("10 тыс. просмотров"));
        assert_eq!(out[0].published_text.as_deref(), Some("5 часов назад"));
        assert_eq!(out[1].views_text.as_deref(), Some("84 тыс. просмотров"));
        assert_eq!(out[1].published_text.as_deref(), Some("1 неделю назад"));
    }

    #[test]
    fn parses_published_text_from_tile_renderer_without_bullet_garbage() {
        let json = r#"{
            "contents": {
                "tileRenderer": {
                    "contentId": "til12345678",
                    "metadata": {
                        "tileMetadataRenderer": {
                            "title": { "simpleText": "Tile Video" },
                            "lines": [
                                { "lineRenderer": { "items": [ { "lineItemRenderer": { "text": { "simpleText": "Cinema Channel" } } } ] } },
                                { "lineRenderer": { "items": [
                                    { "lineItemRenderer": { "text": { "simpleText": "1,2 млн просмотров • 4 дня назад" } } }
                                ] } }
                            ]
                        }
                    }
                }
            }
        }"#;
        let root = JsonValue::parse(json).unwrap();
        let mut out = Vec::new();
        collect_videos(&root, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].channel_name, "Cinema Channel");
        assert_eq!(out[0].views_text.as_deref(), Some("1,2 млн просмотров"));
        assert_eq!(out[0].published_text.as_deref(), Some("4 дня назад"));
    }
}
