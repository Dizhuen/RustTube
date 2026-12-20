//! Extended InnerTube API actions: playlists, search filters & suggestions, continuations, channels, comments, live chat, ratings, and account info.

use crate::{ad_filter, parse_player_response, ClientProfile, InnerTubeClient, PLAYBACK_PROFILES, NextDetails, collect_chapters, collect_comments, collect_live_chat, collect_videos, find_continuation_for, find_continuation_token, find_live_chat_token, parse_feed_page};
use rusttube_core::error::{Error, Result};
use rusttube_core::http::{url_encode, HttpRequest};
use rusttube_core::json::JsonValue;
use rusttube_core::models::{
    ChannelPage, CommentItem, FeedPage, LiveChatMessage, PlaybackInfo, Playlist, SearchFilter, Shelf, VideoItem,
};

pub fn generate_cpn(video_id: &str) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e3779b97f4a7c15);
    let mut state = nanos ^ 0x517cc1b727220a95;
    for &b in video_id.as_bytes() {
        state = state.wrapping_mul(0x100000001b3).wrapping_add(b as u64);
    }
    if state == 0 {
        state = 0x9e3779b97f4a7c15;
    }
    let mut out = String::with_capacity(16);
    for _ in 0..16 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push(CHARS[(state as usize) & 63] as char);
    }
    out
}

