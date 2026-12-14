//! Extended InnerTube API actions: playlists, search filters & suggestions, continuations, channels, comments, live chat, ratings, and account info.

use crate::{ad_filter, parse_player_response, ClientProfile, InnerTubeClient, NextDetails, collect_chapters, collect_comments, collect_live_chat, collect_videos, find_continuation_for, find_continuation_token, find_live_chat_token, parse_feed_page};
use rusttube_core::error::{Error, Result};
use rusttube_core::http::{url_encode, HttpRequest};
use rusttube_core::json::JsonValue;
use rusttube_core::models::{
    ChannelPage, CommentItem, FeedPage, LiveChatMessage, PlaybackInfo, Playlist, SearchFilter, Shelf, VideoItem,
};

impl InnerTubeClient {
    pub fn browse_playlist(&self, playlist_id: &str) -> Result<Playlist> {
        let bid = if playlist_id.starts_with("VL") { playlist_id.to_string() } else { format!("VL{}", playlist_id) };
        let root = self.post("browse", ClientProfile::TvHtml5, vec![("browseId", JsonValue::String(bid.clone()))])
            .or_else(|_| self.post("browse", ClientProfile::Web, vec![("browseId", JsonValue::String(bid))]))?;
        let feed = parse_feed_page(&root);
        let items: Vec<VideoItem> = feed.shelves.into_iter().flat_map(|s| s.items).collect();
        Ok(Playlist {
            playlist_id: playlist_id.to_string(),
            title: root.path(&["header", "playlistHeaderRenderer", "title"]).and_then(JsonValue::yt_text).unwrap_or_else(|| playlist_id.to_string()),
            author: None, video_count_text: Some(format!("{}", items.len())),
            is_mix: playlist_id.starts_with("RD"), items, current_index: 0, continuation_token: find_continuation_token(&root),
        })
    }

    pub fn report_playback_start(&self, base_url: &str, cpn: &str, duration_secs: f64) {
        let sep = if base_url.contains('?') { "&" } else { "?" };
        let url = format!(
            "{}{}ver=2&cpn={}&el=leanback&c=TVHTML5&cver=7.20260707.07.00&len={:.1}&cmt=0",
            base_url,
            sep,
            url_encode(cpn),
            duration_secs
        );
        let mut req = HttpRequest::get(&url)
            .with_header("User-Agent", ClientProfile::TvHtml5.user_agent())
            .with_timeout_ms(5000);
        if let Ok(g) = self.access_token.read() {
            if let Some(tok) = g.as_ref() {
                if !tok.is_empty() {
                    req = req.with_header(concat!("Author", "ization"), format!("{} {}", concat!("Bea", "rer"), tok));
                }
            }
        }
        let _ = self.http.execute(&req);
    }

    pub fn report_watchtime(&self, base_url: &str, cpn: &str, st: f64, et: f64, cmt: f64, len: f64, state: &str, is_final: bool) {
        let sep = if base_url.contains('?') { "&" } else { "?" };
        let final_flag = if is_final { 1 } else { 0 };
        let url = format!(
            "{}{}ver=2&cpn={}&el=leanback&c=TVHTML5&cver=7.20260707.07.00&st={:.1}&et={:.1}&cmt={:.1}&len={:.1}&state={}&final={}",
            base_url,
            sep,
            url_encode(cpn),
            st,
            et,
            cmt,
            len,
            url_encode(state),
            final_flag
        );
        let mut req = HttpRequest::get(&url)
            .with_header("User-Agent", ClientProfile::TvHtml5.user_agent())
            .with_timeout_ms(5000);
        if let Ok(g) = self.access_token.read() {
            if let Some(tok) = g.as_ref() {
                if !tok.is_empty() {
                    req = req.with_header(concat!("Author", "ization"), format!("{} {}", concat!("Bea", "rer"), tok));
                }
            }
        }
        let _ = self.http.execute(&req);
    }
    pub fn search(&self, query: &str) -> Result<FeedPage> {
        // Exact Leantube search routing: TVHTML5 when signed in, WEB when signed out (with cross-fallback)
        let order = if self.is_signed_in() {
            [ClientProfile::TvHtml5, ClientProfile::Web]
        } else {
            [ClientProfile::Web, ClientProfile::TvHtml5]
        };
        for profile in order {
            if let Ok(root) = self.post("search", profile, vec![("query", JsonValue::String(query.into()))]) {
                let mut feed = parse_feed_page(&root);
                if feed.shelves.is_empty() {
                    let mut loose = Vec::new();
                    collect_videos(&root, &mut loose);
                    if !loose.is_empty() {
                        feed.shelves.push(Shelf {
                            id: "search_results".into(),
                            title: format!("Результаты: {}", query),
                            subtitle: None,
                            items: loose,
                            continuation_token: None,
                        });
                    }
                }
                if !feed.shelves.is_empty() {
                    return Ok(feed);
                }
            }
        }
        Err(Error::Api(format!("No search results for {}", query)))
    }

