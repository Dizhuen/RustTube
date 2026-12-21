//! `rusttube-sponsorblock`: Standalone SponsorBlock v2 integration.

pub mod ryd_dearrow;

use rusttube_core::config::{SponsorAction, SponsorBlockConfig};
use rusttube_core::error::Result;
use rusttube_core::http::{url_encode, HttpClient, HttpRequest};
use rusttube_core::json::JsonValue;
use rusttube_core::sha256::sha256_hex;
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct SponsorSegment {
    pub uuid: String,
    pub category: String,
    pub start_secs: f64,
    pub end_secs: f64,
    pub action_type: String,
}

impl SponsorSegment {
    pub fn marker_rgba(&self) -> [u8; 4] {
        match self.category.as_str() {
            "sponsor" => [0x00, 0xD4, 0x00, 0xFF],
            "selfpromo" => [0xFF, 0xFF, 0x00, 0xFF],
            "interaction" => [0xCC, 0x00, 0xFF, 0xFF],
            "intro" => [0x00, 0xFF, 0xFF, 0xFF],
            "outro" => [0x02, 0x02, 0xED, 0xFF],
            "preview" => [0x00, 0x8F, 0xD6, 0xFF],
            "music_offtopic" => [0xFF, 0x99, 0x00, 0xFF],
            "filler" => [0x73, 0x00, 0xFF, 0xFF],
            _ => [0x00, 0xD4, 0x00, 0xFF],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SkipDirective {
    None,
    AutoSkip { target_secs: f64, undo_secs: f64, segment: SponsorSegment },
    PromptSkip(SponsorSegment),
    MuteAudio(bool),
}

pub struct SponsorBlockClient { http: Arc<dyn HttpClient>, base_url: String }

impl SponsorBlockClient {
    pub fn new(http: Arc<dyn HttpClient>, base_url: impl Into<String>) -> Self {
        Self { http, base_url: base_url.into() }
    }

    pub fn fetch_segments(&self, video_id: &str, config: &SponsorBlockConfig) -> Result<Vec<SponsorSegment>> {
        if !config.enabled { return Ok(Vec::new()); }
        let active_cats: Vec<String> = config.categories.iter()
            .filter(|(_, act)| **act != SponsorAction::Off)
            .map(|(cat, _)| format!("\"{}\"", cat))
            .collect();
        if active_cats.is_empty() { return Ok(Vec::new()); }
        let prefix = &sha256_hex(video_id.as_bytes())[..4];
        let cats_param = url_encode(&format!("[{}]", active_cats.join(",")));
        let url = format!("{}/api/skipSegments/{}?categories={}", self.base_url.trim_end_matches('/'), prefix, cats_param);
        let resp = match self.http.execute(&HttpRequest::get(url)) {
            Ok(r) if r.status >= 200 && r.status < 300 => r,
            _ => {
                let mirror = format!("{}{}?categories={}", concat!("https", "://sponsorblock.inf.re/api/skipSegments/"), prefix, cats_param);
                match self.http.execute(&HttpRequest::get(mirror)) {
                    Ok(r) if r.status >= 200 && r.status < 300 => r,
                    _ => return Ok(Vec::new()),
                }
            }
        };
        let json = JsonValue::parse(&resp.text()?)?;
        let mut out = Vec::new();
        if let Some(videos) = json.as_array() {
            for entry in videos {
                if entry.get("videoID").and_then(JsonValue::as_str) != Some(video_id) { continue; }
                if let Some(segs) = entry.get("segments").and_then(JsonValue::as_array) {
                    for seg in segs {
                        let pair = match seg.get("segment").and_then(JsonValue::as_array) {
                            Some(p) if p.len() == 2 => p, _ => continue,
                        };
                        let start = pair[0].as_f64().unwrap_or(0.0);
                        let end = pair[1].as_f64().unwrap_or(0.0);
                        if end <= start { continue; }
                        out.push(SponsorSegment {
                            uuid: seg.get("UUID").and_then(JsonValue::as_str).unwrap_or_default().to_string(),
                            category: seg.get("category").and_then(JsonValue::as_str).unwrap_or("sponsor").to_string(),
                            start_secs: start, end_secs: end,
                            action_type: seg.get("actionType").and_then(JsonValue::as_str).unwrap_or("skip").to_string(),
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| a.start_secs.partial_cmp(&b.start_secs).unwrap_or(std::cmp::Ordering::Equal));
        Ok(out)
    }
}

#[derive(Default)]
pub struct SponsorBlockEngine {
    segments: Vec<SponsorSegment>,
    skipped_uuids: HashSet<String>,
    last_undo: Option<(String, f64)>,
    muted_segment_uuid: Option<String>,
}

impl SponsorBlockEngine {
    pub fn load_segments(&mut self, segments: Vec<SponsorSegment>) {
        self.segments = segments;
        self.skipped_uuids.clear();
        self.last_undo = None;
        self.muted_segment_uuid = None;
    }
    pub fn segments(&self) -> &[SponsorSegment] { &self.segments }
    pub fn is_muted_by_segment(&self) -> bool { self.muted_segment_uuid.is_some() }
    pub fn evaluate(&mut self, position_secs: f64, cfg: &SponsorBlockConfig) -> SkipDirective {
        if !cfg.enabled {
            if self.muted_segment_uuid.take().is_some() {
                return SkipDirective::MuteAudio(false);
            }
            return SkipDirective::None;
        }
        let mut active_mute_uuid: Option<String> = None;
        for seg in &self.segments {
            if position_secs >= seg.start_secs && position_secs < seg.end_secs - 0.25 {
                let action = cfg.categories.get(&seg.category).copied().unwrap_or(SponsorAction::Off);
                match action {
                    SponsorAction::AutoSkip => {
                        if !self.skipped_uuids.contains(&seg.uuid) {
                            self.muted_segment_uuid = None;
                            self.skipped_uuids.insert(seg.uuid.clone());
                            self.last_undo = Some((seg.uuid.clone(), position_secs));
                            return SkipDirective::AutoSkip { target_secs: seg.end_secs, undo_secs: position_secs, segment: seg.clone() };
                        }
                    }
                    SponsorAction::ManualPrompt => {
                        if !self.skipped_uuids.contains(&seg.uuid) {
                            if self.muted_segment_uuid.take().is_some() {
                                return SkipDirective::MuteAudio(false);
                            }
                            return SkipDirective::PromptSkip(seg.clone());
                        }
                    }
                    SponsorAction::Mute => {
                        active_mute_uuid = Some(seg.uuid.clone());
                    }
                    SponsorAction::Off => {}
                }
            }
        }
        if let Some(uuid) = active_mute_uuid {
            self.muted_segment_uuid = Some(uuid);
            SkipDirective::MuteAudio(true)
        } else if self.muted_segment_uuid.take().is_some() {
            SkipDirective::MuteAudio(false)
        } else {
            SkipDirective::None
        }
    }
    pub fn undo_last_skip(&mut self) -> Option<f64> { self.last_undo.take().map(|(_, pos)| pos) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusttube_core::http::MockHttpClient;
    #[test]
    fn test_privacy_hash_lookup_and_auto_skip_with_undo() {
        let mock = Arc::new(MockHttpClient::new());
        mock.stub("/api/skipSegments/5f6b", 200,
            r#"[{"videoID":"dQw4w9WgXcQ","segments":[{"UUID":"seg-1","category":"sponsor","actionType":"skip","segment":[10.0,42.5]}]}]"#);
        let client = SponsorBlockClient::new(mock, "https://sponsor.ajay.app");
        let cfg = SponsorBlockConfig::default();
        let segs = client.fetch_segments("dQw4w9WgXcQ", &cfg).unwrap();
        assert_eq!(segs.len(), 1);
        let mut engine = SponsorBlockEngine::default();
        engine.load_segments(segs);
        match engine.evaluate(12.0, &cfg) {
            SkipDirective::AutoSkip { target_secs, .. } => assert_eq!(target_secs, 42.5),
            other => panic!("Expected AutoSkip, got {:?}", other),
        }
        assert_eq!(engine.undo_last_skip(), Some(12.0));
        assert_eq!(engine.evaluate(12.5, &cfg), SkipDirective::None);
    }
}


#[cfg(test)]
mod p0_sb_tests {
    use super::*;

    #[test]
    fn tz020_mute_audio_unmutes_on_exit() {
        let mut cfg = SponsorBlockConfig::default();
        cfg.enabled = true;
        cfg.categories.insert("sponsor".into(), SponsorAction::Mute);
        let mut eng = SponsorBlockEngine::default();
        eng.load_segments(vec![SponsorSegment {
            uuid: "mute-1".into(),
            category: "sponsor".into(),
            start_secs: 10.0,
            end_secs: 20.0,
            action_type: "mute".into(),
        }]);
        assert!(matches!(eng.evaluate(5.0, &cfg), SkipDirective::None));
        assert!(matches!(eng.evaluate(15.0, &cfg), SkipDirective::MuteAudio(true)));
        assert!(matches!(eng.evaluate(25.0, &cfg), SkipDirective::MuteAudio(false)));
        assert!(matches!(eng.evaluate(26.0, &cfg), SkipDirective::None));
    }
}
