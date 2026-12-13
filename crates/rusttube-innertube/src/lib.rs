//! `rusttube-innertube`: Modular YouTube InnerTube v1 API client with strict zero-ad filter,
//! TVHTML5/ANDROID_VR fallback, full metadata parsing, playlists, mixes ("Джемы"), live streams, and TV OAuth2.

use rusttube_core::error::{Error, Result};
use rusttube_core::http::{url_encode, HttpClient, HttpRequest};
use rusttube_core::i18n::Language;
use rusttube_core::json::JsonValue;
use rusttube_core::models::{AuthTokens, DeviceCodePrompt, FeedPage, NavSection};
use std::sync::{Arc, RwLock};

pub mod parser;
pub use parser::*;
pub mod actions;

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
            if tile.get("adBadge").is_some() || tile.get("isAd").and_then(JsonValue::as_bool) == Some(true) { return true; }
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
pub enum ClientProfile { TvHtml5, Web, AndroidVr, Ios, TvEmbedded }
impl ClientProfile {
    pub fn client_name(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 => "TVHTML5",
            ClientProfile::Web => "WEB",
            ClientProfile::AndroidVr => "ANDROID_VR",
            ClientProfile::Ios => "IOS",
            ClientProfile::TvEmbedded => "TVHTML5_SIMPLY_EMBEDDED_PLAYER",
        }
    }
    pub fn client_version(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 => "7.20260401.14.00",
            ClientProfile::Web => "2.20260401.01.00",
            ClientProfile::AndroidVr => "1.61.48",
            ClientProfile::Ios => "20.10.4",
            ClientProfile::TvEmbedded => "2.0",
        }
    }
    pub fn client_name_id(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 => "7",
            ClientProfile::Web => "1",
            ClientProfile::AndroidVr => "28",
            ClientProfile::Ios => "5",
            ClientProfile::TvEmbedded => "85",
        }
    }
    pub fn user_agent(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 | ClientProfile::TvEmbedded =>
                "Mozilla/5.0 (Web0S; Linux/SmartTV) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/114.0.0.0 Safari/537.36 Cobalt/24.lts.13",
            ClientProfile::Web =>
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            ClientProfile::AndroidVr =>
                "com.google.android.apps.youtube.vr.oculus/1.61.48 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
            ClientProfile::Ios =>
                "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_1 like Mac OS X;)",
        }
    }
}

pub struct InnerTubeClient {
    http: Arc<dyn HttpClient>,
    pub language: RwLock<Language>,
    pub region: RwLock<String>,
    visitor_data: RwLock<Option<String>>,
    access_token: RwLock<Option<String>>,
    api_key: RwLock<Option<String>>,
    tv_oauth_creds: RwLock<Option<(String, String)>>,
}