fn append_param_if_missing(url: &mut String, key: &str, val: &str) {
    let q = format!("?{}=", key);
    let a = format!("&{}=", key);
    if !url.contains(&q) && !url.contains(&a) {
        if url.contains('?') {
            url.push('&');
        } else {
            url.push('?');
        }
        url.push_str(key);
        url.push('=');
        url.push_str(val);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeOutcome {
    Ok,
    Forbidden(u16),
    OtherError(u16),
    NetworkError,
}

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

    pub fn report_playback_start(&self, base_url: &str, video_id: &str, cpn: &str, duration_secs: f64) -> Result<()> {
        let mut url = base_url.to_string();
        append_param_if_missing(&mut url, "ver", "2");
        append_param_if_missing(&mut url, "cpn", cpn);
        append_param_if_missing(&mut url, "docid", video_id);
        append_param_if_missing(&mut url, "ns", "yt");
        append_param_if_missing(&mut url, "el", "leanback");
        append_param_if_missing(&mut url, "c", "TVHTML5");
        append_param_if_missing(&mut url, "cver", ClientProfile::TvHtml5.client_version());
        append_param_if_missing(&mut url, "cbr", "Cobalt");
        append_param_if_missing(&mut url, "len", &format!("{:.3}", duration_secs.max(0.0)));
        append_param_if_missing(&mut url, "rt", "0.000");
        append_param_if_missing(&mut url, "muted", "0");
        append_param_if_missing(&mut url, "volume", "100");
        let _ = self.execute_tv_authed_get(&url);
        Ok(())
    }

    pub fn report_watchtime(&self, base_url: &str, video_id: &str, cpn: &str, st: f64, et: f64, cmt: f64, len: f64, rt: f64, state: &str, is_final: bool) -> Result<()> {
        let mut url = base_url.to_string();
        let et = et.max(0.0);
        let st = if st <= et { st.max(0.0) } else { et };
        let cmt = cmt.max(0.0);
        let len = len.max(0.0);
        let rt = rt.max(0.001);
        append_param_if_missing(&mut url, "ver", "2");
        append_param_if_missing(&mut url, "cpn", cpn);
        append_param_if_missing(&mut url, "docid", video_id);
        append_param_if_missing(&mut url, "ns", "yt");
        append_param_if_missing(&mut url, "el", "leanback");
        append_param_if_missing(&mut url, "c", "TVHTML5");
        append_param_if_missing(&mut url, "cver", ClientProfile::TvHtml5.client_version());
        append_param_if_missing(&mut url, "cbr", "Cobalt");
        append_param_if_missing(&mut url, "rt", &format!("{:.3}", rt));
        append_param_if_missing(&mut url, "st", &format!("{:.3}", st));
        append_param_if_missing(&mut url, "et", &format!("{:.3}", et));
        append_param_if_missing(&mut url, "cmt", &format!("{:.3}", cmt));
        append_param_if_missing(&mut url, "len", &format!("{:.3}", len));
        append_param_if_missing(&mut url, "state", state);
        append_param_if_missing(&mut url, "muted", "0");
        append_param_if_missing(&mut url, "volume", "100");
        append_param_if_missing(&mut url, "lact", "0");
        append_param_if_missing(&mut url, "final", if is_final { "1" } else { "0" });
        let _ = self.execute_tv_authed_get(&url);
        Ok(())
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

    fn probe_url_range(&self, url: &str, ua: &str) -> ProbeOutcome {
        // Probe a real 64 KB window with SmartTube STREAM_HEADERS and verify non-empty body
        // because YouTube CDN may allow 1-byte probes while returning 403 on real chunks.
        let probe = HttpRequest::get(url)
            .with_header("Range", "bytes=0-65535")
            .with_header("User-Agent", ua)
            .with_header("Accept", "*/*")
            .with_header("Origin", concat!("https:", "/", "/www.youtube.com"))
            .with_header("Referer", concat!("https:", "/", "/www.youtube.com/"))
            .with_header("DNT", "?1")
            .with_timeout_ms(5000);
        match self.http.execute(&probe) {
            Ok(r) if (r.status == 200 || r.status == 206) && !r.body.is_empty() => ProbeOutcome::Ok,
            Ok(r) if r.status == 200 || r.status == 206 => ProbeOutcome::Forbidden(403),
            Ok(r) if r.status == 403 || r.status == 410 || r.status == 429 => {
                ProbeOutcome::Forbidden(r.status)
            }
            Ok(r) => ProbeOutcome::OtherError(r.status),
            Err(_) => ProbeOutcome::NetworkError,
        }
    }

    fn probe_selected_streams(&self, info: &PlaybackInfo) -> ProbeOutcome {
        // Pick the preferred hardware-decodable H.264 video stream (matching selector priority).
        let target_video = info
            .video_streams
            .iter()
            .filter(|s| {
                s.codec.starts_with("avc1")
                    || s.mime_type.contains("avc1")
                    || s.itag == 137
                    || s.itag == 136
                    || s.itag == 22
                    || s.itag == 18
            })
            .max_by_key(|s| (s.height as u64) * 10_000_000 + (s.fps as u64) * 10_000 + s.bitrate / 1000)
            .or_else(|| info.video_streams.first());

        let v = match target_video {
            Some(v) => v,
            None => return ProbeOutcome::Ok,
        };
        let v_res = self.probe_url_range(&v.url, &info.stream_user_agent);
        if v_res != ProbeOutcome::Ok {
            return v_res;
        }
        if !v.has_audio {
            let target_audio = info
                .audio_streams
                .iter()
                .filter(|a| {
                    a.codec.starts_with("mp4a")
                        || a.mime_type.contains("mp4a")
                        || a.itag == 140
                        || a.itag == 139
                })
                .max_by_key(|a| (if a.is_default { 10_000_000 } else { 0 }) + a.bitrate)
                .or_else(|| info.audio_streams.first());
            if let Some(a) = target_audio {
                let a_res = self.probe_url_range(&a.url, &info.stream_user_agent);
                if a_res != ProbeOutcome::Ok {
                    return a_res;
                }
            }
        }
        ProbeOutcome::Ok
    }

    fn hydrate_playback_info(
        &self,
        video_id: &str,
        cpn: &str,
        profile: ClientProfile,
        info: &mut PlaybackInfo,
    ) {
        if let Ok(next) = self.fetch_next_details(video_id, info.mix_playlist_id.as_deref()) {
            info.related_videos = next.related;
            if !next.chapters.is_empty() {
                info.chapters = next.chapters;
            }
            info.comments_continuation = next.comments_token;
            if let (Some(tok), Some(li)) = (next.live_chat_token, info.live_info.as_mut()) {
                li.live_chat_continuation = Some(tok);
            }
        }
        info.tracking_cpn = cpn.to_string();
        if self.is_signed_in() && profile != ClientProfile::TvHtml5 {
            if let Ok(tv_root) = self.post(
                "player",
                ClientProfile::TvHtml5,
                vec![
                    ("videoId", JsonValue::String(video_id.into())),
                    ("cpn", JsonValue::String(cpn.into())),
                    ("contentCheckOk", JsonValue::Bool(true)),
                    ("racyCheckOk", JsonValue::Bool(true)),
                ],
            ) {
                if let Some(u) = tv_root
                    .path(&["playbackTracking", "videostatsPlaybackUrl", "baseUrl"])
                    .and_then(JsonValue::as_str)
                {
                    info.playback_url = Some(u.to_string());
                }
                if let Some(u) = tv_root
                    .path(&["playbackTracking", "videostatsWatchtimeUrl", "baseUrl"])
                    .and_then(JsonValue::as_str)
                {
                    info.watchtime_url = Some(u.to_string());
                }
            }
        }
    }

    pub fn fetch_playback(&self, video_id: &str) -> Result<PlaybackInfo> {
        self.fetch_playback_excluding(video_id, &[])
    }

    pub fn fetch_playback_excluding(&self, video_id: &str, excluded_profiles: &[&str]) -> Result<PlaybackInfo> {
        let mut last_err = Error::Api("No InnerTube player profile returned playable streams".into());
        let mut fallback_info: Option<(ClientProfile, String, PlaybackInfo)> = None;
        let mut saw_403 = false;
        let start_idx = self.active_playback_profile_idx();

        rusttube_core::rt_info!(
            "innertube",
            "fetch_playback video_id={} start_profile={} excluded={:?}",
            video_id,
            PLAYBACK_PROFILES[start_idx].profile_key(),
            excluded_profiles
        );

        // Pass 0: rotate through PLAYBACK_PROFILES starting from the sticky working client
        // (SmartTube FormatInfoWrapper pattern).
        // Pass 1 (only if Pass 0 saw HTTP 403): clear visitorData + flush HTTP pool and retry.
        for pass in 0..2 {
            if pass == 1 {
                if !saw_403 {
                    break;
                }
                rusttube_core::rt_warn!(
                    "innertube",
                    "video_id={} Pass 0 hit HTTP 403 — clearing visitorData & flushing HTTP pool for Pass 1",
                    video_id
                );
                self.clear_visitor_data();
            }

            for offset in 0..PLAYBACK_PROFILES.len() {
                let prof_idx = (start_idx + offset) % PLAYBACK_PROFILES.len();
                let profile = PLAYBACK_PROFILES[prof_idx];
                if excluded_profiles.iter().any(|&ex| ex == profile.profile_key() || ex == profile.client_name()) {
                    rusttube_core::rt_debug!(
                        "innertube",
                        "pass={} skipping excluded profile {}",
                        pass,
                        profile.profile_key()
                    );
                    continue;
                }
                // SmartTube FormatInfoWrapper: fresh unique CPN per /player request
                let cpn = generate_cpn(video_id);
                let playback_ctx = if profile.is_native_jsless() {
                    // yt-dlp _video.py: minimal contentPlaybackContext for IOS_PRODUCER / VISIONOS / IOS / ANDROID_VR
                    JsonValue::object(vec![(
                        "contentPlaybackContext",
                        JsonValue::object(vec![(
                            "html5Preference",
                            JsonValue::String("HTML5_PREF_WANTS".into()),
                        )]),
                    )])
                } else {
                    JsonValue::object(vec![
                        (
                            "contentPlaybackContext",
                            JsonValue::object(vec![
                                ("html5Preference", JsonValue::String("HTML5_PREF_WANTS".into())),
                                ("lactMilliseconds", JsonValue::Number(60000.0)),
                                ("isInlinePlaybackNoAd", JsonValue::Bool(true)),
                            ]),
                        ),
                        (
                            "devicePlaybackCapabilities",
                            JsonValue::object(vec![
                                ("supportsVp9Encoding", JsonValue::Bool(true)),
                                // SmartTube QueryBuilder: supportXhr=false for TV clients restores direct URLs
                                ("supportXhr", JsonValue::Bool(!profile.is_tv_client())),
                            ]),
                        ),
                    ])
                };
                let mut fields = vec![
                    ("videoId", JsonValue::String(video_id.into())),
                    ("contentCheckOk", JsonValue::Bool(true)),
                    ("racyCheckOk", JsonValue::Bool(true)),
                    ("playbackContext", playback_ctx),
                ];
                if !profile.is_native_jsless() {
                    fields.push(("cpn", JsonValue::String(cpn.clone())));
                }
                match self.post("player", profile, fields) {
                    Ok(mut json) => {
                        ad_filter::strip_player_ads(&mut json);
                        if let Ok(mut info) = parse_player_response(video_id, &json) {
                            let has_hls = info
                                .live_info
                                .as_ref()
                                .and_then(|l| l.hls_manifest_url.as_ref())
                                .is_some();
                            rusttube_core::rt_info!(
                                "innertube",
                                "pass={} profile={} v_streams={} a_streams={} hls={}",
                                pass,
                                profile.profile_key(),
                                info.video_streams.len(),
                                info.audio_streams.len(),
                                has_hls
                            );
                            if !info.video_streams.is_empty() || has_hls {
                                info.stream_user_agent = profile.user_agent().to_string();
                                info.stream_profile = profile.profile_key().to_string();
                                if info.video_streams.is_empty() && has_hls {
                                    if let Some(hls_url) = info.live_info.as_ref().and_then(|l| l.hls_manifest_url.as_deref()) {
                                        let hls_res = self.probe_url_range(hls_url, &info.stream_user_agent);
                                        if let ProbeOutcome::Forbidden(code) = hls_res {
                                            saw_403 = true;
                                            rusttube_core::rt_warn!(
                                                "innertube",
                                                "HLS probe HTTP {} for video_id={} via {} — rotating client",
                                                code,
                                                video_id,
                                                profile.profile_key()
                                            );
                                            last_err = Error::HttpStatus {
                                                status: code,
                                                body: format!("HTTP {} при проверке HLS потока ({})", code, profile.profile_key()),
                                            };
                                            continue;
                                        }
                                    }
                                }
                                if !has_hls && !info.video_streams.is_empty() {
                                    match self.probe_selected_streams(&info) {
                                        ProbeOutcome::Ok => {
                                            rusttube_core::rt_info!(
                                                "innertube",
                                                "probe OK for video_id={} via {}",
                                                video_id,
                                                profile.profile_key()
                                            );
                                        }
                                        ProbeOutcome::Forbidden(code) => {
                                            saw_403 = true;
                                            rusttube_core::rt_warn!(
                                                "innertube",
                                                "probe HTTP {} for video_id={} via {} — rotating client",
                                                code,
                                                video_id,
                                                profile.profile_key()
                                            );
                                            last_err = Error::HttpStatus {
                                                status: code,
                                                body: format!("HTTP {} при проверке потока ({})", code, profile.profile_key()),
                                            };
                                            continue;
                                        }
                                        ProbeOutcome::OtherError(code) => {
                                            rusttube_core::rt_warn!(
                                                "innertube",
                                                "probe HTTP {} for video_id={} via {}",
                                                code,
                                                video_id,
                                                profile.profile_key()
                                            );
                                            last_err = Error::HttpStatus {
                                                status: code,
                                                body: format!("HTTP {} при проверке потока", code),
                                            };
                                            if fallback_info.is_none() {
                                                fallback_info = Some((profile, cpn.clone(), info));
                                            }
                                            continue;
                                        }
                                        ProbeOutcome::NetworkError => {
                                            rusttube_core::rt_warn!(
                                                "innertube",
                                                "probe network error for video_id={} via {}",
                                                video_id,
                                                profile.profile_key()
                                            );
                                            if fallback_info.is_none() {
                                                fallback_info = Some((profile, cpn.clone(), info));
                                            }
                                            continue;
                                        }
                                    }
                                }
                                // Persist working client for subsequent videos (SmartTube FormatInfoWrapper)
                                self.set_active_playback_profile_idx(prof_idx);
                                self.hydrate_playback_info(video_id, &cpn, profile, &mut info);
                                return Ok(info);
                            }
                        } else {
                            let p_status = json.path(&["playabilityStatus", "status"]).and_then(JsonValue::as_str).unwrap_or("NONE");
                            let p_reason = json.path(&["playabilityStatus", "reason"]).and_then(JsonValue::as_str).unwrap_or("");
                            let mut cipher_cnt = 0usize;
                            let mut total_fmt = 0usize;
                            if let Some(sd) = json.get("streamingData") {
                                for k in ["formats", "adaptiveFormats"] {
                                    if let Some(arr) = sd.get(k).and_then(JsonValue::as_array) {
                                        total_fmt += arr.len();
                                        for f in arr {
                                            if f.get("signatureCipher").is_some() || f.get("cipher").is_some() {
                                                cipher_cnt += 1;
                                            }
                                        }
                                    }
                                }
                            }
                            rusttube_core::rt_warn!(
                                "innertube",
                                "pass={} profile={} no playable streams (status={} reason='{}' fmts={} cipher={})",
                                pass,
                                profile.profile_key(),
                                p_status,
                                p_reason,
                                total_fmt,
                                cipher_cnt
                            );
                        }
                    }
                    Err(e) => {
                        rusttube_core::rt_warn!(
                            "innertube",
                            "pass={} profile={} player POST error: {}",
                            pass,
                            profile.profile_key(),
                            e
                        );
                        last_err = e;
                    }
                }
            }
        }

        if let Some((profile, cpn, mut fallback)) = fallback_info {
            rusttube_core::rt_warn!(
                "innertube",
                "using fallback streams for video_id={} via {}",
                video_id,
                profile.profile_key()
            );
            self.hydrate_playback_info(video_id, &cpn, profile, &mut fallback);
            return Ok(fallback);
        }
        rusttube_core::rt_error!("innertube", "all profiles failed for video_id={}: {}", video_id, last_err);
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
