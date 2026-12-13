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
}

pub struct InnerTubeClient {
    http: Arc<dyn HttpClient>,
    pub language: RwLock<Language>,
    pub region: RwLock<String>,
    visitor_data: RwLock<Option<String>>,
    access_token: RwLock<Option<String>>,
}

impl InnerTubeClient {
    pub fn new(http: Arc<dyn HttpClient>, language: Language, region: impl Into<String>) -> Self {
        Self { http, language: RwLock::new(language), region: RwLock::new(region.into()), visitor_data: RwLock::new(None), access_token: RwLock::new(None) }
    }
    pub fn set_locale(&self, language: Language, region: impl Into<String>) {
        if let Ok(mut g) = self.language.write() { *g = language; }
        if let Ok(mut g) = self.region.write() { *g = region.into(); }
    }
    pub fn set_access_token(&self, token: Option<String>) {
        if let Ok(mut g) = self.access_token.write() { *g = token; }
    }
    pub fn post(&self, endpoint: &str, profile: ClientProfile, mut extra: Vec<(&str, JsonValue)>) -> Result<JsonValue> {
        let url = format!("{}/{}?prettyPrint=false", INNERTUBE_BASE, endpoint);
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
        let candidates: &[&str] = match section {
            NavSection::Home => &["FEwhat_to_watch", "FEtopics", "FEtrending", "FEexplore"],
            NavSection::Shorts => &["FEshorts", "FEtrending"],
            NavSection::Subscriptions => &["FEsubscriptions", "FEtopics"],
            NavSection::Music => &["FEmusic_home", "FEtopics"],
            NavSection::Library => &["FElibrary", "FEwhat_to_watch"],
            NavSection::Search | NavSection::Settings => &["FEtopics"],
        };
        let mut last_err = Error::Api("Empty feed".into());
        for &bid in candidates {
            let mut fields = vec![("browseId", JsonValue::String(bid.into()))];
            if let Some(p) = params { fields.push(("params", JsonValue::String(p.into()))); }
            match self.post("browse", ClientProfile::TvHtml5, fields) {
                Ok(root) => {
                    let feed = parse_feed_page(&root);
                    if !feed.shelves.is_empty() {
                        return Ok(feed);
                    }
                }
                Err(e) => last_err = e,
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
            url_encode("urn:ietf:params:oauth:grant-type:device_code")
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
            account_avatar_url: None,
        })
    }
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