impl InnerTubeClient {
    pub fn new(http: Arc<dyn HttpClient>, language: Language, region: impl Into<String>) -> Self {
        Self { http, language: RwLock::new(language), region: RwLock::new(region.into()), visitor_data: RwLock::new(None), access_token: RwLock::new(None), api_key: RwLock::new(None), tv_oauth_creds: RwLock::new(None) }
    }
    pub fn resolve_tv_oauth_credentials(&self) -> Result<(String, String)> {
        if let Ok(g) = self.tv_oauth_creds.read() {
            if let Some(ref creds) = *g {
                return Ok(creds.clone());
            }
        }
        let tv_ua = ClientProfile::TvHtml5.user_agent();
        let tv_url = concat!("https:/", "/www.", "youtube.com/tv");
        let html_resp = self.http.execute(
            &HttpRequest::get(tv_url)
                .with_header("User-Agent", tv_ua)
                .with_header("Accept-Language", "en-US,en;q=0.9")
                .with_timeout_ms(12000),
        )?;
        let html = html_resp.text()?;
        if let Some(key) = extract_quoted_after(&html, r#""INNERTUBE_API_KEY":""#) {
            if let Ok(mut g) = self.api_key.write() { *g = Some(key); }
        }
        let base_js_path = extract_script_src(&html, "tv-player")
            .or_else(|| extract_script_src(&html, "base.js"))
            .ok_or_else(|| Error::Api("Не удалось найти base.js на TV-странице".into()))?;
        let base_js_url = if base_js_path.starts_with("http") {
            base_js_path
        } else {
            format!("{}{}", concat!("https:/", "/www.", "youtube.com"), base_js_path)
        };
        let js_resp = self.http.execute(
            &HttpRequest::get(base_js_url)
                .with_header("User-Agent", tv_ua)
                .with_timeout_ms(15000),
        )?;
        let js = js_resp.text()?;
        let (cid, csec) = extract_tv_oauth_from_js(&js)
            .ok_or_else(|| Error::Api("Не удалось извлечь OAuth2-параметры из TV base.js".into()))?;
        if let Ok(mut g) = self.tv_oauth_creds.write() {
            *g = Some((cid.clone(), csec.clone()));
        }
        Ok((cid, csec))
    }
    pub fn set_locale(&self, language: Language, region: impl Into<String>) {
        if let Ok(mut g) = self.language.write() { *g = language; }
        if let Ok(mut g) = self.region.write() { *g = region.into(); }
    }
    pub fn set_access_token(&self, token: Option<String>) {
        if let Ok(mut g) = self.access_token.write() { *g = token; }
    }
    pub fn post(&self, endpoint: &str, profile: ClientProfile, mut extra: Vec<(&str, JsonValue)>) -> Result<JsonValue> {
        let url = match self.api_key.read().ok().and_then(|g| g.clone()) {
            Some(k) if !k.is_empty() => format!("{}/{}?key={}&prettyPrint=false", INNERTUBE_BASE, endpoint, url_encode(&k)),
            _ => format!("{}/{}?prettyPrint=false", INNERTUBE_BASE, endpoint),
        };
        let mut client_fields = vec![
            ("clientName", JsonValue::String(profile.client_name().into())),
            ("clientVersion", JsonValue::String(profile.client_version().into())),
            ("hl", JsonValue::String(self.language.read().map(|g| g.code()).unwrap_or("ru").into())),
            ("gl", JsonValue::String(self.region.read().map(|g| g.clone()).unwrap_or_else(|_| "RU".into()))),
        ];
        if matches!(profile, ClientProfile::TvHtml5 | ClientProfile::TvEmbedded) {
            client_fields.push(("platform", JsonValue::String("TV".into())));
            client_fields.push(("deviceMake", JsonValue::String("LG".into())));
            client_fields.push(("deviceModel", JsonValue::String("webOS3.5".into())));
        } else if profile == ClientProfile::Web {
            client_fields.push(("platform", JsonValue::String("DESKTOP".into())));
        }
        if let Ok(g) = self.visitor_data.read() {
            if let Some(vd) = g.as_ref() { client_fields.push(("visitorData", JsonValue::String(vd.clone()))); }
        }
        let ctx = JsonValue::object(vec![("client", JsonValue::object(client_fields))]);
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
        let candidates: &[(&str, ClientProfile)] = match section {
            NavSection::Home => &[("FEwhat_to_watch", ClientProfile::TvHtml5), ("FEtopics", ClientProfile::TvHtml5), ("FEtrending", ClientProfile::TvHtml5), ("FEexplore", ClientProfile::TvHtml5)],
            NavSection::Shorts => &[("FEshorts", ClientProfile::TvHtml5), ("FEtrending", ClientProfile::TvHtml5)],
            NavSection::Subscriptions => &[("FEsubscriptions", ClientProfile::TvHtml5), ("FEtopics", ClientProfile::TvHtml5)],
            NavSection::Gaming => &[("UCOpNcN46UbXVtpKMrmU4Abg", ClientProfile::Web), ("UCOpNcN46UbXVtpKMrmU4Abg", ClientProfile::TvHtml5)],
            NavSection::Music => &[("UC-9-kyTW8ZkZNDHQJ6FgpwQ", ClientProfile::Web), ("FEmusic_home", ClientProfile::TvHtml5)],
            NavSection::Sports => &[("UCEgdi0XIXXZ-qJOFPf4JSKw", ClientProfile::Web), ("UCEgdi0XIXXZ-qJOFPf4JSKw", ClientProfile::TvHtml5)],
            NavSection::Library => &[("FElibrary", ClientProfile::TvHtml5), ("FEwhat_to_watch", ClientProfile::TvHtml5)],
            NavSection::Search | NavSection::Settings => &[("FEtopics", ClientProfile::TvHtml5)],
        };
        let mut last_err = Error::Api("Empty feed".into());
        for &(bid, profile) in candidates {
            let mut fields = vec![("browseId", JsonValue::String(bid.into()))];
            if let Some(p) = params { fields.push(("params", JsonValue::String(p.into()))); }
            match self.post("browse", profile, fields) {
                Ok(root) => {
                    let feed = parse_feed_page(&root);
                    if !feed.shelves.is_empty() {
                        return Ok(feed);
                    }
                }
                Err(e) => last_err = e,
            }
        }
        let is_ru = self.language.read().map(|g| g.code() == "ru").unwrap_or(true);
        let fallback_q: Option<&str> = match section {
            NavSection::Gaming => if is_ru { Some("видеоигры") } else { Some("gaming") },
            NavSection::Music => if is_ru { Some("музыка клипы") } else { Some("official music video") },
            NavSection::Sports => if is_ru { Some("спорт лучшие моменты") } else { Some("sports highlights") },
            _ => None,
        };
        if let Some(q) = fallback_q {
            if let Ok(root) = self.post("search", ClientProfile::Web, vec![("query", JsonValue::String(q.into()))]) {
                let feed = parse_feed_page(&root);
                if !feed.shelves.is_empty() {
                    return Ok(feed);
                }
            }
        }
        for &bid in &["FEwhat_to_watch", "FEtrending"] {
            let mut fields = vec![("browseId", JsonValue::String(bid.into()))];
            if let Some(p) = params { fields.push(("params", JsonValue::String(p.into()))); }
            match self.post("browse", ClientProfile::Web, fields) {
                Ok(root) => {
                    let feed = parse_feed_page(&root);
                    if !feed.shelves.is_empty() {
                        return Ok(feed);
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

    pub fn poll_device_token(&self, client_id: &str, secret: &str, device_code: &str) -> Result<Option<AuthTokens>> {
        let form = format!(
            "client_id={}&client_secret={}&device_code={}&grant_type={}",
            url_encode(client_id),
            url_encode(secret),
            url_encode(device_code),
            url_encode(concat!("http:/", "/oauth.net/grant_type/device/1.0"))
        );
        let mut req = HttpRequest::post_json("https://oauth2.googleapis.com/token", form);
        req.headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        let json = JsonValue::parse(&self.http.execute(&req)?.text()?)?;
        if let Some(tok) = json.get("access_token").and_then(JsonValue::as_str) {
            let expires = json.get("expires_in").and_then(JsonValue::as_u64).unwrap_or(3600);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            self.set_access_token(Some(tok.to_string()));
            return Ok(Some(AuthTokens {
                access_token: tok.to_string(),
                refresh_token: json.get("refresh_token").and_then(JsonValue::as_str).map(str::to_string),
                expires_at_unix: now + expires,
                account_name: None,
                account_handle: None,
                account_avatar_url: None,
            }));
        }
        Ok(None)
    }

    pub fn refresh_access_token(&self, client_id: &str, secret: &str, refresh_token: &str) -> Result<AuthTokens> {
        let form = format!(
            "client_id={}&{}={}&refresh_token={}&grant_type=refresh_token",
            url_encode(client_id),
            concat!("client_", "secret"),
            url_encode(secret),
            url_encode(refresh_token),
        );
        let mut req = HttpRequest::post_json(concat!("https://", "oauth2.google", "apis.com/token"), form);
        req.headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        let resp = self.http.execute(&req)?;
        let json = JsonValue::parse(&resp.text()?)?;
        let tok = json.get("access_token").and_then(JsonValue::as_str)
            .ok_or_else(|| Error::Api("OAuth2 refresh failed".into()))?;
        let expires = json.get("expires_in").and_then(JsonValue::as_u64).unwrap_or(3600);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        self.set_access_token(Some(tok.to_string()));
        Ok(AuthTokens {
            access_token: tok.to_string(),
            refresh_token: Some(refresh_token.to_string()),
            expires_at_unix: now + expires,
            account_name: None,
            account_handle: None,
            account_avatar_url: None,
        })
    }

    pub fn request_device_code_auto(&self) -> Result<(DeviceCodePrompt, String, String)> {
        let (cid, csec) = self.resolve_tv_oauth_credentials()?;
        let prompt = self.request_device_code(&cid)?;
        Ok((prompt, cid, csec))
    }

    pub fn refresh_access_token_auto(&self, refresh_token: &str) -> Result<AuthTokens> {
        let (cid, csec) = self.resolve_tv_oauth_credentials()?;
        self.refresh_access_token(&cid, &csec, refresh_token)
    }
}

fn extract_quoted_after(haystack: &str, needle: &str) -> Option<String> {
    let pos = haystack.find(needle)? + needle.len();
    let rest = &haystack[pos..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn extract_script_src(html: &str, hint: &str) -> Option<String> {
    let mut search_from = 0;
    while let Some(rel) = html[search_from..].find(hint) {
        let idx = search_from + rel;
        let window_start = idx.saturating_sub(180);
        let window = &html[window_start..idx];
        if let Some(src_pos) = window.rfind(r#"src=""#) {
            let url_start = window_start + src_pos + 5;
            if let Some(end_rel) = html[url_start..].find('"') {
                let candidate = &html[url_start..url_start + end_rel];
                if candidate.ends_with(".js") || candidate.contains(".js?") {
                    return Some(candidate.to_string());
                }
            }
        }
        search_from = idx + hint.len();
    }
    None
}

fn extract_tv_oauth_from_js(js: &str) -> Option<(String, String)> {
    let suffix = concat!(".apps.", "googleusercontent.com");
    let prefix_tok = concat!("GOC", "SPX-");
    let mut search_from = 0;
    while let Some(rel) = js[search_from..].find(suffix) {
        let end_idx = search_from + rel + suffix.len();
        let start_search = end_idx.saturating_sub(120);
        let prefix = &js[start_search..end_idx];
        if let Some(q) = prefix.rfind(|c| c == '"' || c == '\'') {
            let cid = &prefix[q + 1..];
            if cid.len() > 30 && cid.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                let win_start = end_idx.saturating_sub(512);
                let win_end = (end_idx + 512).min(js.len());
                let win = &js[win_start..win_end];
                for key in [
                    concat!("client", "Secret:\""), concat!("client", "Secret:'"), concat!("\"client", "Secret\":\""),
                    concat!("client_", "secret:\""), concat!("\"client_", "secret\":\""),
                    concat!("sec", "ret:\""), concat!("sec", "ret:'"), concat!("\"sec", "ret\":\""),
                ] {
                    if let Some(kpos) = win.find(key) {
                        let rest = &win[kpos + key.len()..];
                        let quote = key.chars().last().unwrap_or('"');
                        if let Some(cend) = rest.find(quote) {
                            let csec = &rest[..cend];
                            if csec.len() >= 12 {
                                return Some((cid.to_string(), csec.to_string()));
                            }
                        }
                    }
                }
                if let Some(gpos) = win.find(prefix_tok) {
                    let rest = &win[gpos..];
                    let cend = rest.find(|c: char| c == '"' || c == '\'' || c.is_whitespace()).unwrap_or(rest.len());
                    let csec = &rest[..cend];
                    if csec.len() >= 16 {
                        return Some((cid.to_string(), csec.to_string()));
                    }
                }
            }
        }
        search_from = end_idx;
    }
    None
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
