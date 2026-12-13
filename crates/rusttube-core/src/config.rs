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
            api_base_url: "https://sponsor.ajay.app".into(),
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
                if let Some(l) = v.get("language").and_then(JsonValue::as_str) {
                    cfg.language = Language::from_code(l);
                }
                cfg
            }).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }
}
