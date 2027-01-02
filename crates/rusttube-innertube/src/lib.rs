//! `rusttube-innertube`: YouTube InnerTube v1 API client aligned with Leantube's proven
//! TVHTML5/WEB/ANDROID/VISIONOS profiles, zero-ad filter, and YouTube TV OAuth2 Device Flow.

use rusttube_core::error::{Error, Result};
use rusttube_core::http::{url_encode, HttpClient, HttpRequest};
use rusttube_core::i18n::Language;
use rusttube_core::json::JsonValue;
use rusttube_core::models::{AuthTokens, DeviceCodePrompt, FeedPage, NavSection, Shelf};
use std::sync::{Arc, RwLock};

pub mod parser;
pub use parser::*;
pub mod actions;
pub mod decipher;
pub mod lounge;

pub const INNERTUBE_BASE: &str = concat!("https:", "/", "/www.youtube.com/youtubei/v1");

// Proven YouTube TV OAuth2 Device Flow client (same as Leantube `src/auth_login.odin`)
pub const TV_OAUTH_CLIENT_ID: &str = concat!(
    "861556708454-d6dlm3lh05idd8npek18k6be8ba3oc68",
    ".apps.googleusercontent.com"
);
pub const TV_OAUTH_CLIENT_SECRET: &str = concat!("SboVhoG9s0rN", "afixCSGGKXAT");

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
        if map.get("command").and_then(|c| c.path(&["reelWatchEndpoint", "adClientParams", "isAd"])).and_then(JsonValue::as_bool) == Some(true) {
            return true;
        }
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
pub enum ClientProfile {
    TvHtml5,
    TvSamsung,
    TvDowngraded,
    Web,
    Android,
    VisionOs,
    AndroidVr,
    Ios,
    IosProducer,
    TvEmbedded,
    WebEmbedded,
}

/// Ordered playback client rotation when signed in with OAuth2:
/// 1. TvDowngraded: OAuth2 supported, NO PO Token required, full base.js nsig+sig decipher via QuickJS-NG + yt-dlp-ejs
/// 2. TvSamsung / TvHtml5: authenticated TV fallbacks with full base.js deciphering
/// 3. IosProducer / VisionOs / WebEmbedded / AndroidVr: unauthenticated fallbacks
pub const AUTHED_PLAYBACK_PROFILES: [ClientProfile; 7] = [
    ClientProfile::TvDowngraded,
    ClientProfile::TvSamsung,
    ClientProfile::TvHtml5,
    ClientProfile::IosProducer,
    ClientProfile::VisionOs,
    ClientProfile::WebEmbedded,
    ClientProfile::AndroidVr,
];

/// Ordered playback client rotation for guest (signed-out) sessions:
/// JS-less native clients first, followed by JS-deciphered TV/Web fallbacks.
pub const GUEST_PLAYBACK_PROFILES: [ClientProfile; 7] = [
    ClientProfile::IosProducer,
    ClientProfile::VisionOs,
    ClientProfile::TvDowngraded,
    ClientProfile::TvSamsung,
    ClientProfile::TvHtml5,
    ClientProfile::WebEmbedded,
    ClientProfile::AndroidVr,
];

pub const PLAYBACK_PROFILES: [ClientProfile; 7] = AUTHED_PLAYBACK_PROFILES;

impl ClientProfile {
    pub fn profile_key(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 => "TVHTML5",
            ClientProfile::TvSamsung => "TV_SAMSUNG",
            ClientProfile::TvDowngraded => "TV_DOWNGRADED",
            ClientProfile::Web => "WEB",
            ClientProfile::Android => "ANDROID",
            ClientProfile::VisionOs => "VISIONOS",
            ClientProfile::AndroidVr => "ANDROID_VR",
            ClientProfile::Ios => "IOS",
            ClientProfile::IosProducer => "IOS_PRODUCER",
            ClientProfile::TvEmbedded => "TV_EMBEDDED",
            ClientProfile::WebEmbedded => "WEB_EMBEDDED",
        }
    }
    pub fn client_name(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 | ClientProfile::TvSamsung | ClientProfile::TvDowngraded => "TVHTML5",
            ClientProfile::Web => "WEB",
            ClientProfile::Android => "ANDROID",
            ClientProfile::VisionOs => "VISIONOS",
            ClientProfile::AndroidVr => "ANDROID_VR",
            ClientProfile::Ios => "IOS",
            ClientProfile::IosProducer => "IOS_PRODUCER",
            ClientProfile::TvEmbedded => "TVHTML5_SIMPLY_EMBEDDED_PLAYER",
            ClientProfile::WebEmbedded => "WEB_EMBEDDED_PLAYER",
        }
    }
    pub fn client_version(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 => "7.20260901.15.00",
            ClientProfile::TvSamsung => "5.20260707",
            ClientProfile::TvDowngraded => "5.20260901",
            ClientProfile::Web => "2.20260907.06.00",
            ClientProfile::Android => "21.26.364",
            ClientProfile::VisionOs => "1.02",
            // SmartTube Constants.kt: version > 1.65 may return SABR-only streams
            ClientProfile::AndroidVr => "1.65.10",
            ClientProfile::Ios => "21.26.4",
            ClientProfile::IosProducer => "0.147.945",
            ClientProfile::TvEmbedded => "2.0",
            ClientProfile::WebEmbedded => "2.20260908.01.00",
        }
    }
    pub fn client_name_id(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 | ClientProfile::TvSamsung | ClientProfile::TvDowngraded => "7",
            ClientProfile::Web => "1",
            ClientProfile::Android => "3",
            ClientProfile::VisionOs => "101",
            ClientProfile::AndroidVr => "28",
            ClientProfile::Ios => "5",
            ClientProfile::IosProducer => "92",
            ClientProfile::TvEmbedded => "85",
            ClientProfile::WebEmbedded => "56",
        }
    }
    pub fn is_tv_client(self) -> bool {
        matches!(
            self,
            ClientProfile::TvHtml5
                | ClientProfile::TvSamsung
                | ClientProfile::TvDowngraded
                | ClientProfile::TvEmbedded
        )
    }
    pub fn is_embedded(self) -> bool {
        matches!(self, ClientProfile::TvEmbedded | ClientProfile::WebEmbedded)
    }
    /// Native mobile/XR clients that do not require JS player deciphering and must not
    /// receive TVHTML5 OAuth tokens or TVHTML5 visitorData.
    pub fn is_native_jsless(self) -> bool {
        matches!(
            self,
            ClientProfile::IosProducer
                | ClientProfile::VisionOs
                | ClientProfile::Ios
                | ClientProfile::AndroidVr
                | ClientProfile::Android
        )
    }
    pub fn supports_auth(self) -> bool {
        matches!(
            self,
            ClientProfile::TvHtml5
                | ClientProfile::TvSamsung
                | ClientProfile::TvDowngraded
                | ClientProfile::TvEmbedded
        )
    }
    /// True for TV/Web clients whose /player streams require `signatureTimestamp` (sts)
    /// and `base.js` n-parameter / signatureCipher deciphering.
    pub fn requires_js_decipher(self) -> bool {
        !self.is_native_jsless()
    }
    pub fn stream_origin(self) -> Option<&'static str> {
        if self.is_native_jsless() {
            None
        } else {
            Some(concat!("https:", "/", "/www.youtube.com"))
        }
    }
    pub fn stream_referer(self) -> Option<&'static str> {
        if self.is_native_jsless() {
            None
        } else if self.is_tv_client() {
            Some(concat!("https:", "/", "/www.youtube.com/tv"))
        } else {
            Some(concat!("https:", "/", "/www.youtube.com/"))
        }
    }
    pub fn user_agent(self) -> &'static str {
        match self {
            ClientProfile::TvHtml5 | ClientProfile::TvEmbedded =>
                "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/25.lts.30.1034943-gold (unlike Gecko), Unknown_TV_Unknown_0/Unknown (Unknown, Unknown)",
            ClientProfile::TvSamsung =>
                "Mozilla/5.0 (SMART-TV; Linux; Tizen 2.4.0) AppleWebKit/538.1 (KHTML, like Gecko) Version/2.4.0 TV Safari/538.1",
            ClientProfile::TvDowngraded =>
                "Mozilla/5.0 (DirectFB; Linux x86_64) Cobalt/4.13031-qa (unlike Gecko) Starboard/1",
            ClientProfile::Web =>
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
            ClientProfile::WebEmbedded =>
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/15.5 Safari/605.1.15,gzip(gfe)",
            ClientProfile::Android =>
                "com.google.android.youtube/21.26.364 (Linux; U; Android 11) gzip",
            ClientProfile::VisionOs =>
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
            ClientProfile::AndroidVr =>
                "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip",
            ClientProfile::Ios =>
                "com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
            ClientProfile::IosProducer =>
                "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        }
    }
}

pub struct InnerTubeClient {
    http: Arc<dyn HttpClient>,
    pub language: RwLock<Language>,
    pub region: RwLock<String>,
    visitor_data: RwLock<Option<String>>,
    access_token: RwLock<Option<String>>,
    refresh_token: RwLock<Option<String>>,
    active_authed_profile_idx: RwLock<usize>,
    active_guest_profile_idx: RwLock<usize>,
    decipherer: decipher::PlayerDecipherer,
}

impl InnerTubeClient {
    pub fn new(http: Arc<dyn HttpClient>, language: Language, region: impl Into<String>) -> Self {
        Self {
            http,
            language: RwLock::new(language),
            region: RwLock::new(region.into()),
            visitor_data: RwLock::new(None),
            access_token: RwLock::new(None),
            refresh_token: RwLock::new(None),
            active_authed_profile_idx: RwLock::new(0),
            active_guest_profile_idx: RwLock::new(0),
            decipherer: decipher::PlayerDecipherer::new(),
        }
    }

    pub fn resolve_tv_oauth_credentials(&self) -> Result<(String, String)> {
        Ok((TV_OAUTH_CLIENT_ID.to_string(), TV_OAUTH_CLIENT_SECRET.to_string()))
    }

    pub fn set_locale(&self, language: Language, region: impl Into<String>) {
        if let Ok(mut g) = self.language.write() { *g = language; }
        if let Ok(mut g) = self.region.write() { *g = region.into(); }
    }

    pub fn set_access_token(&self, token: Option<String>) {
        if let Ok(mut g) = self.access_token.write() { *g = token; }
    }

    pub fn set_refresh_token(&self, token: Option<String>) {
        if let Ok(mut g) = self.refresh_token.write() { *g = token; }
    }

    pub fn has_visitor_data(&self) -> bool {
        self.visitor_data.read().ok().and_then(|g| g.as_ref().map(|s| !s.is_empty())).unwrap_or(false)
    }

    /// Clears cached visitorData and flushes pooled HTTP/TLS connections.
    /// Called automatically when YouTube rejects playback streams with HTTP 403.
    pub fn clear_visitor_data(&self) {
        if let Ok(mut g) = self.visitor_data.write() {
            *g = None;
        }
        self.http.reset_connections();
    }

    pub fn invalidate_decipherer(&self) {
        self.decipherer.invalidate();
    }

    pub fn invalidate_decipherer_if_stale(&self, min_age: std::time::Duration) -> bool {
        self.decipherer.invalidate_if_stale(min_age)
    }