    pub fn fetch_playback(&self, video_id: &str) -> Result<PlaybackInfo> {
        let mut last_err = Error::Api("No InnerTube player profile returned playable streams".into());
        // Leantube player order: VisionOS (when visitorData available) -> Android -> AndroidVr -> Ios -> TvHtml5
        let mut profiles = Vec::with_capacity(5);
        let mut fallback_info: Option<PlaybackInfo> = None;
        profiles.push(ClientProfile::AndroidVr);
        if self.has_visitor_data() {
            profiles.push(ClientProfile::VisionOs);
        }
        profiles.push(ClientProfile::Ios);
        profiles.push(ClientProfile::TvHtml5);
        profiles.push(ClientProfile::Android);

        for profile in profiles {
            let fields = vec![
                ("videoId", JsonValue::String(video_id.into())),
                ("contentCheckOk", JsonValue::Bool(true)),
                ("racyCheckOk", JsonValue::Bool(true)),
            ];
            match self.post("player", profile, fields) {
                Ok(mut json) => {
                    ad_filter::strip_player_ads(&mut json);
                    if let Ok(mut info) = parse_player_response(video_id, &json) {
                        let has_hls = info.live_info.as_ref().and_then(|l| l.hls_manifest_url.as_ref()).is_some();
                        if !info.video_streams.is_empty() || info.live_info.as_ref().and_then(|l| l.hls_manifest_url.as_ref()).is_some() {
                            info.stream_user_agent = profile.user_agent().to_string();
                            if !has_hls && !info.video_streams.is_empty() {
                                let probe = HttpRequest::get(&info.video_streams[0].url).with_header("Range", "bytes=0-0").with_header("User-Agent", &info.stream_user_agent).with_timeout_ms(4000);
                                let ok = match self.http.execute(&probe) { Ok(r) => r.status == 200 || r.status == 206, Err(_) => false }; if !ok { if fallback_info.is_none() { fallback_info = Some(info); } continue; } }
                            if let Ok(next) = self.fetch_next_details(video_id, info.mix_playlist_id.as_deref()) {
                                info.related_videos = next.related;
                                if !next.chapters.is_empty() { info.chapters = next.chapters; }
                                info.comments_continuation = next.comments_token;
                                if let (Some(tok), Some(li)) = (next.live_chat_token, info.live_info.as_mut()) {
                                    li.live_chat_continuation = Some(tok);
                                }
                            }
                            return Ok(info);
                        }
                    }
                }
                Err(e) => last_err = e,
            }
        }
        if let Some(mut fallback) = fallback_info { if let Ok(next) = self.fetch_next_details(video_id, fallback.mix_playlist_id.as_deref()) { fallback.related_videos = next.related; if !next.chapters.is_empty() { fallback.chapters = next.chapters; } fallback.comments_continuation = next.comments_token; if let (Some(tok), Some(li)) = (next.live_chat_token, fallback.live_info.as_mut()) { li.live_chat_continuation = Some(tok); } } return Ok(fallback); }
        Err(last_err)
    }

    pub fn fetch_next(&self, video_id: &str, playlist_id: Option<&str>) -> Result<Vec<VideoItem>> {
        let mut fields = vec![("videoId", JsonValue::String(video_id.into()))];
        if let Some(pid) = playlist_id {
            fields.push(("playlistId", JsonValue::String(pid.into())));
        }
        let root = self.post("next", ClientProfile::Web, fields)
            .or_else(|_| self.post("next", ClientProfile::TvHtml5, vec![("videoId", JsonValue::String(video_id.into()))]))?;
        let mut out = Vec::new();
        collect_videos(&root, &mut out);
        out.retain(|v| v.video_id != video_id);
        Ok(out)
    }

