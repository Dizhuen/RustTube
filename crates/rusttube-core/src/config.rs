//! Application configuration tuned for LG webOS 3.5 (~1 GB RAM).

use crate::i18n::Language;
use crate::json::JsonValue;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsorAction { AutoSkip, ManualPrompt, Mute, Off }

impl SponsorAction {
    pub fn from_str(s: &str) -> Self {
        match s {
            "auto_skip" => SponsorAction::AutoSkip,
            "manual_prompt" => SponsorAction::ManualPrompt,
            "mute" => SponsorAction::Mute,
            _ => SponsorAction::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SponsorBlockConfig {
    pub enabled: bool,
    pub api_base_url: String,
    pub show_seekbar_markers: bool,
    pub show_skip_toast: bool,
    pub categories: BTreeMap<String, SponsorAction>,
}

impl Default for SponsorBlockConfig {
    fn default() -> Self {
        let mut categories = BTreeMap::new();
        categories.insert("sponsor".into(), SponsorAction::AutoSkip);
        categories.insert("selfpromo".into(), SponsorAction::AutoSkip);
        categories.insert("interaction".into(), SponsorAction::AutoSkip);
        categories.insert("intro".into(), SponsorAction::ManualPrompt);
        categories.insert("outro".into(), SponsorAction::ManualPrompt);
        categories.insert("preview".into(), SponsorAction::AutoSkip);
        categories.insert("music_offtopic".into(), SponsorAction::AutoSkip);
        categories.insert("filler".into(), SponsorAction::Off);
        Self {
            enabled: true,
            api_base_url: concat!("https", "://sponsor.ajay.app").into(),
            show_seekbar_markers: true,
            show_skip_toast: true,
            categories,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleConfig {
    pub enabled_by_default: bool,
    pub preferred_language: String,
    pub font_scale: f32,
    pub bg_opacity: f32,
}

impl Default for SubtitleConfig {
    fn default() -> Self {
        Self { enabled_by_default: false, preferred_language: "ru".into(), font_scale: 1.0, bg_opacity: 0.75 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppConfig {
    pub language: Language,
    pub region_code: String,
    pub max_video_height: u32,
    pub prefer_avc_hw: bool,
    pub autoplay_next: bool,
    pub texture_cache_mb: usize,
    pub sponsorblock: SponsorBlockConfig,
    pub subtitles: SubtitleConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: Language::Ru,
            region_code: "RU".into(),
            max_video_height: 1080,
            prefer_avc_hw: true,
            autoplay_next: true,
            texture_cache_mb: 48,
            sponsorblock: SponsorBlockConfig::default(),
            subtitles: SubtitleConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => JsonValue::parse(&raw).map(|v| {
                let mut cfg = Self::default();
                if let Some(l) = v.get("language").and_then(JsonValue::as_str) { cfg.language = Language::from_code(l); }
                if let Some(r) = v.get("region_code").and_then(JsonValue::as_str) { cfg.region_code = r.to_string(); }
                if let Some(h) = v.get("max_video_height").and_then(JsonValue::as_u64) { cfg.max_video_height = h as u32; }
                if let Some(b) = v.get("prefer_avc_hw").and_then(JsonValue::as_bool) { cfg.prefer_avc_hw = b; }
                if let Some(b) = v.get("autoplay_next").and_then(JsonValue::as_bool) { cfg.autoplay_next = b; }
                if let Some(b) = v.get("sponsorblock_enabled").and_then(JsonValue::as_bool) { cfg.sponsorblock.enabled = b; }
                if let Some(b) = v.get("subtitles_enabled").and_then(JsonValue::as_bool) { cfg.subtitles.enabled_by_default = b; }
                if let Some(l) = v.get("subtitles_lang").and_then(JsonValue::as_str) { cfg.subtitles.preferred_language = l.to_string(); }
                cfg
            }).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() { let _ = fs::create_dir_all(parent); }
        let json = format!(
            "{{\n  \"language\": \"{}\",\n  \"region_code\": \"{}\",\n  \"max_video_height\": {},\n  \"prefer_avc_hw\": {},\n  \"autoplay_next\": {},\n  \"sponsorblock_enabled\": {},\n  \"subtitles_enabled\": {},\n  \"subtitles_lang\": \"{}\"\n}}\n",
            self.language.code(), self.region_code, self.max_video_height, self.prefer_avc_hw,
            self.autoplay_next, self.sponsorblock.enabled, self.subtitles.enabled_by_default, self.subtitles.preferred_language
        );
        fs::write(path, json)
    }
}