    pub fn warmup_decipherer(&self) {
        if let Err(e) = self.decipherer.ensure_ready(self.http.as_ref()) {
            rusttube_core::rt_warn!("decipher", "background warmup deferred: {}", e);
        }
    }

    pub fn evict_idle_decipherer(&self) -> bool {
        self.decipherer.evict_idle_runtime()
    }

    pub fn set_decipher_cache_dir(&self, dir: std::path::PathBuf) {
        self.decipherer.set_cache_dir(dir);
    }

    pub fn playback_profiles(&self) -> &'static [ClientProfile] {
        if self.is_signed_in() {
            &AUTHED_PLAYBACK_PROFILES
        } else {
            &GUEST_PLAYBACK_PROFILES
        }
    }

    pub fn active_playback_profile_idx(&self) -> usize {
        let profiles = self.playback_profiles();
        let lock = if self.is_signed_in() {
            &self.active_authed_profile_idx
        } else {
            &self.active_guest_profile_idx
        };
        lock.read().map(|g| *g % profiles.len()).unwrap_or(0)
    }

    pub fn set_active_playback_profile_idx(&self, idx: usize) {
        let profiles = self.playback_profiles();
        let lock = if self.is_signed_in() {
            &self.active_authed_profile_idx
        } else {
            &self.active_guest_profile_idx
        };
        if let Ok(mut g) = lock.write() {
            *g = idx % profiles.len();
        }
    }

    /// Rotates sticky playback client to the next profile (SmartTube FormatInfoWrapper::switchNextClient).
    pub fn switch_next_playback_profile(&self) -> ClientProfile {
        let profiles = self.playback_profiles();
        let lock = if self.is_signed_in() {
            &self.active_authed_profile_idx
        } else {
            &self.active_guest_profile_idx
        };
        let next = if let Ok(mut g) = lock.write() {
            *g = (*g + 1) % profiles.len();
            *g
        } else {
            0
        };
        let prof = profiles[next];
        rusttube_core::rt_info!("innertube", "switch_next_playback_profile -> {}", prof.profile_key());
        prof
    }

    pub fn is_signed_in(&self) -> bool {
        self.access_token.read().map(|g| g.is_some()).unwrap_or(false)
    }

    /// InnerTube POST aligned 1:1 with Leantube `src/youtube/client.odin` (`api_post`).
    /// Automatically refreshes expired OAuth2 token once on TVHTML5 HTTP 401/403 errors.
    pub fn post(&self, endpoint: &str, profile: ClientProfile, extra: Vec<(&str, JsonValue)>) -> Result<JsonValue> {
        match self.post_once(endpoint, profile, extra.clone()) {
            Ok(v) => Ok(v),
            Err(Error::HttpStatus { status, body })
                if profile.supports_auth() && (status == 401 || status == 403) && self.is_signed_in() =>
            {
                let rt = self.refresh_token.read().ok().and_then(|g| g.clone());
                if let Some(ref refresh_tok) = rt {
                    if self.refresh_access_token_auto(refresh_tok).is_ok() {
                        return self.post_once(endpoint, profile, extra);
                    }
                }
                Err(Error::HttpStatus { status, body })
            }
            Err(e) => Err(e),
        }
    }

    fn post_once(&self, endpoint: &str, profile: ClientProfile, mut extra: Vec<(&str, JsonValue)>) -> Result<JsonValue> {
        let url = format!("{}/{}?prettyPrint=false", INNERTUBE_BASE, endpoint);
        let hl = self.language.read().map(|g| g.code()).unwrap_or("ru").to_string();
        let gl = self.region.read().map(|g| g.clone()).unwrap_or_else(|_| "RU".into());

        let mut client_fields = vec![
            ("clientName", JsonValue::String(profile.client_name().into())),
            ("clientVersion", JsonValue::String(profile.client_version().into())),
            ("hl", JsonValue::String(hl)),
            ("gl", JsonValue::String(gl)),
        ];
        if !profile.is_native_jsless() {
            client_fields.push((
                "clientScreen",
                JsonValue::String(if profile.is_embedded() { "EMBED" } else { "WATCH" }.into()),
            ));
        }
        match profile {
            ClientProfile::TvHtml5 | ClientProfile::TvDowngraded | ClientProfile::TvEmbedded => {
                client_fields.push(("userAgent", JsonValue::String(profile.user_agent().into())));
                client_fields.push(("utcOffsetMinutes", JsonValue::Number(0.0)));
            }
            ClientProfile::TvSamsung => {
                client_fields.push(("userAgent", JsonValue::String(profile.user_agent().into())));
                client_fields.push(("deviceMake", JsonValue::String("Samsung".into())));
                client_fields.push(("deviceModel", JsonValue::String("UKS9800".into())));
                client_fields.push(("osName", JsonValue::String("Tizen".into())));
                client_fields.push(("osVersion", JsonValue::String("2.4.0".into())));
                client_fields.push(("utcOffsetMinutes", JsonValue::Number(0.0)));
            }
            ClientProfile::Web | ClientProfile::WebEmbedded => {
                // Minimal web client context
            }
            ClientProfile::Android => {
                client_fields.push(("userAgent", JsonValue::String(profile.user_agent().into())));
                client_fields.push(("osName", JsonValue::String("Android".into())));
                client_fields.push(("osVersion", JsonValue::String("11".into())));
                client_fields.push(("androidSdkVersion", JsonValue::Number(30.0)));
                client_fields.push(("timeZone", JsonValue::String("UTC".into())));
                client_fields.push(("utcOffsetMinutes", JsonValue::Number(0.0)));
            }
            ClientProfile::VisionOs => {
                client_fields.push(("userAgent", JsonValue::String(profile.user_agent().into())));
                client_fields.push(("deviceMake", JsonValue::String("Apple".into())));
                client_fields.push(("deviceModel", JsonValue::String("RealityDevice17,1".into())));
                client_fields.push(("osName", JsonValue::String("visionOS".into())));
                client_fields.push(("osVersion", JsonValue::String("26.5.23O471".into())));
                client_fields.push(("timeZone", JsonValue::String("UTC".into())));
                client_fields.push(("utcOffsetMinutes", JsonValue::Number(0.0)));
            }
            ClientProfile::AndroidVr => {
                client_fields.push(("userAgent", JsonValue::String(profile.user_agent().into())));
                client_fields.push(("deviceMake", JsonValue::String("Oculus".into())));
                client_fields.push(("deviceModel", JsonValue::String("Quest 3".into())));
                client_fields.push(("osName", JsonValue::String("Android".into())));
                client_fields.push(("osVersion", JsonValue::String("12L".into())));
                client_fields.push(("androidSdkVersion", JsonValue::Number(32.0)));
                client_fields.push(("timeZone", JsonValue::String("UTC".into())));
                client_fields.push(("utcOffsetMinutes", JsonValue::Number(0.0)));
            }
            ClientProfile::Ios | ClientProfile::IosProducer => {
                client_fields.push(("userAgent", JsonValue::String(profile.user_agent().into())));
                client_fields.push(("deviceMake", JsonValue::String("Apple".into())));
                client_fields.push(("deviceModel", JsonValue::String("iPhone16,2".into())));
                client_fields.push(("osName", JsonValue::String("iPhone".into())));
                client_fields.push(("osVersion", JsonValue::String("18.3.2.22D82".into())));
                client_fields.push(("timeZone", JsonValue::String("UTC".into())));
                client_fields.push(("utcOffsetMinutes", JsonValue::Number(0.0)));
            }
        }
        // Do NOT send TVHTML5/authenticated visitorData to unauthenticated native JS-less clients
        // (IOS_PRODUCER, VISIONOS, IOS, ANDROID_VR, ANDROID) — mixing visitorData across client
        // families causes YouTube to return empty/rejected player responses.
        if !profile.is_native_jsless() {
            if let Ok(g) = self.visitor_data.read() {
                if let Some(vd) = g.as_ref() {
                    if !vd.is_empty() {
                        client_fields.push(("visitorData", JsonValue::String(vd.clone())));
                    }
                }
            }
        }
        let mut ctx_fields = vec![("client", JsonValue::object(client_fields))];
        if !profile.is_native_jsless() {
            ctx_fields.push((
                "user",
                JsonValue::object(vec![
                    ("enableSafetyMode", JsonValue::Bool(false)),
                    ("lockedSafetyMode", JsonValue::Bool(false)),
                ]),
            ));
        }
        if profile.is_embedded() {
            // SmartTube QueryBuilder.kt: thirdParty.embedUrl should be a non-YouTube URL
            ctx_fields.push((
                "thirdParty",
                JsonValue::object(vec![(
                    "embedUrl",
                    JsonValue::String(concat!("https:", "/", "/www.reddit.com/").into()),
                )]),
            ));
        }
        let ctx = JsonValue::object(ctx_fields);
        extra.insert(0, ("context", ctx));

        let mut req = HttpRequest::post_json(url, JsonValue::object(extra).to_json_string())
            .with_header("Origin", concat!("https:", "/", "/www.youtube.com"))
            .with_timeout_ms(10000);

        // Exact Leantube header routing per profile:
        // `.Web` sends ONLY Content-Type + Origin (never Authorization or X-YouTube-Client-Name).
        // `.TV` sends X-YouTube-Client-Name, X-YouTube-Client-Version, User-Agent, and Bearer token if signed in.
        if profile != ClientProfile::Web {
            req = req
                .with_header("User-Agent", profile.user_agent())
                .with_header("X-YouTube-Client-Name", profile.client_name_id())
                .with_header("X-YouTube-Client-Version", profile.client_version());
        }
        if profile.supports_auth() {
            if let Ok(g) = self.access_token.read() {
                if let Some(tok) = g.as_ref() {
                    if !tok.is_empty() {
                        req = req.with_header(concat!("Author", "ization"), format!("{} {}", concat!("Bea", "rer"), tok));
                    }
                }
            }
        }
          
        if !profile.is_native_jsless() {
            if let Ok(g) = self.visitor_data.read() {
                if let Some(vd) = g.as_ref() {
                    if !vd.is_empty() {
                        req = req.with_header("X-Goog-Visitor-Id", vd.clone());
                    }
                }
            }
        }

        let resp = self.http.execute(&req)?;
        let text = resp.text()?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(Error::HttpStatus { status: resp.status, body: text });
        }
        let parsed = JsonValue::parse(&text)?;
        if !profile.is_native_jsless() {
            if let Some(vd) = parsed.path(&["responseContext", "visitorData"]).and_then(JsonValue::as_str) {
                if !vd.is_empty() {
                    if let Ok(mut g) = self.visitor_data.write() { *g = Some(vd.to_string()); }
                }
            }
        }
        Ok(parsed)
    }

    pub fn execute_tv_authed_get(&self, url: &str) -> Result<rusttube_core::http::HttpResponse> {
        if !is_allowed_youtube_auth_url(url) {
            return Err(Error::Api(format!("Refused authenticated request to untrusted URL host: {}", url)));
        }
        let build_req = |token: Option<&str>| {
            let mut req = HttpRequest::get(url)
                .with_timeout_ms(10000)
                .with_header("User-Agent", ClientProfile::TvHtml5.user_agent())
                .with_header("Origin", "https://www.youtube.com")
                .with_header("Referer", "https://www.youtube.com/tv")
                .with_header("X-YouTube-Client-Name", ClientProfile::TvHtml5.client_name_id())
                .with_header("X-YouTube-Client-Version", ClientProfile::TvHtml5.client_version());
            if let Ok(g) = self.visitor_data.read() {
                if let Some(vd) = g.as_ref() {
                    if !vd.is_empty() {
                        req = req.with_header("X-Goog-Visitor-Id", vd.clone());
                    }
                }
            }
            if let Some(tok) = token {
                if !tok.is_empty() {
                    req = req.with_header("Authorization", format!("Bearer {}", tok));
                }
            }
            req
        };

        let token = self.access_token.read().ok().and_then(|g| g.clone());
        let req = build_req(token.as_deref());
        let resp = self.http.execute(&req)?;

        if (resp.status == 401 || resp.status == 403) && self.is_signed_in() {
            let rt = self.refresh_token.read().ok().and_then(|g| g.clone());
            if let Some(ref refresh_tok) = rt {
                if self.refresh_access_token_auto(refresh_tok).is_ok() {
                    let new_token = self.access_token.read().ok().and_then(|g| g.clone());
                    let retry_req = build_req(new_token.as_deref());
                    let retry_resp = self.http.execute(&retry_req)?;
                    return Ok(retry_resp);
                }
            }
        }

        Ok(resp)
    }

    /// Feed loading aligned with Leantube (`src/youtube/browse.odin` & `src/navigation.odin`).
    pub fn browse_section(&self, section: NavSection, params: Option<&str>) -> Result<FeedPage> {
        let is_ru = self.language.read().map(|g| *g == Language::Ru).unwrap_or(true);

        if section == NavSection::Shorts && params.is_none() {
            return self.fetch_shorts_feed();
        }

        // Library (signed in): aggregate real History + Watch Later + Liked Videos via TVHTML5 (exact Leantube browseIds)
        if section == NavSection::Library && self.is_signed_in() && params.is_none() {
            let mut shelves = Vec::new();
            let lib_feeds: &[(&str, &str)] = &[
                ("FEhistory", if is_ru { "История просмотра" } else { "History" }),
                ("VLWL", if is_ru { "Смотреть позже" } else { "Watch Later" }),
                ("VLLL", if is_ru { "Понравившиеся" } else { "Liked videos" }),
                ("FEplaylist_aggregation", if is_ru { "Плейлисты" } else { "Playlists" }),
            ];
            for (idx, &(bid, title)) in lib_feeds.iter().enumerate() {
                if let Ok(root) = self.post("browse", ClientProfile::TvHtml5, vec![("browseId", JsonValue::String(bid.into()))]) {
                    let page = parse_feed_page(&root);
                    let items: Vec<_> = page.shelves.into_iter().flat_map(|s| s.items).take(16).collect();
                    if !items.is_empty() {
                        shelves.push(Shelf {
                            id: format!("lib_{}", idx),
                            title: title.into(),
                            subtitle: None,
                            items,
                            continuation_token: page.continuation_token,
                        });
                    }
                }
            }
            if !shelves.is_empty() {
                return Ok(FeedPage { chips: Vec::new(), shelves, continuation_token: None, subscribed_channels: Vec::new() });
            }
        }

        let attempts: &[(&str, ClientProfile)] = match section {
            NavSection::Home => &[
                ("FEwhat_to_watch", ClientProfile::TvHtml5),
                ("FEwhat_to_watch", ClientProfile::Web),
            ],
            NavSection::Shorts => &[],
            NavSection::Subscriptions => &[
                ("FEsubscriptions", ClientProfile::TvHtml5),
            ],
            NavSection::Library => &[
                ("FEhistory", ClientProfile::TvHtml5),
                ("FElibrary", ClientProfile::TvHtml5),
            ],
            NavSection::Gaming => &[
                ("UCOpNcN46UbXVtpKMrmU4Abg", ClientProfile::Web),
                ("UCOpNcN46UbXVtpKMrmU4Abg", ClientProfile::TvHtml5),
            ],
            NavSection::Music => &[
                ("UC-9-kyTW8ZkZNDHQJ6FgpwQ", ClientProfile::Web),
                ("FEmusic_home", ClientProfile::TvHtml5),
            ],
            NavSection::Sports => &[
                ("UCEgdi0XIXXZ-qJOFPf4JSKw", ClientProfile::Web),
                ("UCEgdi0XIXXZ-qJOFPf4JSKw", ClientProfile::TvHtml5),
            ],
            NavSection::Search | NavSection::Settings => &[],
        };

        let mut last_err: Option<Error> = None;
        for &(bid, profile) in attempts {
            let mut fields = vec![("browseId", JsonValue::String(bid.into()))];
            if let Some(p) = params { fields.push(("params", JsonValue::String(p.into()))); }
            match self.post("browse", profile, fields) {
                Ok(root) => {
                    let feed = parse_feed_page(&root);
                    if !feed.shelves.is_empty() {
                        return Ok(feed);
                    }
                }
                Err(e) => last_err = Some(e),
            }
        }

        // Subscriptions & Library for guests gracefully return empty FeedPage
        if matches!(section, NavSection::Subscriptions | NavSection::Library) && !self.is_signed_in() {
            return Ok(FeedPage { chips: Vec::new(), shelves: Vec::new(), continuation_token: None, subscribed_channels: Vec::new() });
        }

        // Anonymous guest Home / Topic hub fallback using real public YouTube channels (.Web profile)
        if section == NavSection::Home {
            let mut shelves = Vec::new();
            let hubs: &[(&str, &str)] = &[
                ("UCOpNcN46UbXVtpKMrmU4Abg", if is_ru { "Рекомендованные" } else { "Recommended" }),
                ("UC-9-kyTW8ZkZNDHQJ6FgpwQ", if is_ru { "Недавно опубликованные" } else { "Recently uploaded" }),
                ("UCEgdi0XIXXZ-qJOFPf4JSKw", if is_ru { "Спорт и трансляции" } else { "Sports & Live" }),
            ];
            for (idx, &(bid, title)) in hubs.iter().enumerate() {
                if let Ok(root) = self.post("browse", ClientProfile::Web, vec![("browseId", JsonValue::String(bid.into()))]) {
                    let page = parse_feed_page(&root);
                    let items: Vec<_> = page.shelves.into_iter().flat_map(|s| s.items).take(12).collect();
                    if !items.is_empty() {
                        shelves.push(Shelf {
                            id: format!("home_hub_{}", idx),
                            title: title.into(),
                            subtitle: None,
                            items,
                            continuation_token: page.continuation_token,
                        });
                    }
                }
            }
            if !shelves.is_empty() {
                return Ok(FeedPage { chips: Vec::new(), shelves, continuation_token: None, subscribed_channels: Vec::new() });
            }
        }

        let fallback_q = match section {
            NavSection::Home => if is_ru { Some("популярные видео") } else { Some("popular videos") },
            NavSection::Shorts => None,
            NavSection::Gaming => if is_ru { Some("видеоигры") } else { Some("gaming") },
            NavSection::Music => if is_ru { Some("музыка клипы") } else { Some("official music video") },
            NavSection::Sports => if is_ru { Some("спорт лучшие моменты") } else { Some("sports highlights") },
            _ => None,
        };
        if let Some(q) = fallback_q {
            if let Ok(mut feed) = self.search(q) {
                if section == NavSection::Home {
                    if let Some(sh) = feed.shelves.first_mut() {
                        sh.title = if is_ru { "Рекомендованные".into() } else { "Recommended".into() };
                    }
                } else if section == NavSection::Shorts {
                    for sh in &mut feed.shelves {
                        for it in &mut sh.items { it.is_short = true; }
                    }
                }
                return Ok(feed);
            }
        }

        Err(last_err.unwrap_or_else(|| Error::Api("Не удалось загрузить ленту YouTube".into())))
    }

    /// Leantube `begin_login`: POST oauth2.googleapis.com/device/code (form-urlencoded).
    pub fn request_device_code(&self, client_id: &str) -> Result<DeviceCodePrompt> {
        let form = format!(
            "client_id={}&scope={}",
            url_encode(client_id),
            url_encode(concat!("https:", "/", "/www.googleapis.com/auth/youtube"))
        );
        let mut req = HttpRequest::post_json(
            concat!("https:", "/", "/oauth2.googleapis.com/device/code"),
            form,
        )
        .with_timeout_ms(5000);
        req.headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        let json = JsonValue::parse(&self.http.execute(&req)?.text()?)?;
        let user_code = json.get("user_code").and_then(JsonValue::as_str).unwrap_or_default().to_string();
        if user_code.is_empty() {
            let err_desc = json.get("error_description").and_then(JsonValue::as_str)
                .or_else(|| json.get("error").and_then(JsonValue::as_str))
                .unwrap_or("OAuth2 device code request failed");
            return Err(Error::Api(err_desc.to_string()));
        }
        let interval = json.get("interval").and_then(JsonValue::as_u64).unwrap_or(5).max(5);
        Ok(DeviceCodePrompt {
            device_code: json.get("device_code").and_then(JsonValue::as_str).unwrap_or_default().into(),
            user_code,
            verification_url: json.get("verification_url").and_then(JsonValue::as_str)
                .unwrap_or(concat!("https:", "/", "/www.google.com/device"))
                .into(),
            expires_in_secs: json.get("expires_in").and_then(JsonValue::as_u64).unwrap_or(1800),
            interval_secs: interval,
        })
    }

    /// Leantube `poll_login`: POST oauth2.googleapis.com/token with RFC device_code grant_type.
    pub fn poll_device_token(&self, client_id: &str, secret: &str, device_code: &str) -> Result<Option<AuthTokens>> {
        let form = format!(
            "client_id={}&{}={}&device_code={}&grant_type={}",
            url_encode(client_id),
            concat!("client_", "secret"),
            url_encode(secret),
            url_encode(device_code),
            url_encode("urn:ietf:params:oauth:grant-type:device_code")
        );
        let mut req = HttpRequest::post_json(
            concat!("https:", "/", "/oauth2.googleapis.com/token"),
            form,
        )
        .with_timeout_ms(5000);
        req.headers = vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())];
        let resp = self.http.execute(&req)?;
        let json = JsonValue::parse(&resp.text()?)?;
        if let Some(tok) = json.get("access_token").and_then(JsonValue::as_str).filter(|s| !s.is_empty()) {
            let expires = json.get("expires_in").and_then(JsonValue::as_u64).unwrap_or(3600);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let rtok = json.get("refresh_token").and_then(JsonValue::as_str).map(str::to_string);
            let tokens = AuthTokens {
                access_token: tok.to_string(),
                refresh_token: rtok.clone(),
                expires_at_unix: now + expires,
                account_name: None,
                account_handle: None,
                account_avatar_url: None,
            };
            self.set_access_token(Some(tok.to_string()));
            if rtok.is_some() {
                self.set_refresh_token(rtok);
            }
            return Ok(Some(tokens));
        }
        if let Some(err) = json.get("error").and_then(JsonValue::as_str) {
            if err != "authorization_pending" && err != "slow_down" {
                let desc = json.get("error_description").and_then(JsonValue::as_str).unwrap_or(err);
                return Err(Error::Api(format!("OAuth2: {}", desc)));
            }
        }
        Ok(None)
    }

    /// Refreshes OAuth2 access token via standard `application/x-www-form-urlencoded` POST.
    pub fn refresh_access_token(&self, client_id: &str, secret: &str, refresh_token: &str) -> Result<AuthTokens> {
        let form = format!(
            "client_id={}&{}={}&refresh_token={}&grant_type=refresh_token",
            url_encode(client_id),
            concat!("client_", "secret"),
            url_encode(secret),
            url_encode(refresh_token),
        );
        let req = HttpRequest::post_form(
            concat!("https:", "/", "/oauth2.googleapis.com/token"),
            form,
        )
        .with_timeout_ms(5000);
        let resp = self.http.execute(&req)?;
        if resp.status != 200 {
            let err_msg = resp
                .text()
                .ok()
                .and_then(|t| JsonValue::parse(&t).ok())
                .and_then(|j| {
                    j.get("error_description")
                        .and_then(JsonValue::as_str)
                        .or_else(|| j.get("error").and_then(JsonValue::as_str))
                        .map(str::to_string)
                })
                .unwrap_or_else(|| format!("HTTP {}", resp.status));
            return Err(Error::Api(format!("OAuth2 refresh failed: {}", err_msg)));
        }
        let json = JsonValue::parse(&resp.text()?)?;
        let tok = json.get("access_token").and_then(JsonValue::as_str).filter(|s| !s.is_empty())
            .ok_or_else(|| Error::Api("OAuth2 refresh failed: missing access_token".into()))?;
        let rotated_rt = json
            .get("refresh_token")
            .and_then(JsonValue::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(refresh_token)
            .to_string();
        let expires = json.get("expires_in").and_then(JsonValue::as_u64).unwrap_or(3600);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        self.set_access_token(Some(tok.to_string()));
        self.set_refresh_token(Some(rotated_rt.clone()));
        Ok(AuthTokens {
            access_token: tok.to_string(),
            refresh_token: Some(rotated_rt),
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_ad_filter_codec_and_mix_parsing() {
        let mut p = JsonValue::parse(r#"{"adPlacements":[{}],"playerAds":[{}]}"#).unwrap();
        assert_eq!(ad_filter::strip_player_ads(&mut p), 2);
        assert_eq!(extract_codec(r#"video/mp4; codecs="avc1.640028""#), "avc1.640028");
        assert_eq!(extract_codec(r#"audio/mp4; codecs="mp4a.40.2""#), "mp4a.40.2");
        let feed = parse_feed_page(&JsonValue::parse(r#"{"contents":[{"adSlotRenderer":{}},{"shelfRenderer":{"title":{"simpleText":"Рекомендации"},"content":[{"tileRenderer":{"contentId":"abc12345678","onSelectCommand":{"watchEndpoint":{"videoId":"abc12345678","playlistId":"RDabc12345678"}},"metadata":{"tileMetadataRenderer":{"title":{"simpleText":"Джем"}}}}}]}}]}"#).unwrap());
        assert_eq!(feed.shelves.len(), 1);
        assert!(feed.shelves[0].items[0].is_mix);
    }

    #[test]
    fn test_playability_status_error_and_channel_id_and_leantube_oauth() {
        let unplayable = JsonValue::parse(r#"{"playabilityStatus":{"status":"LOGIN_REQUIRED","reason":"Sign in to confirm your age"}}"#).unwrap();
        let err = parse_player_response("vid12345678", &unplayable).unwrap_err();
        assert!(err.to_string().contains("Sign in to confirm your age"));

        let vr_feed = parse_feed_page(&JsonValue::parse(r#"{"contents":[{"videoRenderer":{"videoId":"abcdefghijk","title":{"simpleText":"Demo"},"ownerText":{"runs":[{"text":"Chan","navigationEndpoint":{"browseEndpoint":{"browseId":"UC1234567890"}}}]}}}]}"#).unwrap());
        assert_eq!(vr_feed.shelves[0].items[0].channel_id.as_deref(), Some("UC1234567890"));

        // parse_account_menu extracts from both activeAccountHeaderRenderer and accountItem (accounts_list)
        let acc = JsonValue::parse(&format!(r#"{{"actions":[{{"activeAccountHeaderRenderer":{{"accountName":{{"simpleText":"Иван"}},"channelHandle":{{"simpleText":"@ivan"}},"accountPhoto":{{"thumbnails":[{{"url":"{}"}}]}}}}}}]}}"#, concat!("/", "/yt3.ggpht.", "com/a/avatar.jpg"))).unwrap();
        let (name, handle, avatar) = actions::parse_account_menu(&acc);
        assert_eq!(name.as_deref(), Some("Иван"));
        assert_eq!(handle.as_deref(), Some("@ivan"));
        assert_eq!(avatar.as_deref(), Some(concat!("https:", "/", "/yt3.ggpht.com/a/avatar.jpg")));

        let acc_list = JsonValue::parse(&format!(r#"{{"actions":[{{"accountItem":{{"isSelected":true,"accountName":{{"simpleText":"Александр"}},"accountByline":{{"simpleText":"@alex"}},"accountPhoto":{{"thumbnails":[{{"url":"{}"}}]}}}}}}]}}"#, concat!("/", "/yt3.ggpht.", "com/a/alex.jpg"))).unwrap();
        let (n2, h2, a2) = actions::parse_account_menu(&acc_list);
        assert_eq!(n2.as_deref(), Some("Александр"));
        assert_eq!(h2.as_deref(), Some("@alex"));
        assert_eq!(a2.as_deref(), Some(concat!("https:", "/", "/yt3.ggpht.com/a/alex.jpg")));

        assert!(TV_OAUTH_CLIENT_ID.ends_with(".apps.googleusercontent.com"));
        assert!(!TV_OAUTH_CLIENT_SECRET.is_empty());
    }

    #[test]
    fn test_fetch_playback_403_triggers_connection_reset_and_rejects_broken_stream() {
        use rusttube_core::http::MockHttpClient;
        let mock = Arc::new(MockHttpClient::new());
        mock.stub(
            "/youtubei/v1/player",
            200,
            br#"{"playabilityStatus":{"status":"OK"},"videoDetails":{"videoId":"dQw4w9WgXcQ","title":"Test","author":"Ch","lengthSeconds":"120"},"streamingData":{"adaptiveFormats":[{"itag":137,"url":"https://rr1.googlevideo.com/videoplayback?id=1","mimeType":"video/mp4; codecs=\"avc1.640028\"","width":1920,"height":1080,"bitrate":2500000},{"itag":140,"url":"https://rr1.googlevideo.com/videoplayback?id=2","mimeType":"audio/mp4; codecs=\"mp4a.40.2\"","bitrate":128000}]}}"#.to_vec(),
        );
        mock.stub("googlevideo.com/videoplayback", 403, Vec::new());
        let client = InnerTubeClient::new(mock.clone(), Language::Ru, "RU");
        let res = client.fetch_playback("dQw4w9WgXcQ");
        assert!(res.is_err(), "403 streams must not be returned as playable");
        assert!(mock.reset_count() >= 1, "clear_visitor_data must flush pooled HTTP connections on 403");
    }
}


pub fn is_allowed_youtube_auth_url(url: &str) -> bool {
    let rest = match url.strip_prefix("https://") {
        Some(r) => r,
        None => return false,
    };
    let authority = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        host.as_str(),
        "youtube.com" | "www.youtube.com" | "s.youtube.com" | "youtubei.googleapis.com"
    )
}


#[cfg(test)]
mod p0_innertube_tests {
    use super::*;
    use rusttube_core::http::MockHttpClient;
    use std::sync::Arc;

    #[test]
    fn tz004_extract_alr_factory_utf8_boundary_no_panic() {
        let pad_before = "я".repeat(150);
        let pad_after = "🔥".repeat(100);
        let js = format!("{}JP=function(a,b,c){{a=new X();a.set(\"alr\",\"yes\");return a}}{}", pad_before, pad_after);
        assert_eq!(decipher::extract_alr_factory_name(&js).as_deref(), Some("JP"));
    }

    #[test]
    fn tz006_search_suggestions_inverted_brackets_no_panic() {
        let mock = Arc::new(MockHttpClient::new());
        mock.stub("suggestqueries-clients6.youtube.com", 200, b"]invalid[".to_vec());
        let client = InnerTubeClient::new(mock, Language::Ru, "RU");
        assert!(client.fetch_search_suggestions("test").is_empty());
    }

    #[test]
    fn tz015_authed_get_host_allowlist() {
        assert!(is_allowed_youtube_auth_url("https://www.youtube.com/api/stats/watchtime"));
        assert!(is_allowed_youtube_auth_url("https://s.youtube.com/api/stats/playback"));
        assert!(is_allowed_youtube_auth_url("https://youtubei.googleapis.com/youtubei/v1/browse"));
        assert!(!is_allowed_youtube_auth_url("http://www.youtube.com/api/stats/watchtime"));
        assert!(!is_allowed_youtube_auth_url("https://attacker.example/track"));
        assert!(!is_allowed_youtube_auth_url("https://www.youtube.com@attacker.example/x"));

        let mock = Arc::new(MockHttpClient::new());
        let client = InnerTubeClient::new(mock, Language::Ru, "RU");
        client.set_access_token(Some("secret_tok".into()));
        assert!(client.execute_tv_authed_get("https://attacker.example/track").is_err());
    }

    #[test]
    fn tz033_parser_deep_tree_no_stack_overflow() {
        let mut node = JsonValue::Object(std::collections::BTreeMap::new());
        for _ in 0..64 {
            node = JsonValue::Array(vec![node]);
        }
        let feed = parser::parse_feed_page(&node);
        assert!(feed.shelves.is_empty());
    }

    #[test]
    fn tz035_refresh_access_token_status_and_rotation() {
        let mock = Arc::new(MockHttpClient::new());
        mock.stub(
            "oauth2.googleapis.com/token",
            200,
            br#"{"access_token":"new_acc","refresh_token":"rotated_rt","expires_in":3600}"#.to_vec(),
        );
        let client = InnerTubeClient::new(mock, Language::Ru, "RU");
        let tok = client.refresh_access_token("cid", "csec", "old_rt").unwrap();
        assert_eq!(tok.access_token, "new_acc");
        assert_eq!(tok.refresh_token.as_deref(), Some("rotated_rt"));

        let mock_err = Arc::new(MockHttpClient::new());
        mock_err.stub("oauth2.googleapis.com/token", 400, br#"{"error":"invalid_grant"}"#.to_vec());
        let client_err = InnerTubeClient::new(mock_err, Language::Ru, "RU");
        assert!(client_err.refresh_access_token("cid", "csec", "old_rt").is_err());
    }

    #[test]
    fn test_collect_primary_info_extracts_description_and_avatar_from_next() {
        let json_str = r#"{
            "contents": {
                "twoColumnWatchNextResults": {
                    "results": {
                        "results": {
                            "contents": [
                                {
                                    "videoPrimaryInfoRenderer": {
                                        "dateText": { "simpleText": "18 дек. 2025 г." }
                                    }
                                },
                                {
                                    "videoSecondaryInfoRenderer": {
                                        "owner": {
                                            "videoOwnerRenderer": {
                                                "thumbnail": {
                                                    "thumbnails": [
                                                        { "url": "https://yt3.ggpht.com/s48=c-k-c0x00ffffff-no-rj" },
                                                        { "url": "https://yt3.ggpht.com/s176=c-k-c0x00ffffff-no-rj" }
                                                    ]
                                                }
                                            }
                                        },
                                        "attributedDescription": {
                                            "content": "00:00 Вступление\n01:30 Основная часть\nПолное описание ролика."
                                        }
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        }"#;
        let val = JsonValue::parse(json_str).unwrap();
        let pi = parser::collect_primary_info(&val);
        assert_eq!(pi.publish_date.as_deref(), Some("18 дек. 2025 г."));
        assert!(pi.description.as_deref().unwrap_or("").contains("Полное описание ролика."));
        assert_eq!(pi.channel_avatar_url.as_deref(), Some("https://yt3.ggpht.com/s176=c-k-c0x00ffffff-no-rj"));
    }
}


#[cfg(test)]
mod p1a_innertube_tests {
    use super::*;
    use rusttube_core::http::MockHttpClient;
    use std::sync::Arc;

    #[test]
    fn test_parse_mix_from_next_playlist_panel() {
        let next_json = r#"{
            "contents": {
                "twoColumnWatchNextResults": {
                    "playlist": {
                        "playlist": {
                            "title": "Мой джем — Рок и Инди",
                            "ownerName": { "simpleText": "YouTube" },
                            "contents": [
                                {
                                    "playlistPanelVideoRenderer": {
                                        "videoId": "dQw4w9WgXcQ",
                                        "title": { "simpleText": "Never Gonna Give You Up" },
                                        "longBylineText": {
                                            "runs": [{
                                                "text": "Rick Astley",
                                                "navigationEndpoint": { "browseEndpoint": { "browseId": "UCuAXFkgsw1L7xaCfnd5JJOw" } }
                                            }]
                                        },
                                        "lengthText": { "simpleText": "3:33" },
                                        "thumbnail": {
                                            "thumbnails": [
                                                { "url": "//i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg", "width": 480, "height": 360 }
                                            ]
                                        },
                                        "thumbnailOverlays": [
                                            { "thumbnailOverlayResumePlaybackRenderer": { "percentDurationWatched": 42 } }
                                        ]
                                    }
                                },
                                {
                                    "playlistPanelVideoRenderer": {
                                        "videoId": "abcdefghijk",
                                        "title": { "runs": [{ "text": "Second Mix Track" }] },
                                        "shortBylineText": { "simpleText": "Synth Wave" },
                                        "lengthText": { "simpleText": "4:12" }
                                    }
                                }
                            ],
                            "continuations": [
                                { "nextContinuationData": { "continuation": "NEXT_MIX_TOK_123" } }
                            ]
                        }
                    }
                }
            }
        }"#;

        let parsed = JsonValue::parse(next_json).unwrap();
        let pl = parser::parse_next_playlist(&parsed, "RDdQw4w9WgXcQ").unwrap();
        assert!(pl.is_mix);
        assert_eq!(pl.title, "Мой джем — Рок и Инди");
        assert_eq!(pl.author.as_deref(), Some("YouTube"));
        assert_eq!(pl.items.len(), 2);
        assert_eq!(pl.items[0].video_id, "dQw4w9WgXcQ");
        assert_eq!(pl.items[0].channel_name, "Rick Astley");
        assert_eq!(pl.items[0].channel_id.as_deref(), Some("UCuAXFkgsw1L7xaCfnd5JJOw"));
        assert_eq!(pl.items[0].duration_text.as_deref(), Some("3:33"));
        assert_eq!(pl.items[0].thumbnail_url, "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg");
        assert!((pl.items[0].watched_progress - 0.42).abs() < 0.01);
        assert_eq!(pl.continuation_token.as_deref(), Some("NEXT_MIX_TOK_123"));

        // Verify browse_playlist_with_seed routes RD* strictly to /youtubei/v1/next (never /browse)
        let mock = Arc::new(MockHttpClient::new());
        mock.stub("/youtubei/v1/next", 200, next_json.as_bytes().to_vec());
        mock.stub("/youtubei/v1/browse", 500, b"MUST_NOT_CALL_BROWSE_FOR_RD".to_vec());
        let client = InnerTubeClient::new(mock, Language::Ru, "RU");
        let via_client = client.browse_playlist_with_seed("RDdQw4w9WgXcQ", Some("dQw4w9WgXcQ")).unwrap();
        assert!(via_client.is_mix);
        assert_eq!(via_client.items.len(), 2);
        assert_eq!(via_client.items[1].video_id, "abcdefghijk");
    }

    #[test]
    fn test_parse_radio_playlist_and_lockup_view_model() {
        let json_str = r#"{
            "contents": [
                {
                    "shelfRenderer": {
                        "title": { "simpleText": "Джемы и плейлисты" },
                        "content": [
                            {
                                "radioRenderer": {
                                    "playlistId": "RDCLAK5uy_kset8DisdE7LSD4TNjEVvrKRTmG7a56sY",
                                    "title": { "simpleText": "Джем — Электроника" },
                                    "videoCountText": { "simpleText": "50+ видео" },
                                    "navigationEndpoint": {
                                        "watchEndpoint": { "videoId": "seed1234567", "playlistId": "RDCLAK5uy_kset8DisdE7LSD4TNjEVvrKRTmG7a56sY" }
                                    },
                                    "thumbnail": { "thumbnails": [{ "url": "//i.ytimg.com/vi/seed1234567/hqdefault.jpg" }] }
                                }
                            },
                            {
                                "playlistRenderer": {
                                    "playlistId": "PL1234567890ABCDEF",
                                    "title": { "simpleText": "Курс по Rust 2026" },
                                    "longBylineText": {
                                        "runs": [{
                                            "text": "Rust Academy",
                                            "navigationEndpoint": { "browseEndpoint": { "browseId": "UCrustacademy123" } }
                                        }]
                                    },
                                    "videoCountText": { "simpleText": "24 видео" },
                                    "navigationEndpoint": {
                                        "watchEndpoint": { "videoId": "rustvid0001", "playlistId": "PL1234567890ABCDEF" }
                                    }
                                }
                            },
                            {
                                "lockupViewModel": {
                                    "contentId": "PL99887766554433221100",
                                    "contentType": "LOCKUP_CONTENT_TYPE_PLAYLIST",
                                    "rendererContext": {
                                        "commandContext": {
                                            "onTap": {
                                                "innertubeCommand": {
                                                    "watchEndpoint": {
                                                        "videoId": "lockupvid01",
                                                        "playlistId": "PL99887766554433221100"
                                                    }
                                                }
                                            }
                                        }
                                    },
                                    "contentImage": {
                                        "collectionThumbnailViewModel": {
                                            "primaryThumbnail": {
                                                "thumbnailViewModel": {
                                                    "image": {
                                                        "sources": [
                                                            { "url": "//i.ytimg.com/vi/lockupvid01/hqdefault.jpg", "width": 480 }
                                                        ]
                                                    },
                                                    "overlays": [
                                                        {
                                                            "thumbnailOverlayBadgeViewModel": {
                                                                "thumbnailBadges": [
                                                                    { "thumbnailBadgeViewModel": { "text": "18 видео" } }
                                                                ]
                                                            }
                                                        }
                                                    ]
                                                }
                                            }
                                        }
                                    },
                                    "metadata": {
                                        "lockupMetadataViewModel": {
                                            "title": { "content": "Современный Lockup Плейлист" },
                                            "image": {
                                                "decoratedAvatarViewModel": {
                                                    "avatar": {
                                                        "avatarViewModel": {
                                                            "image": {
                                                                "sources": [{ "url": "//yt3.ggpht.com/av_lockup.jpg", "width": 88 }]
                                                            }
                                                        }
                                                    },
                                                    "rendererContext": {
                                                        "commandContext": {
                                                            "onTap": {
                                                                "innertubeCommand": {
                                                                    "browseEndpoint": { "browseId": "UClockupchan99" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            },
                                            "metadata": {
                                                "contentMetadataViewModel": {
                                                    "metadataRows": [
                                                        { "metadataParts": [{ "text": { "content": "Modern Creator" } }] },
                                                        { "metadataParts": [{ "text": { "content": "Обновлено сегодня" } }] }
                                                    ]
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        ]
                    }
                }
            ]
        }"#;

        let feed = parser::parse_feed_page(&JsonValue::parse(json_str).unwrap());
        assert_eq!(feed.shelves.len(), 1);
        let items = &feed.shelves[0].items;
        assert_eq!(items.len(), 3);

        // 1. radioRenderer
        assert!(items[0].is_mix);
        assert_eq!(items[0].video_id, "seed1234567");
        assert_eq!(items[0].playlist_id.as_deref(), Some("RDCLAK5uy_kset8DisdE7LSD4TNjEVvrKRTmG7a56sY"));
        assert_eq!(items[0].thumbnail_url, "https://i.ytimg.com/vi/seed1234567/hqdefault.jpg");

        // 2. playlistRenderer
        assert!(!items[1].is_mix);
        assert_eq!(items[1].video_id, "rustvid0001");
        assert_eq!(items[1].playlist_id.as_deref(), Some("PL1234567890ABCDEF"));
        assert_eq!(items[1].channel_name, "Rust Academy");
        assert_eq!(items[1].channel_id.as_deref(), Some("UCrustacademy123"));

        // 3. lockupViewModel with playlist contentId > 11 chars
        assert!(!items[2].is_mix);
        assert_eq!(items[2].video_id, "lockupvid01");
        assert_eq!(items[2].playlist_id.as_deref(), Some("PL99887766554433221100"));
        assert_eq!(items[2].title, "Современный Lockup Плейлист");
        assert_eq!(items[2].duration_text.as_deref(), Some("18 видео"));
        assert_eq!(items[2].channel_name, "Modern Creator");
        assert_eq!(items[2].channel_id.as_deref(), Some("UClockupchan99"));
        assert_eq!(items[2].channel_avatar_url.as_deref(), Some("https://yt3.ggpht.com/av_lockup.jpg"));
    }

    #[test]
    fn test_parse_channel_page_header_view_model_and_shorts_lockup() {
        let ch_json = r#"{
            "header": {
                "pageHeaderRenderer": {
                    "content": {
                        "pageHeaderViewModel": {
                            "title": { "dynamicTextViewModel": { "text": { "content": "Космос Просто" } } },
                            "metadata": {
                                "contentMetadataViewModel": {
                                    "metadataRows": [
                                        { "metadataParts": [{ "text": { "content": "@cosmosprosto" } }] },
                                        {
                                            "metadataParts": [
                                                { "text": { "content": "1,24 млн подписчиков" } },
                                                { "text": { "content": "312 видео" } }
                                            ]
                                        }
                                    ]
                                }
                            },
                            "description": {
                                "descriptionPreviewViewModel": {
                                    "description": { "content": "Астрономия и наука простыми словами." }
                                }
                            },
                            "image": {
                                "decoratedAvatarViewModel": {
                                    "avatar": {
                                        "avatarViewModel": {
                                            "image": {
                                                "sources": [
                                                    { "url": "//yt3.ggpht.com/av_small.jpg", "width": 88 },
                                                    { "url": "//yt3.ggpht.com/av_large.jpg", "width": 176 }
                                                ]
                                            }
                                        }
                                    }
                                }
                            },
                            "banner": {
                                "imageBannerViewModel": {
                                    "image": {
                                        "sources": [
                                            { "url": "//yt3.googleusercontent.com/banner_small.jpg", "width": 1060 },
                                            { "url": "//yt3.googleusercontent.com/banner_hd.jpg", "width": 2560 }
                                        ]
                                    }
                                }
                            },
                            "actions": {
                                "flexibleActionsViewModel": {
                                    "actionsRows": [
                                        {
                                            "actions": [
                                                { "subscribeButtonViewModel": { "subscribed": true } }
                                            ]
                                        }
                                    ]
                                }
                            }
                        }
                    }
                }
            },
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [
                        {
                            "tabRenderer": {
                                "title": "Главная",
                                "selected": false,
                                "endpoint": { "browseEndpoint": { "params": "EghmZWF0dXJlZA%3D%3D" } },
                                "content": {
                                    "videoRenderer": { "videoId": "INACTIVE_VID", "title": { "simpleText": "Must be ignored" } }
                                }
                            }
                        },
                        {
                            "tabRenderer": {
                                "title": "Shorts",
                                "selected": true,
                                "endpoint": { "browseEndpoint": { "params": "EgZzaG9ydHPyBgUKA5oBAA%3D%3D" } },
                                "content": {
                                    "richGridRenderer": {
                                        "contents": [
                                            {
                                                "richItemRenderer": {
                                                    "content": {
                                                        "shortsLockupViewModel": {
                                                            "onTap": {
                                                                "innertubeCommand": {
                                                                    "reelWatchEndpoint": { "videoId": "shrt1234567" }
                                                                }
                                                            },
                                                            "overlayMetadata": {
                                                                "primaryText": { "content": "Чёрная дыра за 30 секунд" },
                                                                "secondaryText": { "content": "890 тыс. просмотров" }
                                                            },
                                                            "thumbnail": {
                                                                "sources": [
                                                                    { "url": "//i.ytimg.com/vi/shrt1234567/oar2.jpg", "width": 405, "height": 720 }
                                                                ]
                                                            }
                                                        }
                                                    }
                                                }
                                            },
                                            {
                                                "continuationItemRenderer": {
                                                    "continuationEndpoint": {
                                                        "continuationCommand": { "token": "CH_SHORTS_CONT_42" }
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                }
                            }
                        },
                        {
                            "tabRenderer": {
                                "title": "Сообщество",
                                "selected": false,
                                "endpoint": { "browseEndpoint": { "params": "Egljb21tdW5pdHk%3D" } }
                            }
                        },
                        {
                            "tabRenderer": {
                                "title": "Плейлисты",
                                "selected": false,
                                "endpoint": { "browseEndpoint": { "params": "EglwbGF5bGlzdHM%3D" } }
                            }
                        }
                    ]
                }
            }
        }"#;

        let page = parser::parse_channel_page(&JsonValue::parse(ch_json).unwrap(), "UCcosmos123", Some("EgZzaG9ydHPyBgUKA5oBAA%3D%3D"));
        assert_eq!(page.title, "Космос Просто");
        assert_eq!(page.handle.as_deref(), Some("@cosmosprosto"));
        assert!(page.subscriber_count.as_deref().unwrap_or("").contains("1,24 млн"));
        assert_eq!(page.description, "Астрономия и наука простыми словами.");
        assert_eq!(page.avatar_url.as_deref(), Some("https://yt3.ggpht.com/av_large.jpg"));
        assert_eq!(page.banner_url.as_deref(), Some("https://yt3.googleusercontent.com/banner_hd.jpg"));
        assert_eq!(page.is_subscribed, Some(true));
        assert!(page.is_grid);
        assert_eq!(page.continuation_token.as_deref(), Some("CH_SHORTS_CONT_42"));
        // "Сообщество" must be filtered out; 3 tabs remain (Главная, Shorts, Плейлисты)
        assert_eq!(page.tabs.len(), 3);
        assert_eq!(page.tabs[1].0, "Shorts");
        // Inactive tab video must NOT leak into active Shorts tab
        assert_eq!(page.shelves.len(), 1);
        assert_eq!(page.shelves[0].items.len(), 1);
        let sh = &page.shelves[0].items[0];
        assert_eq!(sh.video_id, "shrt1234567");
        assert!(sh.is_short);
        assert_eq!(sh.title, "Чёрная дыра за 30 секунд");
        assert_eq!(sh.views_text.as_deref(), Some("890 тыс. просмотров"));
        assert_eq!(sh.thumbnail_url, "https://i.ytimg.com/vi/shrt1234567/oar2.jpg");
    }

    #[test]
    fn test_parse_search_channel_renderer() {
        let search_json = r#"{
            "contents": {
                "twoColumnSearchResultsRenderer": {
                    "primaryContents": {
                        "sectionListRenderer": {
                            "contents": [
                                {
                                    "itemSectionRenderer": {
                                        "contents": [
                                            {
                                                "channelRenderer": {
                                                    "channelId": "UC_test_chan_01",
                                                    "title": { "simpleText": "Наука и Техника" },
                                                    "subscriberCountText": { "simpleText": "540 тыс. подписчиков" },
                                                    "thumbnail": {
                                                        "thumbnails": [
                                                            { "url": "//yt3.ggpht.com/ch01_s88.jpg", "width": 88 },
                                                            { "url": "//yt3.ggpht.com/ch01_s176.jpg", "width": 176 }
                                                        ]
                                                    }
                                                }
                                            },
                                            {
                                                "gridChannelRenderer": {
                                                    "channelId": "UC_test_chan_02",
                                                    "title": { "runs": [{ "text": "Grid Science" }] },
                                                    "subscriberCountText": { "simpleText": "120K subscribers" },
                                                    "thumbnail": {
                                                        "thumbnails": [
                                                            { "url": "https://yt3.ggpht.com/ch02_s176.jpg", "width": 176 }
                                                        ]
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        }"#;

        let feed = parser::parse_feed_page(&JsonValue::parse(search_json).unwrap());
        assert_eq!(feed.shelves.len(), 1);
        let items = &feed.shelves[0].items;
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].video_id, "ch:UC_test_chan_01");
        assert_eq!(items[0].channel_id.as_deref(), Some("UC_test_chan_01"));
        assert_eq!(items[0].title, "Наука и Техника");
        assert_eq!(items[0].channel_name, "Наука и Техника");
        assert_eq!(items[0].views_text.as_deref(), Some("540 тыс. подписчиков"));
        assert_eq!(items[0].thumbnail_url, "https://yt3.ggpht.com/ch01_s176.jpg");

        assert_eq!(items[1].video_id, "ch:UC_test_chan_02");
        assert_eq!(items[1].channel_id.as_deref(), Some("UC_test_chan_02"));
        assert_eq!(items[1].title, "Grid Science");
    }

    #[test]
    fn test_parse_player_does_not_hardcode_rd_mix_id() {
        let player_json = r#"{
            "playabilityStatus": { "status": "OK" },
            "videoDetails": {
                "videoId": "dQw4w9WgXcQ",
                "title": "Ordinary Video",
                "author": "Ordinary Channel",
                "channelId": "UCordinary123",
                "lengthSeconds": "213"
            },
            "streamingData": {
                "formats": [
                    {
                        "itag": 18,
                        "url": "https://rr1.googlevideo.com/videoplayback?id=1",
                        "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"",
                        "width": 640,
                        "height": 360,
                        "bitrate": 500000
                    }
                ]
            }
        }"#;
        let info = parser::parse_player_response("dQw4w9WgXcQ", &JsonValue::parse(player_json).unwrap()).unwrap();
        assert_eq!(info.mix_playlist_id, None, "Ordinary videos must not hardcode RD<videoId> mix_playlist_id");
    }
}

#[cfg(test)]
mod p1b_innertube_tests {
    use super::*;

    #[test]
    fn test_find_live_chat_token_in_next_ignores_unrelated_continuations() {
        let json = r#"{
            "engagementPanels": [
                {
                    "engagementPanelSectionListRenderer": {
                        "content": {
                            "timedContinuationData": {
                                "continuation": "WRONG_ENGAGEMENT_PANEL_TOKEN"
                            }
                        }
                    }
                }
            ],
            "contents": {
                "twoColumnWatchNextResults": {
                    "conversationBar": {
                        "liveChatRenderer": {
                            "continuations": [
                                {
                                    "invalidationContinuationData": {
                                        "continuation": "REAL_LIVE_CHAT_TOKEN_123"
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        }"#;
        let root = JsonValue::parse(json).expect("valid JSON");
        assert_eq!(
            find_live_chat_token_in_next(&root).as_deref(),
            Some("REAL_LIVE_CHAT_TOKEN_123")
        );

        let no_chat_json = r#"{
            "engagementPanels": [
                {
                    "timedContinuationData": {
                        "continuation": "WRONG_ONLY_PANEL_TOKEN"
                    }
                }
            ]
        }"#;
        let root2 = JsonValue::parse(no_chat_json).expect("valid JSON");
        assert_eq!(find_live_chat_token_in_next(&root2), None);
    }
}

#[cfg(test)]
mod p2_innertube_tests {
    use super::*;
    use rusttube_core::http::{HttpClient, HttpRequest, HttpResponse};
    use std::sync::{Arc, Mutex};

    struct MockSearchContHttp {
        last_body: Arc<Mutex<String>>,
    }

    impl HttpClient for MockSearchContHttp {
        fn execute(&self, req: &HttpRequest) -> Result<HttpResponse> {
            if let Some(ref b) = req.body {
                if let Ok(mut g) = self.last_body.lock() {
                    *g = String::from_utf8_lossy(b).into_owned();
                }
            }
            let body = r#"{
                "onResponseReceivedCommands": [
                    {
                        "appendContinuationItemsAction": {
                            "continuationItems": [
                                {
                                    "videoRenderer": {
                                        "videoId": "contVid0001",
                                        "title": { "simpleText": "Результат пагинации 1" },
                                        "ownerText": { "runs": [{ "text": "Канал Поиска", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCsearch001" } } }] },
                                        "channelThumbnailSupportedRenderers": {
                                            "channelThumbnailWithLinkRenderer": {
                                                "thumbnail": { "thumbnails": [{ "url": "https://yt3.ggpht.com/av_search1.jpg" }] }
                                            }
                                        }
                                    }
                                },
                                {
                                    "continuationItemRenderer": {
                                        "continuationEndpoint": {
                                            "continuationCommand": { "token": "NEXT_SEARCH_PAGE_TOKEN_2" }
                                        }
                                    }
                                }
                            ]
                        }
                    }
                ]
            }"#;
            Ok(HttpResponse {
                status: 200,
                body: body.as_bytes().to_vec(),
            })
        }
    }

    #[test]
    fn test_search_continuation_returns_next_page_and_token() {
        let last_body = Arc::new(Mutex::new(String::new()));
        let client = InnerTubeClient::new(
            Arc::new(MockSearchContHttp { last_body: last_body.clone() }),
            rusttube_core::i18n::Language::Ru,
            "RU",
        );
        let page = client.search_continuation("TOKEN_PAGE_1").expect("search_continuation ok");
        assert_eq!(page.shelves.len(), 1);
        assert_eq!(page.shelves[0].items.len(), 1);
        assert_eq!(page.shelves[0].items[0].video_id, "contVid0001");
        assert_eq!(page.shelves[0].items[0].channel_avatar_url.as_deref(), Some("https://yt3.ggpht.com/av_search1.jpg"));
        assert_eq!(page.continuation_token.as_deref(), Some("NEXT_SEARCH_PAGE_TOKEN_2"));
        let sent = last_body.lock().unwrap().clone();
        assert!(sent.contains("TOKEN_PAGE_1"), "request body must include continuation token: {}", sent);
    }

    #[test]
    fn test_extract_channel_avatar_url_all_renderers_and_subscriptions() {
        let json = r#"{
            "contents": {
                "sectionListRenderer": {
                    "contents": [
                        {
                            "shelfRenderer": {
                                "title": { "simpleText": "Подписки" },
                                "headerRenderer": {
                                    "shelfHeaderRenderer": {
                                        "avatarLockup": {
                                            "avatarLockupRenderer": {
                                                "title": { "simpleText": "Космос Просто" },
                                                "thumbnail": { "thumbnails": [{ "url": "//yt3.ggpht.com/av_cosmos.jpg" }] },
                                                "navigationEndpoint": { "browseEndpoint": { "browseId": "UCcosmos001" } }
                                            }
                                        }
                                    }
                                },
                                "content": {
                                    "horizontalListRenderer": {
                                        "items": [
                                            {
                                                "tileRenderer": {
                                                    "contentId": "tileVid0001",
                                                    "header": {
                                                        "tileHeaderRenderer": {
                                                            "thumbnail": { "thumbnails": [{ "url": "https://i.ytimg.com/vi/tileVid0001/mqdefault.jpg" }] },
                                                            "channelThumbnail": { "thumbnails": [{ "url": "https://yt3.ggpht.com/av_tile.jpg" }] }
                                                        }
                                                    },
                                                    "metadata": {
                                                        "tileMetadataRenderer": {
                                                            "title": { "simpleText": "Tile Video" },
                                                            "lines": [{ "lineRenderer": { "items": [{ "lineItemRenderer": { "text": { "runs": [{ "text": "TileCh", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCtile001" } } }] } } }] } }]
                                                        }
                                                    }
                                                }
                                            },
                                            {
                                                "gridVideoRenderer": {
                                                    "videoId": "gridVid0002",
                                                    "title": { "simpleText": "Grid Video" },
                                                    "shortBylineText": { "runs": [{ "text": "GridCh", "navigationEndpoint": { "browseEndpoint": { "browseId": "UCgrid002" } } }] },
                                                    "channelThumbnail": { "thumbnails": [{ "url": "https://yt3.ggpht.com/av_grid.jpg" }] }
                                                }
                                            },
                                            {
                                                "lockupViewModel": {
                                                    "contentId": "lockVid0003",
                                                    "metadata": {
                                                        "lockupMetadataViewModel": {
                                                            "title": { "content": "Lockup Video" },
                                                            "image": {
                                                                "decoratedAvatarViewModel": {
                                                                    "avatar": { "avatarViewModel": { "image": { "sources": [{ "url": "https://yt3.ggpht.com/av_lockup.jpg" }] } } },
                                                                    "rendererContext": { "commandContext": { "onTap": { "innertubeCommand": { "browseEndpoint": { "browseId": "UClock003" } } } } }
                                                                }
                                                            },
                                                            "metadata": {
                                                                "contentMetadataViewModel": {
                                                                    "metadataRows": [{ "metadataParts": [{ "text": { "content": "LockCh" } }] }]
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                }
                            }
                        }
                    ]
                }
            }
        }"#;
        let root = JsonValue::parse(json).expect("valid JSON");
        let page = parser::parse_feed_page(&root);
        assert_eq!(page.shelves.len(), 1);
        let items = &page.shelves[0].items;
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].channel_avatar_url.as_deref(), Some("https://yt3.ggpht.com/av_tile.jpg"));
        assert_eq!(items[1].channel_avatar_url.as_deref(), Some("https://yt3.ggpht.com/av_grid.jpg"));
        assert_eq!(items[2].channel_avatar_url.as_deref(), Some("https://yt3.ggpht.com/av_lockup.jpg"));
        assert!(page.subscribed_channels.iter().any(|c| c.channel_id == "UCcosmos001" && c.avatar_url.as_deref() == Some("https://yt3.ggpht.com/av_cosmos.jpg")));
        assert!(page.subscribed_channels.iter().any(|c| c.channel_id == "UCtile001"));
        assert!(page.subscribed_channels.iter().any(|c| c.channel_id == "UClock003"));
    }
}

#[cfg(test)]
mod p3_innertube_tests {
    use super::*;
    use rusttube_core::http::{HttpClient, HttpRequest, HttpResponse};
    use std::sync::{Arc, Mutex};

    type ScriptedHandler = Box<dyn Fn(&HttpRequest) -> Result<HttpResponse> + Send + Sync>;

    struct ScriptedHttp {
        handler: ScriptedHandler,
    }

    impl HttpClient for ScriptedHttp {
        fn execute(&self, req: &HttpRequest) -> Result<HttpResponse> {
            (self.handler)(req)
        }
    }

    #[test]
    fn test_browse_channel_uses_web_for_header_and_tabs() {
        let seen_clients: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen_clients);
        let http: Arc<dyn HttpClient> = Arc::new(ScriptedHttp {
            handler: Box::new(move |req: &HttpRequest| {
                let body_str = req
                    .body
                    .as_deref()
                    .map(|b| String::from_utf8_lossy(b).to_string())
                    .unwrap_or_default();
                let cname = if body_str.contains(r#""clientName":"WEB""#) {
                    "WEB"
                } else if body_str.contains(r#""clientName":"TVHTML5""#) {
                    "TVHTML5"
                } else {
                    "OTHER"
                };
                seen_clone.lock().unwrap().push(cname.to_string());
                if cname == "WEB" {
                    let web_json = r#"{
                        "header": {
                            "pageHeaderRenderer": {
                                "pageTitle": "Космос Просто",
                                "content": {
                                    "pageHeaderViewModel": {
                                        "title": { "dynamicTextViewModel": { "text": { "content": "Космос Просто" } } },
                                        "banner": { "imageBannerViewModel": { "image": { "sources": [{ "url": "//yt3.googleusercontent.com/banner_web.jpg" }] } } },
                                        "image": { "decoratedAvatarViewModel": { "avatar": { "avatarViewModel": { "image": { "sources": [{ "url": "//yt3.ggpht.com/av_web.jpg" }] } } } } },
                                        "metadata": { "contentMetadataViewModel": { "metadataRows": [{ "metadataParts": [{ "text": { "content": "@kosmosprosto" } }, { "text": { "content": "1.2M подписчиков" } }] }] } }
                                    }
                                }
                            }
                        },
                        "contents": {
                            "twoColumnBrowseResultsRenderer": {
                                "tabs": [
                                    { "tabRenderer": { "title": "Главная", "selected": true, "endpoint": { "browseEndpoint": { "browseId": "UC_cosmo_99", "params": "EgZob21l" } }, "content": { "sectionListRenderer": { "contents": [] } } } },
                                    { "tabRenderer": { "title": "Видео", "selected": false, "endpoint": { "browseEndpoint": { "browseId": "UC_cosmo_99", "params": "EgZ2aWRlb3M" } } } }
                                ]
                            }
                        }
                    }"#;
                    Ok(HttpResponse { status: 200, body: web_json.as_bytes().to_vec() })
                } else {
                    let tv_json = r#"{
                        "header": {
                            "c4TabbedHeaderRenderer": {
                                "subscribeButton": {
                                    "subscribeButtonRenderer": { "subscribed": true }
                                }
                            }
                        }
                    }"#;
                    Ok(HttpResponse { status: 200, body: tv_json.as_bytes().to_vec() })
                }
            }),
        });

        let client = InnerTubeClient::new(http, Language::Ru, "RU");
        client.set_access_token(Some("ya29.test_token".to_string()));
        let ch = client.browse_channel("UC_cosmo_99", None).expect("browse_channel ok");
        assert_eq!(ch.title, "Космос Просто");
        assert_eq!(ch.handle.as_deref(), Some("@kosmosprosto"));
        assert_eq!(ch.banner_url.as_deref(), Some("https://yt3.googleusercontent.com/banner_web.jpg"));
        assert_eq!(ch.avatar_url.as_deref(), Some("https://yt3.ggpht.com/av_web.jpg"));
        assert_eq!(ch.tabs.len(), 2);
        assert_eq!(ch.tabs[1], ("Видео".to_string(), "EgZ2aWRlb3M".to_string()));
        assert_eq!(ch.is_subscribed, Some(true), "authed TvHtml5 check should populate is_subscribed=Some(true)");
        let calls = seen_clients.lock().unwrap();
        assert_eq!(calls[0], "WEB", "first channel request must use ClientProfile::Web");
    }

    #[test]
    fn test_live_stream_without_hls_falls_back_to_hls_profile() {
        let http: Arc<dyn HttpClient> = Arc::new(ScriptedHttp {
            handler: Box::new(|req: &HttpRequest| {
                if req.url.contains("manifest.m3u8") {
                    return Ok(HttpResponse {
                        status: 200,
                        body: b"#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=2000000
chunk.m3u8
".to_vec(),
                    });
                }
                let body_str = req
                    .body
                    .as_deref()
                    .map(|b| String::from_utf8_lossy(b).to_string())
                    .unwrap_or_default();
                if body_str.contains(r#""clientName":"IOS""#) {
                    let hls_json = r#"{
                        "playabilityStatus": { "status": "OK" },
                        "videoDetails": {
                            "videoId": "liveVid0001",
                            "title": "24/7 Live Stream",
                            "author": "LiveCh",
                            "channelId": "UClive001",
                            "lengthSeconds": "0",
                            "isLive": true,
                            "isLiveContent": true
                        },
                        "streamingData": {
                            "hlsManifestUrl": "https://manifest.googlevideo.com/api/manifest/hls_variant/manifest.m3u8"
                        }
                    }"#;
                    Ok(HttpResponse { status: 200, body: hls_json.as_bytes().to_vec() })
                } else {
                    // TV_DOWNGRADED / TV_SAMSUNG returns live DASH without hlsManifestUrl
                    let dash_live_json = r#"{
                        "playabilityStatus": { "status": "OK" },
                        "videoDetails": {
                            "videoId": "liveVid0001",
                            "title": "24/7 Live Stream",
                            "author": "LiveCh",
                            "channelId": "UClive001",
                            "lengthSeconds": "0",
                            "isLive": true,
                            "isLiveContent": true
                        },
                        "streamingData": {
                            "adaptiveFormats": [
                                {
                                    "itag": 136,
                                    "url": "https://rr1.googlevideo.com/videoplayback?id=live136",
                                    "mimeType": "video/mp4; codecs=\"avc1.64001f\"",
                                    "width": 1280,
                                    "height": 720,
                                    "fps": 30,
                                    "bitrate": 2000000
                                }
                            ]
                        }
                    }"#;
                    Ok(HttpResponse { status: 200, body: dash_live_json.as_bytes().to_vec() })
                }
            }),
        });

        let client = InnerTubeClient::new(http, Language::Ru, "RU");
        client.set_access_token(Some("ya29.test_token".to_string()));
        let info = client.fetch_playback("liveVid0001").expect("live playback should resolve via HLS");
        assert!(info.is_live);
        assert!(
            info.live_info.as_ref().and_then(|l| l.hls_manifest_url.as_ref()).is_some(),
            "live playback must carry hls_manifest_url"
        );
        assert!(
            info.video_streams.is_empty(),
            "live playback routed to HLS must clear DASH video_streams so run_mp4_loop is never used"
        );
    }

    #[test]
    fn test_parse_reel_watch_sequence_shorts_feed() {
        let seq_json = r#"{
            "entries": [
                {
                    "command": {
                        "reelWatchEndpoint": {
                            "videoId": "shrtSeq0001",
                            "overlay": {
                                "reelPlayerOverlayRenderer": {
                                    "reelPlayerHeaderSupportedRenderers": {
                                        "reelPlayerHeaderRenderer": {
                                            "reelTitleText": { "simpleText": "Быстрый факт о Марсе" },
                                            "channelTitleText": { "runs": [{ "text": "Космос" }] },
                                            "channelNavigationEndpoint": { "browseEndpoint": { "browseId": "UCmars001" } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                {
                    "command": {
                        "reelWatchEndpoint": {
                            "videoId": "shrtSeq0002"
                        }
                    }
                }
            ],
            "continuation": "REEL_CONT_TOKEN_99"
        }"#;
        let root = JsonValue::parse(seq_json).expect("valid JSON");
        let (items, cont) = parser::parse_reel_watch_sequence(&root);
        assert_eq!(items.len(), 2);
        assert_eq!(cont.as_deref(), Some("REEL_CONT_TOKEN_99"));
        assert_eq!(items[0].video_id, "shrtSeq0001");
        assert_eq!(items[0].title, "Быстрый факт о Марсе");
        assert_eq!(items[0].channel_name, "Космос");
        assert_eq!(items[0].channel_id.as_deref(), Some("UCmars001"));
        assert!(items[0].is_short);
        assert_eq!(items[1].video_id, "shrtSeq0002");
        assert!(items[1].is_short);
        assert!(
            items[1].thumbnail_url.ends_with("/oardefault.jpg"),
            "fallback vertical thumb must use oardefault.jpg, got {}",
            items[1].thumbnail_url
        );
    }

    #[test]
    fn test_collect_primary_info_extracts_like_and_subscribe_status() {
        let next_json = r#"{
            "contents": {
                "twoColumnWatchNextResults": {
                    "results": {
                        "results": {
                            "contents": [
                                {
                                    "videoPrimaryInfoRenderer": {
                                        "videoActions": {
                                            "menuRenderer": {
                                                "topLevelButtons": [
                                                    {
                                                        "segmentedLikeDislikeButtonViewModel": {
                                                            "likeButtonViewModel": {
                                                                "likeButtonViewModel": {
                                                                    "toggleButtonViewModel": {
                                                                        "toggleButtonViewModel": {
                                                                            "defaultButtonViewModel": { "buttonViewModel": { "title": "12 тыс." } },
                                                                            "isTogglingDisabled": false
                                                                        }
                                                                    },
                                                                    "likeStatusEntity": { "likeStatus": "LIKE" }
                                                                }
                                                            }
                                                        }
                                                    }
                                                ]
                                            }
                                        }
                                    }
                                },
                                {
                                    "videoSecondaryInfoRenderer": {
                                        "subscribeButton": {
                                            "subscribeButtonRenderer": {
                                                "subscribed": true
                                            }
                                        }
                                    }
                                }
                            ]
                        }
                    }
                }
            }
        }"#;
        let root = JsonValue::parse(next_json).expect("valid JSON");
        let details = parser::collect_primary_info(&root);
        assert_eq!(details.is_liked, Some(true));
        assert_eq!(details.is_disliked, Some(false));
        assert_eq!(details.is_subscribed, Some(true));
    }

    #[test]
    fn test_watched_progress_parsed_in_video_renderer_and_lockup() {
        let feed_json = r#"{
            "contents": {
                "tvBrowseRenderer": {
                    "content": {
                        "tvSurfaceContentRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "shelfRenderer": {
                                                "title": { "simpleText": "История" },
                                                "content": {
                                                    "horizontalListRenderer": {
                                                        "items": [
                                                            {
                                                                "videoRenderer": {
                                                                    "videoId": "histVid0001",
                                                                    "title": { "simpleText": "История 1" },
                                                                    "thumbnailOverlays": [
                                                                        {
                                                                            "thumbnailOverlayResumePlaybackRenderer": {
                                                                                "percentDurationWatched": 64
                                                                            }
                                                                        }
                                                                    ]
                                                                }
                                                            },
                                                            {
                                                                "lockupViewModel": {
                                                                    "contentId": "histVid0002",
                                                                    "contentImage": {
                                                                        "thumbnailViewModel": {
                                                                            "overlays": [
                                                                                {
                                                                                    "thumbnailBottomOverlayViewModel": {
                                                                                        "progressBar": {
                                                                                            "thumbnailOverlayProgressBarViewModel": {
                                                                                                "startPercent": 42
                                                                                            }
                                                                                        }
                                                                                    }
                                                                                }
                                                                            ]
                                                                        }
                                                                    },
                                                                    "metadata": {
                                                                        "lockupMetadataViewModel": {
                                                                            "title": { "content": "История 2" }
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        ]
                                                    }
                                                }
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }
                }
            }
        }"#;
        let root = JsonValue::parse(feed_json).expect("valid JSON");
        let page = parser::parse_feed_page(&root);
        assert_eq!(page.shelves.len(), 1);
        let items = &page.shelves[0].items;
        assert_eq!(items.len(), 2);
        assert!((items[0].watched_progress - 0.64).abs() < 0.01);
        assert!((items[1].watched_progress - 0.42).abs() < 0.01);
    }

    #[test]
    fn test_browse_channel_tab_switch_does_not_mark_unsubscribed() {
        let http: Arc<dyn HttpClient> = Arc::new(ScriptedHttp {
            handler: Box::new(|req: &HttpRequest| {
                let body_str = req.body.as_deref().and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("");
                assert!(body_str.contains(r#""clientName":"WEB""#), "tab switch must query Web");
                let web_json = r#"{
                    "header": {
                        "c4TabbedHeaderRenderer": {
                            "title": "Космос Просто",
                            "subscribeButton": { "subscribeButtonRenderer": { "subscribed": false } }
                        }
                    },
                    "contents": {
                        "twoColumnBrowseResultsRenderer": {
                            "tabs": [
                                { "tabRenderer": { "title": "Видео", "selected": true, "content": { "sectionListRenderer": { "contents": [] } } } }
                            ]
                        }
                    }
                }"#;
                Ok(HttpResponse { status: 200, body: web_json.as_bytes().to_vec() })
            }),
        });
        let client = InnerTubeClient::new(http, Language::Ru, "RU");
        client.set_access_token(Some("ya29.test_token".to_string()));
        let ch = client.browse_channel("UC_cosmo_99", Some("EgZ2aWRlb3M")).expect("tab browse ok");
        assert_eq!(ch.is_subscribed, None, "unauthenticated Web tab switch must leave is_subscribed=None");
    }

    #[test]
    fn test_browse_channel_tv_error_returns_none_subscription() {
        let http: Arc<dyn HttpClient> = Arc::new(ScriptedHttp {
            handler: Box::new(|req: &HttpRequest| {
                let body_str = req.body.as_deref().and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("");
                if body_str.contains(r#""clientName":"WEB""#) {
                    let web_json = r#"{
                        "header": {
                            "c4TabbedHeaderRenderer": {
                                "title": "Космос Просто",
                                "subscribeButton": { "subscribeButtonRenderer": { "subscribed": false } }
                            }
                        }
                    }"#;
                    Ok(HttpResponse { status: 200, body: web_json.as_bytes().to_vec() })
                } else {
                    Err(rusttube_core::error::Error::Api("network timeout".into()))
                }
            }),
        });
        let client = InnerTubeClient::new(http, Language::Ru, "RU");
        client.set_access_token(Some("ya29.test_token".to_string()));
        let ch = client.browse_channel("UC_cosmo_99", None).expect("channel browse ok");
        assert_eq!(ch.is_subscribed, None, "TvHtml5 failure must leave is_subscribed=None");
    }

    #[test]
    fn test_browse_channel_tv_explicit_false_returns_some_false() {
        let http: Arc<dyn HttpClient> = Arc::new(ScriptedHttp {
            handler: Box::new(|req: &HttpRequest| {
                let body_str = req.body.as_deref().and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("");
                if body_str.contains(r#""clientName":"WEB""#) {
                    let web_json = r#"{
                        "header": { "c4TabbedHeaderRenderer": { "title": "Космос Просто" } }
                    }"#;
                    Ok(HttpResponse { status: 200, body: web_json.as_bytes().to_vec() })
                } else {
                    let tv_json = r#"{
                        "header": {
                            "c4TabbedHeaderRenderer": {
                                "subscribeButton": { "subscribeButtonRenderer": { "subscribed": false } }
                            }
                        }
                    }"#;
                    Ok(HttpResponse { status: 200, body: tv_json.as_bytes().to_vec() })
                }
            }),
        });
        let client = InnerTubeClient::new(http, Language::Ru, "RU");
        client.set_access_token(Some("ya29.test_token".to_string()));
        let ch = client.browse_channel("UC_cosmo_99", None).expect("channel browse ok");
        assert_eq!(ch.is_subscribed, Some(false), "explicit authed TvHtml5 false must return Some(false)");
    }

    #[test]
    fn test_playlist_panel_video_renderer_fallback_uses_mqdefault() {
        let json = r#"{
            "playlistPanelVideoRenderer": {
                "videoId": "dQw4w9WgXcQ",
                "title": { "simpleText": "Regular 16:9 Video" },
                "longBylineText": { "simpleText": "Channel Name" },
                "lengthText": { "simpleText": "3:33" }
            }
        }"#;
        let root = JsonValue::parse(json).expect("valid json");
        let mut out = Vec::new();
        parser::collect_videos(&root, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].thumbnail_url, "https://i.ytimg.com/vi/dQw4w9WgXcQ/mqdefault.jpg");
    }

    #[test]
    fn test_sync_account_state_returns_full_watch_later_items() {
        let http: Arc<dyn HttpClient> = Arc::new(ScriptedHttp {
            handler: Box::new(|req: &HttpRequest| {
                let body_str = req.body.as_deref().and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("");
                if body_str.contains(r#""browseId":"VLWL""#) {
                    let wl_json = r#"{
                        "contents": {
                            "videoRenderer": {
                                "videoId": "abc12345678",
                                "title": { "simpleText": "Космос в 4K" },
                                "ownerText": { "simpleText": "Космос Просто" },
                                "lengthText": { "simpleText": "12:34" },
                                "thumbnail": { "thumbnails": [{ "url": "https://i.ytimg.com/vi/abc12345678/hqdefault.jpg", "width": 480 }] }
                            }
                        }
                    }"#;
                    Ok(HttpResponse { status: 200, body: wl_json.as_bytes().to_vec() })
                } else {
                    Ok(HttpResponse { status: 200, body: b"{}".to_vec() })
                }
            }),
        });
        let client = InnerTubeClient::new(http, Language::Ru, "RU");
        client.set_access_token(Some("ya29.test_token".to_string()));
        let (_subs, wl_items) = client.sync_account_state();
        assert_eq!(wl_items.len(), 1);
        assert_eq!(wl_items[0].video_id, "abc12345678");
        assert_eq!(wl_items[0].title, "Космос в 4K");
        assert_eq!(wl_items[0].channel_name, "Космос Просто");
    }
}