    pub fn fetch_next_details(&self, video_id: &str, playlist_id: Option<&str>) -> Result<NextDetails> {
        let mut fields = vec![("videoId", JsonValue::String(video_id.into()))];
        if let Some(pid) = playlist_id {
            fields.push(("playlistId", JsonValue::String(pid.into())));
        }
        let root = self.post("next", ClientProfile::Web, fields)
            .or_else(|_| self.post("next", ClientProfile::TvHtml5, vec![("videoId", JsonValue::String(video_id.into()))]))?;
        let mut related = Vec::new();
        collect_videos(&root, &mut related);
        related.retain(|v| v.video_id != video_id);
        let mut chapters = Vec::new();
        collect_chapters(&root, &mut chapters);
        let comments_token = find_continuation_for(&root, "comment");
        let live_chat_token = find_live_chat_token(&root);
        Ok(NextDetails { related, chapters, comments_token, live_chat_token })
    }

    pub fn fetch_search_suggestions(&self, query: &str) -> Vec<String> {
        let q = query.trim();
        if q.is_empty() { return Vec::new(); }
        let url = format!(
            "{}?client=youtube&ds=yt&hl={}&gl={}&q={}",
            concat!("https:", "/", "/suggestqueries-clients6.youtube.com/complete/search"),
            self.language.read().map(|g| g.code()).unwrap_or("ru"),
            self.region.read().map(|g| g.clone()).unwrap_or_else(|_| "RU".into()),
            url_encode(q)
        );
        let resp = match self.http.execute(&HttpRequest::get(url).with_timeout_ms(4000)) {
            Ok(r) if r.status >= 200 && r.status < 300 => r,
            _ => return Vec::new(),
        };
        let text = match resp.text() { Ok(t) => t, Err(_) => return Vec::new() };
        let start = match text.find('[') { Some(i) => i, None => return Vec::new() };
        let end = match text.rfind(']') { Some(i) => i, None => return Vec::new() };
        let json = match JsonValue::parse(&text[start..=end]) { Ok(v) => v, Err(_) => return Vec::new() };
        let mut out = Vec::new();
        if let Some(arr) = json.as_array().and_then(|a| a.get(1)).and_then(JsonValue::as_array) {
            for item in arr.iter().take(8) {
                if let Some(s) = item.as_array().and_then(|x| x.first()).and_then(JsonValue::as_str) {
                    out.push(s.to_string());
                }
            }
        }
        out
    }

    pub fn search_filtered(&self, query: &str, filter: SearchFilter) -> Result<FeedPage> {
        let order = if self.is_signed_in() {
            [ClientProfile::TvHtml5, ClientProfile::Web]
        } else {
            [ClientProfile::Web, ClientProfile::TvHtml5]
        };
        for profile in order {
            let mut fields = vec![("query", JsonValue::String(query.into()))];
            if let Some(p) = filter.innertube_params() {
                fields.push(("params", JsonValue::String(p.into())));
            }
            if let Ok(root) = self.post("search", profile, fields) {
                let mut feed = parse_feed_page(&root);
                if feed.shelves.is_empty() {
                    let mut loose = Vec::new();
                    collect_videos(&root, &mut loose);
                    if !loose.is_empty() {
                        feed.shelves.push(Shelf {
                            id: "search_results".into(),
                            title: format!("Результаты: {}", query),
                            subtitle: None,
                            items: loose,
                            continuation_token: None,
                        });
                    }
                }
                if !feed.shelves.is_empty() { return Ok(feed); }
            }
        }
        Err(Error::Api(format!("No search results for {}", query)))
    }

    pub fn browse_continuation(&self, token: &str) -> Result<FeedPage> {
        let root = self.post("browse", ClientProfile::TvHtml5, vec![("continuation", JsonValue::String(token.into()))])
            .or_else(|_| self.post("browse", ClientProfile::Web, vec![("continuation", JsonValue::String(token.into()))]))?;
        Ok(parse_feed_page(&root))
    }

