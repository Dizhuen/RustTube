//! Extended InnerTube API actions: playlists, search filters & suggestions, continuations, channels, comments, live chat, ratings, and account info.

use crate::{ad_filter, parse_browse_playlist, parse_channel_page, parse_next_playlist, parse_player_response, ClientProfile, InnerTubeClient, NextDetails, collect_chapters, collect_comments, collect_live_chat, collect_videos, find_continuation_for, find_continuation_token, find_live_chat_token, find_live_chat_token_in_next, collect_primary_info, parse_feed_page};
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
        self.browse_playlist_with_seed(playlist_id, None)
    }

    pub fn browse_playlist_with_seed(&self, playlist_id: &str, seed_video_id: Option<&str>) -> Result<Playlist> {
        let clean_id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        if clean_id.starts_with("RD") {
            let mut fields = vec![("playlistId", JsonValue::String(clean_id.into()))];
            if let Some(sv) = seed_video_id {
                if sv.len() == 11 && !sv.starts_with("pl:") && !sv.starts_with("ch:") {
                    fields.push(("videoId", JsonValue::String(sv.into())));
                }
            }
            let root = self
                .post("next", ClientProfile::TvHtml5, fields.clone())
                .or_else(|_| self.post("next", ClientProfile::Web, fields))?;
            if let Some(pl) = parse_next_playlist(&root, clean_id) {
                if !pl.items.is_empty() {
                    return Ok(pl);
                }
            }
            let mut items = Vec::new();
            collect_videos(&root, &mut items);
            return Ok(Playlist {
                playlist_id: clean_id.to_string(),
                title: "Джем YouTube".to_string(),
                author: None,
                video_count_text: Some(format!("{} видео", items.len())),
                is_mix: true,
                items,
                current_index: 0,
                continuation_token: find_continuation_token(&root),
            });
        }

        let bid = if playlist_id.starts_with("VL") {
            playlist_id.to_string()
        } else {
            format!("VL{}", clean_id)
        };
        let root = self
            .post("browse", ClientProfile::TvHtml5, vec![("browseId", JsonValue::String(bid.clone()))])
            .or_else(|_| self.post("browse", ClientProfile::Web, vec![("browseId", JsonValue::String(bid))]))?;
        Ok(parse_browse_playlist(&root, clean_id))
    }

    pub fn browse_playlist_continuation(&self, token: &str) -> Result<(Vec<VideoItem>, Option<String>)> {
        let fields = vec![("continuation", JsonValue::String(token.into()))];
        let root = self
            .post("browse", ClientProfile::TvHtml5, fields.clone())
            .or_else(|_| self.post("browse", ClientProfile::Web, fields.clone()))
            .or_else(|_| self.post("next", ClientProfile::Web, fields))?;
        let mut items = Vec::new();
        collect_videos(&root, &mut items);
        let next_tok = find_continuation_token(&root);
        Ok((items, next_tok))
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

    fn probe_url_range(&self, url: &str, profile: ClientProfile) -> ProbeOutcome {
        // Probe a real 64 KB window with profile-accurate stream headers and verify non-empty body
        // because YouTube CDN may allow 1-byte probes while returning 403 on real chunks.
        let mut probe = HttpRequest::get(url)
            .with_header("Range", "bytes=0-65535")
            .with_header("User-Agent", profile.user_agent())
            .with_header("Accept", "*/*")
            .with_timeout_ms(5000);
        if let Some(origin) = profile.stream_origin() {
            probe = probe.with_header("Origin", origin);
        }
        if let Some(referer) = profile.stream_referer() {
            probe = probe.with_header("Referer", referer).with_header("DNT", "?1");
        }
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

    fn probe_selected_streams(&self, info: &PlaybackInfo, profile: ClientProfile) -> ProbeOutcome {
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
        let v_res = self.probe_url_range(&v.url, profile);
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
                let a_res = self.probe_url_range(&a.url, profile);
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
            if info.view_count.is_none() { info.view_count = next.view_count; }
            if info.like_count_text.is_none() { info.like_count_text = next.like_count_text; }
            if info.publish_date.is_none() { info.publish_date = next.publish_date; }
            if info.channel_avatar_url.is_none() { info.channel_avatar_url = next.channel_avatar_url; }
            if let Some(desc) = next.description {
                if info.description.trim().is_empty() || desc.len() > info.description.len() {
                    info.description = desc;
                    if info.chapters.is_empty() {
                        info.chapters = crate::parser::parse_chapters_from_description(&info.description);
                    }
                }
            }
            if let (Some(tok), Some(li)) = (next.live_chat_token, info.live_info.as_mut()) {
                li.live_chat_continuation = Some(tok);
            }
        }
        info.tracking_cpn = cpn.to_string();
        if self.is_signed_in() && !profile.supports_auth() {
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

    fn try_playback_profile(
        &self,
        video_id: &str,
        profile: ClientProfile,
        pass_label: &str,
    ) -> std::result::Result<(String, PlaybackInfo), (Option<u16>, Error, Option<(String, PlaybackInfo)>)> {
        let cpn = generate_cpn(video_id);
        let sts_opt = if profile.requires_js_decipher() {
            match self.decipherer.ensure_ready(self.http.as_ref()) {
                Ok(sts) => sts,
                Err(e) => {
                    rusttube_core::rt_warn!(
                        "innertube",
                        "{} profile={} base.js solver unavailable: {} (continuing without sts)",
                        pass_label,
                        profile.profile_key(),
                        e
                    );
                    None
                }
            }
        } else {
            None
        };

        let playback_ctx = if profile.is_native_jsless() {
            JsonValue::object(vec![(
                "contentPlaybackContext",
                JsonValue::object(vec![(
                    "html5Preference",
                    JsonValue::String("HTML5_PREF_WANTS".into()),
                )]),
            )])
        } else {
            let mut cpc = vec![
                ("html5Preference", JsonValue::String("HTML5_PREF_WANTS".into())),
                ("lactMilliseconds", JsonValue::Number(60000.0)),
                ("isInlinePlaybackNoAd", JsonValue::Bool(true)),
            ];
            if let Some(sts) = sts_opt {
                if sts > 0 {
                    cpc.push(("signatureTimestamp", JsonValue::Number(sts as f64)));
                }
            }
            JsonValue::object(vec![
                ("contentPlaybackContext", JsonValue::object(cpc)),
                (
                    "devicePlaybackCapabilities",
                    JsonValue::object(vec![
                        ("supportsVp9Encoding", JsonValue::Bool(true)),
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

        let mut json = match self.post("player", profile, fields) {
            Ok(j) => j,
            Err(e) => {
                rusttube_core::rt_warn!(
                    "innertube",
                    "{} profile={} player POST error: {}",
                    pass_label,
                    profile.profile_key(),
                    e
                );
                return Err((None, e, None));
            }
        };

        ad_filter::strip_player_ads(&mut json);

        if profile.requires_js_decipher() {
            match self.decipherer.decipher_player_json(self.http.as_ref(), &mut json) {
                Ok(n_deciphered) if n_deciphered > 0 => {
                    rusttube_core::rt_info!(
                        "innertube",
                        "{} profile={} deciphered {} stream URLs via QuickJS-NG + yt-dlp-ejs",
                        pass_label,
                        profile.profile_key(),
                        n_deciphered
                    );
                }
                Ok(_) => {}
                Err(e) => {
                    rusttube_core::rt_warn!(
                        "innertube",
                        "{} profile={} decipher failed: {}",
                        pass_label,
                        profile.profile_key(),
                        e
                    );
                }
            }
        }

        match parse_player_response(video_id, &json) {
            Ok(mut info) => {
                let has_hls = info
                    .live_info
                    .as_ref()
                    .and_then(|l| l.hls_manifest_url.as_ref())
                    .is_some();
                rusttube_core::rt_info!(
                    "innertube",
                    "{} profile={} v_streams={} a_streams={} hls={}",
                    pass_label,
                    profile.profile_key(),
                    info.video_streams.len(),
                    info.audio_streams.len(),
                    has_hls
                );
                if info.video_streams.is_empty() && !has_hls {
                    return Err((
                        None,
                        Error::Api(format!("{}: пустой список видеопотоков", profile.profile_key())),
                        None,
                    ));
                }
                info.stream_user_agent = profile.user_agent().to_string();
                info.stream_profile = profile.profile_key().to_string();

                if info.is_live && has_hls {
                    if let Some(hls_url) = info.live_info.as_ref().and_then(|l| l.hls_manifest_url.as_deref()) {
                        match self.probe_url_range(hls_url, profile) {
                            ProbeOutcome::Ok => {
                                rusttube_core::rt_info!(
                                    "innertube",
                                    "live HLS probe OK for video_id={} via {}",
                                    video_id,
                                    profile.profile_key()
                                );
                                return Ok((cpn, info));
                            }
                            ProbeOutcome::Forbidden(code) => {
                                rusttube_core::rt_warn!(
                                    "innertube",
                                    "live HLS probe HTTP {} for video_id={} via {} — rotating client",
                                    code,
                                    video_id,
                                    profile.profile_key()
                                );
                                return Err((
                                    Some(code),
                                    Error::HttpStatus {
                                        status: code,
                                        body: format!("HTTP {} при проверке HLS потока ({})", code, profile.profile_key()),
                                    },
                                    None,
                                ));
                            }
                            ProbeOutcome::OtherError(code) => {
                                return Err((
                                    None,
                                    Error::HttpStatus {
                                        status: code,
                                        body: format!("HTTP {} при проверке HLS потока", code),
                                    },
                                    Some((cpn, info)),
                                ));
                            }
                            ProbeOutcome::NetworkError => {
                                return Err((
                                    None,
                                    Error::Network(format!("Сетевая ошибка при проверке HLS потока ({})", profile.profile_key())),
                                    Some((cpn, info)),
                                ));
                            }
                        }
                    }
                }

                if !info.video_streams.is_empty() {
                    match self.probe_selected_streams(&info, profile) {
                        ProbeOutcome::Ok => {
                            rusttube_core::rt_info!(
                                "innertube",
                                "probe OK for video_id={} via {}",
                                video_id,
                                profile.profile_key()
                            );
                        }
                        ProbeOutcome::Forbidden(code) => {
                            // If direct MP4 streams returned 403/410 but an HLS manifest is also present,
                            // probe HLS and drop broken MP4 streams so Starfish plays the working HLS manifest.
                            if has_hls {
                                if let Some(hls_url) = info.live_info.as_ref().and_then(|l| l.hls_manifest_url.as_deref()) {
                                    if self.probe_url_range(hls_url, profile) == ProbeOutcome::Ok {
                                        rusttube_core::rt_warn!(
                                            "innertube",
                                            "MP4 probe HTTP {} for video_id={} via {} — falling back to verified HLS manifest",
                                            code,
                                            video_id,
                                            profile.profile_key()
                                        );
                                        info.video_streams.clear();
                                        info.audio_streams.clear();
                                        return Ok((cpn, info));
                                    }
                                }
                            }
                            rusttube_core::rt_warn!(
                                "innertube",
                                "probe HTTP {} for video_id={} via {} — rotating client",
                                code,
                                video_id,
                                profile.profile_key()
                            );
                            return Err((
                                Some(code),
                                Error::HttpStatus {
                                    status: code,
                                    body: format!("HTTP {} при проверке потока ({})", code, profile.profile_key()),
                                },
                                None,
                            ));
                        }
                        ProbeOutcome::OtherError(code) => {
                            rusttube_core::rt_warn!(
                                "innertube",
                                "probe HTTP {} for video_id={} via {}",
                                code,
                                video_id,
                                profile.profile_key()
                            );
                            return Err((
                                None,
                                Error::HttpStatus {
                                    status: code,
                                    body: format!("HTTP {} при проверке потока", code),
                                },
                                Some((cpn, info)),
                            ));
                        }
                        ProbeOutcome::NetworkError => {
                            rusttube_core::rt_warn!(
                                "innertube",
                                "probe network error for video_id={} via {}",
                                video_id,
                                profile.profile_key()
                            );
                            return Err((
                                None,
                                Error::Network(format!("Сетевая ошибка при проверке потока ({})", profile.profile_key())),
                                Some((cpn, info)),
                            ));
                        }
                    }
                } else if has_hls {
                    if let Some(hls_url) = info.live_info.as_ref().and_then(|l| l.hls_manifest_url.as_deref()) {
                        if let ProbeOutcome::Forbidden(code) = self.probe_url_range(hls_url, profile) {
                            rusttube_core::rt_warn!(
                                "innertube",
                                "HLS probe HTTP {} for video_id={} via {} — rotating client",
                                code,
                                video_id,
                                profile.profile_key()
                            );
                            return Err((
                                Some(code),
                                Error::HttpStatus {
                                    status: code,
                                    body: format!("HTTP {} при проверке HLS потока ({})", code, profile.profile_key()),
                                },
                                None,
                            ));
                        }
                    }
                }
                Ok((cpn, info))
            }
            Err(_) => {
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
                    "{} profile={} no playable streams (status={} reason='{}' fmts={} cipher={})",
                    pass_label,
                    profile.profile_key(),
                    p_status,
                    p_reason,
                    total_fmt,
                    cipher_cnt
                );
                let msg = if !p_reason.is_empty() {
                    format!("{} ({}): {}", profile.profile_key(), p_status, p_reason)
                } else {
                    format!("{}: нет доступных потоков (status={})", profile.profile_key(), p_status)
                };
                Err((None, Error::Api(msg), None))
            }
        }
    }

    /// Background pre-resolve variant with cooperative `AtomicU32` cancellation.
    /// Does not flush active visitorData or mutate active profile if cancelled.
    pub fn fetch_playback_cancellable(
        &self,
        video_id: &str,
        gen_tok: &std::sync::atomic::AtomicU32,
        expected_gen: u32,
    ) -> Result<PlaybackInfo> {
        use std::sync::atomic::Ordering;
        let is_cancelled = || gen_tok.load(Ordering::Acquire) != expected_gen;
        if is_cancelled() {
            return Err(Error::Api("preload cancelled".into()));
        }
        let profiles = self.playback_profiles();
        let start_idx = self.active_playback_profile_idx();
        let mut last_err = Error::Api("No InnerTube player profile returned playable streams".into());

        // Try up to 2 primary profiles in background preload to keep CPU/network light on webOS 3.5.
        let max_attempts = profiles.len().min(2);
        for offset in 0..max_attempts {
            if is_cancelled() {
                return Err(Error::Api("preload cancelled".into()));
            }
            let prof_idx = (start_idx + offset) % profiles.len();
            let profile = profiles[prof_idx];
            match self.try_playback_profile(video_id, profile, "preload") {
                Ok((cpn, mut info)) => {
                    if is_cancelled() {
                        return Err(Error::Api("preload cancelled".into()));
                    }
                    self.hydrate_playback_info(video_id, &cpn, profile, &mut info);
                    return Ok(info);
                }
                Err((_, err, _)) => {
                    last_err = err;
                }
            }
        }
        Err(last_err)
    }

    pub fn fetch_playback_excluding(&self, video_id: &str, excluded_profiles: &[&str]) -> Result<PlaybackInfo> {
        let profiles = self.playback_profiles();
        let start_idx = self.active_playback_profile_idx();
        let mut last_err = Error::Api("No InnerTube player profile returned playable streams".into());
        let mut fallback_info: Option<(ClientProfile, String, PlaybackInfo)> = None;
        let mut saw_js_403 = false;

        rusttube_core::rt_info!(
            "innertube",
            "fetch_playback video_id={} signed_in={} start_profile={} excluded={:?}",
            video_id,
            self.is_signed_in(),
            profiles[start_idx].profile_key(),
            excluded_profiles
        );

        for offset in 0..profiles.len() {
            let prof_idx = (start_idx + offset) % profiles.len();
            let profile = profiles[prof_idx];
            if excluded_profiles.iter().any(|&ex| ex == profile.profile_key() || ex == profile.client_name()) {
                rusttube_core::rt_debug!(
                    "innertube",
                    "pass=0 skipping excluded profile {}",
                    profile.profile_key()
                );
                continue;
            }
            match self.try_playback_profile(video_id, profile, "pass=0") {
                Ok((cpn, mut info)) => {
                    self.set_active_playback_profile_idx(prof_idx);
                    self.hydrate_playback_info(video_id, &cpn, profile, &mut info);
                    return Ok(info);
                }
                Err((forbidden_code, err, fb)) => {
                    if forbidden_code.is_some() && profile.requires_js_decipher() {
                        saw_js_403 = true;
                    }
                    last_err = err;
                    if fallback_info.is_none() {
                        if let Some((cpn, info)) = fb {
                            fallback_info = Some((profile, cpn, info));
                        }
                    }
                }
            }
        }

        // Targeted refresh with fresh visitorData (and stale base.js invalidation if needed)
        // when pass=0 exhausted all profiles (e.g. visitorData flagged or stale player JS).
        let invalidated_js = if saw_js_403 {
            self.invalidate_decipherer_if_stale(std::time::Duration::from_secs(300))
        } else {
            false
        };
        rusttube_core::rt_warn!(
            "innertube",
            "video_id={} pass=0 exhausted — clearing visitorData (js_invalidated={}) and retrying primary profiles",
            video_id,
            invalidated_js
        );
        self.clear_visitor_data();

        let mut retry_candidates: Vec<ClientProfile> = Vec::with_capacity(3);
        for cand in [profiles[0], ClientProfile::TvDowngraded, ClientProfile::IosProducer] {
            if !retry_candidates.contains(&cand)
                && !excluded_profiles
                    .iter()
                    .any(|&ex| ex == cand.profile_key() || ex == cand.client_name())
            {
                retry_candidates.push(cand);
            }
        }

        for retry_prof in retry_candidates {
            match self.try_playback_profile(video_id, retry_prof, "pass=refresh") {
                Ok((cpn, mut info)) => {
                    if let Some(idx) = profiles.iter().position(|&p| p == retry_prof) {
                        self.set_active_playback_profile_idx(idx);
                    }
                    self.hydrate_playback_info(video_id, &cpn, retry_prof, &mut info);
                    return Ok(info);
                }
                Err((_, err, fb)) => {
                    last_err = err;
                    if fallback_info.is_none() {
                        if let Some((cpn, info)) = fb {
                            fallback_info = Some((retry_prof, cpn, info));
                        }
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
        let live_chat_token = find_live_chat_token_in_next(&root);
        let (view_count, like_count_text, publish_date, description, channel_avatar_url) = collect_primary_info(&root);
        Ok(NextDetails { related, chapters, comments_token, live_chat_token, view_count, like_count_text, publish_date, description, channel_avatar_url })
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
        if start > end {
            return Vec::new();
        }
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

    pub fn search_continuation(&self, token: &str) -> Result<FeedPage> {
        let order = if self.is_signed_in() {
            [ClientProfile::TvHtml5, ClientProfile::Web]
        } else {
            [ClientProfile::Web, ClientProfile::TvHtml5]
        };
        for profile in order {
            if let Ok(root) = self.post("search", profile, vec![("continuation", JsonValue::String(token.into()))]) {
                let mut feed = parse_feed_page(&root);
                if feed.shelves.is_empty() {
                    let mut loose = Vec::new();
                    collect_videos(&root, &mut loose);
                    if !loose.is_empty() {
                        feed.shelves.push(Shelf {
                            id: "search_continuation".into(),
                            title: String::new(),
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
        Err(Error::Api("No search continuation results".into()))
    }

    pub fn browse_continuation(&self, token: &str) -> Result<FeedPage> {
        let root = self.post("browse", ClientProfile::TvHtml5, vec![("continuation", JsonValue::String(token.into()))])
            .or_else(|_| self.post("browse", ClientProfile::Web, vec![("continuation", JsonValue::String(token.into()))]))?;
        Ok(parse_feed_page(&root))
    }

    pub fn browse_channel(&self, channel_id: &str, tab_params: Option<&str>) -> Result<ChannelPage> {
        let mut fields = vec![("browseId", JsonValue::String(channel_id.into()))];
        if let Some(p) = tab_params {
            if !p.is_empty() {
                fields.push(("params", JsonValue::String(p.into())));
            }
        }
        if self.is_signed_in() {
            let mut tv_sub = false;
            if let Ok(tv_root) = self.post("browse", ClientProfile::TvHtml5, fields.clone()) {
                let tv_page = parse_channel_page(&tv_root, channel_id, tab_params);
                tv_sub = tv_page.is_subscribed;
                if !tv_page.shelves.is_empty() && !tv_page.tabs.is_empty() {
                    return Ok(tv_page);
                }
                if let Ok(web_root) = self.post("browse", ClientProfile::Web, fields) {
                    let mut web_page = parse_channel_page(&web_root, channel_id, tab_params);
                    if tv_sub {
                        web_page.is_subscribed = true;
                    }
                    if !web_page.shelves.is_empty() || tv_page.shelves.is_empty() {
                        return Ok(web_page);
                    }
                }
                return Ok(tv_page);
            }
            let web_root = self.post("browse", ClientProfile::Web, fields)?;
            let mut web_page = parse_channel_page(&web_root, channel_id, tab_params);
            if tv_sub {
                web_page.is_subscribed = true;
            }
            return Ok(web_page);
        }

        let root = self
            .post("browse", ClientProfile::Web, fields.clone())
            .or_else(|_| self.post("browse", ClientProfile::TvHtml5, fields))?;
        Ok(parse_channel_page(&root, channel_id, tab_params))
    }

    pub fn browse_channel_continuation(&self, token: &str) -> Result<(Vec<VideoItem>, Option<String>)> {
        let fields = vec![("continuation", JsonValue::String(token.into()))];
        let root = self
            .post("browse", ClientProfile::Web, fields.clone())
            .or_else(|_| self.post("browse", ClientProfile::TvHtml5, fields))?;
        let mut items = Vec::new();
        collect_videos(&root, &mut items);
        let next_tok = find_continuation_token(&root);
        Ok((items, next_tok))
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

    pub fn add_to_playlist(&self, playlist_id: &str, video_id: &str) -> Result<()> {
        let action = JsonValue::object(vec![
            ("action", JsonValue::String("ACTION_ADD_VIDEO".into())),
            ("addedVideoId", JsonValue::String(video_id.into())),
        ]);
        let _ = self.post("browse/edit_playlist", ClientProfile::TvHtml5, vec![
            ("playlistId", JsonValue::String(playlist_id.into())),
            ("actions", JsonValue::Array(vec![action])),
        ])?;
        Ok(())
    }

    pub fn fetch_user_playlists(&self, video_id: &str) -> Result<Vec<(String, String)>> {
        const MAX_WALK_DEPTH: usize = 48;
        fn collect_add_to_options(node: &JsonValue, out: &mut Vec<(String, String)>, depth: usize) {
            if depth >= MAX_WALK_DEPTH {
                return;
            }
            match node {
                JsonValue::Object(map) => {
                    if let Some(opt) = map.get("playlistAddToOptionRenderer") {
                        let pid = opt.get("playlistId").and_then(JsonValue::as_str).unwrap_or("");
                        let title = opt.get("title").and_then(JsonValue::yt_text).unwrap_or_default();
                        if !pid.is_empty() && !title.is_empty() && !out.iter().any(|(id, _)| id == pid) {
                            out.push((pid.to_string(), title));
                        }
                    }
                    if let Some(pl) = map.get("playlistRenderer").or_else(|| map.get("gridPlaylistRenderer")) {
                        let pid = pl.get("playlistId").and_then(JsonValue::as_str).unwrap_or("");
                        let title = pl.get("title").and_then(JsonValue::yt_text).unwrap_or_default();
                        if !pid.is_empty() && !title.is_empty() && !out.iter().any(|(id, _)| id == pid) {
                            out.push((pid.to_string(), title));
                        }
                    }
                    for v in map.values() {
                        collect_add_to_options(v, out, depth + 1);
                    }
                }
                JsonValue::Array(arr) => {
                    for it in arr {
                        collect_add_to_options(it, out, depth + 1);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        if let Ok(root) = self.post(
            "playlist/get_add_to_playlist",
            ClientProfile::TvHtml5,
            vec![("videoIds", JsonValue::Array(vec![JsonValue::String(video_id.into())]))],
        ) {
            collect_add_to_options(&root, &mut out, 0);
        }
        if out.is_empty() {
            if let Ok(root) = self.post(
                "browse",
                ClientProfile::TvHtml5,
                vec![("browseId", JsonValue::String("FEplaylist_aggregation".into()))],
            ) {
                collect_add_to_options(&root, &mut out, 0);
            }
        }
        Ok(out)
    }

    pub fn send_feedback(&self, feedback_token: &str) -> Result<()> {
        if feedback_token.is_empty() {
            return Ok(());
        }
        let _ = self.post(
            "feedback",
            ClientProfile::TvHtml5,
            vec![(
                "feedbackTokens",
                JsonValue::Array(vec![JsonValue::String(feedback_token.into())]),
            )],
        )?;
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