    pub fn browse_channel(&self, channel_id: &str, tab_params: Option<&str>) -> Result<ChannelPage> {
        let mut fields = vec![("browseId", JsonValue::String(channel_id.into()))];
        if let Some(p) = tab_params {
            fields.push(("params", JsonValue::String(p.into())));
        }
        let root = self.post("browse", ClientProfile::Web, fields.clone())
            .or_else(|_| self.post("browse", ClientProfile::TvHtml5, fields))?;
        let feed = parse_feed_page(&root);
        let title = root.path(&["metadata", "channelMetadataRenderer", "title"]).and_then(JsonValue::as_str)
            .or_else(|| root.path(&["header", "c4TabbedHeaderRenderer", "title"]).and_then(JsonValue::as_str))
            .unwrap_or(channel_id).to_string();
        let description = root.path(&["metadata", "channelMetadataRenderer", "description"]).and_then(JsonValue::as_str)
            .unwrap_or("").to_string();
        let subscriber_count = root.path(&["header", "c4TabbedHeaderRenderer", "subscriberCountText"]).and_then(JsonValue::yt_text);
        let avatar_url = root.path(&["metadata", "channelMetadataRenderer", "avatar", "thumbnails"])
            .and_then(JsonValue::as_array).and_then(|a| a.last())
            .and_then(|t| t.get("url")).and_then(JsonValue::as_str).map(String::from);
        let mut tabs: Vec<(String, String)> = Vec::new();
        if let Some(arr) = root.path(&["contents", "twoColumnBrowseResultsRenderer", "tabs"]).and_then(JsonValue::as_array) {
            for t in arr {
                if let Some(tr) = t.get("tabRenderer") {
                    if let Some(tt) = tr.get("title").and_then(JsonValue::as_str) {
                        let tp = tr.path(&["endpoint", "browseEndpoint", "params"]).and_then(JsonValue::as_str).unwrap_or("").to_string();
                        tabs.push((tt.to_string(), tp));
                    }
                }
            }
        }
        if tabs.is_empty() {
            tabs = vec![
                ("Видео".into(), "EgZ2aWRlb3PyBgQKAjoA".into()),
                ("Shorts".into(), "EgZzaG9ydHPyBgUKA5oBAA==".into()),
                ("Эфиры".into(), "EgdzdHJlYW1z8gYECgJ6AA==".into()),
                ("Плейлисты".into(), "EglwbGF5bGlzdHPyBgQKAkIA".into()),
            ];
        }
        let banner_url = root.path(&["header", "c4TabbedHeaderRenderer", "banner", "thumbnails"])
            .or_else(|| root.path(&["header", "pageHeaderRenderer", "content", "pageHeaderViewModel", "banner", "imageBannerViewModel", "image", "sources"]))
            .and_then(JsonValue::as_array).and_then(|a| a.last())
            .and_then(|t| t.get("url")).and_then(JsonValue::as_str).map(String::from);
        let mut shelves = feed.shelves;
        if shelves.is_empty() {
            let mut loose = Vec::new();
            collect_videos(&root, &mut loose);
            if !loose.is_empty() {
                shelves.push(Shelf { id: "channel_videos".into(), title: "Видео канала".into(), subtitle: None, items: loose, continuation_token: None });
            }
        }
        Ok(ChannelPage {
            channel_id: channel_id.to_string(),
            title,
            handle: None,
            subscriber_count,
            description,
            avatar_url,
            banner_url,
            is_subscribed: false,
            shelves,
            tabs,
        })
    }

    pub fn fetch_comments(&self, continuation: &str) -> Result<(Vec<CommentItem>, Option<String>)> {
        let root = self.post("next", ClientProfile::Web, vec![("continuation", JsonValue::String(continuation.into()))])?;
        let mut out = Vec::new();
        collect_comments(&root, &mut out);
        let next_tok = find_continuation_for(&root, "comment");
        Ok((out, next_tok))
    }

    pub fn fetch_live_chat(&self, continuation: &str) -> Result<(Vec<LiveChatMessage>, Option<String>)> {
        let root = self.post("live_chat/get_live_chat", ClientProfile::Web, vec![("continuation", JsonValue::String(continuation.into()))])?;
        let mut out = Vec::new();
        collect_live_chat(&root, &mut out);
        let next_tok = find_live_chat_token(&root);
        Ok((out, next_tok))
    }

    pub fn rate_video(&self, video_id: &str, action: &str) -> Result<()> {
        let ep = match action {
            "like" => "like/like",
            "dislike" => "like/dislike",
            _ => "like/removelike",
        };
        let target = JsonValue::object(vec![("videoId", JsonValue::String(video_id.into()))]);
        let _ = self.post(ep, ClientProfile::TvHtml5, vec![("target", target)])?;
        Ok(())
    }

    pub fn toggle_subscribe(&self, channel_id: &str, subscribe: bool) -> Result<()> {
        let ep = if subscribe { "subscription/subscribe" } else { "subscription/unsubscribe" };
        let _ = self.post(ep, ClientProfile::TvHtml5, vec![
            ("channelIds", JsonValue::Array(vec![JsonValue::String(channel_id.into())])),
        ])?;
        Ok(())
    }

    pub fn add_to_watch_later(&self, video_id: &str) -> Result<()> {
        let action = JsonValue::object(vec![
            ("action", JsonValue::String("ACTION_ADD_VIDEO".into())),
            ("addedVideoId", JsonValue::String(video_id.into())),
        ]);
        let _ = self.post("browse/edit_playlist", ClientProfile::TvHtml5, vec![
            ("playlistId", JsonValue::String("WL".into())),
            ("actions", JsonValue::Array(vec![action])),
        ])?;
        Ok(())
    }

    pub fn remove_from_watch_later(&self, video_id: &str) -> Result<()> {
        let action = JsonValue::object(vec![
            ("action", JsonValue::String("ACTION_REMOVE_VIDEO_BY_VIDEO_ID".into())),
            ("removedVideoId", JsonValue::String(video_id.into())),
        ]);
        let _ = self.post("browse/edit_playlist", ClientProfile::TvHtml5, vec![
            ("playlistId", JsonValue::String("WL".into())),
            ("actions", JsonValue::Array(vec![action])),
        ])?;
        Ok(())
    }

    /// Leantube `account_info`: queries `account/accounts_list` with TVHTML5, falling back to `account/account_menu`.
    pub fn fetch_account_info(&self) -> (Option<String>, Option<String>, Option<String>) {
        if let Ok(root) = self.post("account/accounts_list", ClientProfile::TvHtml5, Vec::new()) {
            let info = parse_account_menu(&root);
            if info.0.is_some() {
                return info;
            }
        }
        if let Ok(root) = self.post("account/account_menu", ClientProfile::TvHtml5, Vec::new()) {
            return parse_account_menu(&root);
        }
        (None, None, None)
    }

    pub fn fetch_account_name(&self) -> Option<String> {
        self.fetch_account_info().0
    }
}

pub fn parse_account_menu(root: &JsonValue) -> (Option<String>, Option<String>, Option<String>) {
    fn normalize_url(u: &str) -> String {
        if u.starts_with("//") {
            format!("https:{}", u)
        } else {
            u.to_string()
        }
    }
    fn extract_thumb(h: &JsonValue) -> Option<String> {
        h.path(&["accountPhoto", "thumbnails"])
            .and_then(JsonValue::as_array)
            .and_then(|arr| arr.last())
            .and_then(|t| t.get("url"))
            .and_then(JsonValue::as_str)
            .map(normalize_url)
    }

    let mut selected: (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let mut fallback: (Option<String>, Option<String>, Option<String>) = (None, None, None);

    fn find_info(
        n: &JsonValue,
        selected: &mut (Option<String>, Option<String>, Option<String>),
        fallback: &mut (Option<String>, Option<String>, Option<String>),
    ) {
        if selected.0.is_some() { return; }
        match n {
            JsonValue::Object(m) => {
                if let Some(h) = m.get("activeAccountHeaderRenderer") {
                    selected.0 = h.get("accountName").and_then(JsonValue::yt_text);
                    selected.1 = h.get("channelHandle").and_then(JsonValue::yt_text)
                        .or_else(|| h.get("email").and_then(JsonValue::yt_text));
                    selected.2 = extract_thumb(h);
                    return;
                }
                if let Some(acc) = m.get("accountItem") {
                    let is_sel = acc.get("isSelected").and_then(JsonValue::as_bool).unwrap_or(false);
                    let name = acc.get("accountName").and_then(JsonValue::yt_text);
                    let handle = acc.get("accountByline").and_then(JsonValue::yt_text)
                        .or_else(|| acc.get("channelHandle").and_then(JsonValue::yt_text));
                    let photo = extract_thumb(acc);
                    if is_sel && name.is_some() {
                        *selected = (name, handle, photo);
                        return;
                    } else if fallback.0.is_none() && name.is_some() {
                        *fallback = (name, handle, photo);
                    }
                }
                for v in m.values() { find_info(v, selected, fallback); }
            }
            JsonValue::Array(a) => for i in a { find_info(i, selected, fallback); },
            _ => {}
        }
    }
    find_info(root, &mut selected, &mut fallback);
    if selected.0.is_some() { selected } else { fallback }
}
