//! Application configuration tuned for LG webOS 3.5 (~1 GB RAM).

use crate::i18n::Language;
use crate::json::JsonValue;
use crate::models::SleepScreenFilter;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsorAction { AutoSkip, ManualPrompt, Mute, Off }

impl SponsorAction {
    pub fn from_str(s: &str) -> Self {
        match s {
            "auto_skip" => SponsorAction::AutoSkip,
            "manual_prompt" | "prompt" => SponsorAction::ManualPrompt,
            "mute" => SponsorAction::Mute,
            _ => SponsorAction::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SponsorAction::AutoSkip => "auto_skip",
            SponsorAction::ManualPrompt => "manual_prompt",
            SponsorAction::Mute => "mute",
            SponsorAction::Off => "off",
        }
    }

    pub fn next(self) -> Self {
        match self {
            SponsorAction::AutoSkip => SponsorAction::ManualPrompt,
            SponsorAction::ManualPrompt => SponsorAction::Mute,
            SponsorAction::Mute => SponsorAction::Off,
            SponsorAction::Off => SponsorAction::AutoSkip,
        }
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            SponsorAction::AutoSkip => "Автопропуск",
            SponsorAction::ManualPrompt => "Кнопка пропуска",
            SponsorAction::Mute => "Без звука",
            SponsorAction::Off => "Выкл.",
        }
    }
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreferredCodec {
    Auto,
    H264,
    Vp9,
}

impl PreferredCodec {
    pub fn from_str(s: &str) -> Self {
        match s {
            "h264" => PreferredCodec::H264,
            "vp9" => PreferredCodec::Vp9,
            _ => PreferredCodec::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PreferredCodec::Auto => "auto",
            PreferredCodec::H264 => "h264",
            PreferredCodec::Vp9 => "vp9",
        }
    }

    pub fn next(self) -> Self {
        match self {
            PreferredCodec::Auto => PreferredCodec::H264,
            PreferredCodec::H264 => PreferredCodec::Vp9,
            PreferredCodec::Vp9 => PreferredCodec::Auto,
        }
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            PreferredCodec::Auto => "Авто",
            PreferredCodec::H264 => "H.264 (HW)",
            PreferredCodec::Vp9 => "VP9",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackProfile {
    pub max_height: u32,
    pub max_fps: u32,
    pub preferred_codec: PreferredCodec,
}

impl Default for PlaybackProfile {
    fn default() -> Self {
        Self {
            max_height: 1080,
            max_fps: 60,
            preferred_codec: PreferredCodec::Auto,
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
    pub text_color: u8,    // 0=White, 1=Yellow, 2=Cyan, 3=Green
    pub text_opacity: f32, // 1.0, 0.75, 0.5
    pub bg_color: u8,      // 0=Black, 1=DarkGray, 2=DarkBlue
    pub bg_opacity: f32,   // 0.0, 0.25, 0.5, 0.75, 1.0
    pub edge_style: u8,    // 0=DropShadow, 1=Outline, 2=None
}

impl Default for SubtitleConfig {
    fn default() -> Self {
        Self {
            enabled_by_default: false,
            preferred_language: "ru".into(),
            font_scale: 1.0,
            text_color: 0,
            text_opacity: 1.0,
            bg_color: 0,
            bg_opacity: 0.75,
            edge_style: 0,
        }
    }
}

impl SubtitleConfig {
    pub fn text_rgb(&self) -> [u8; 3] {
        match self.text_color {
            1 => [0xFF, 0xEB, 0x3B],
            2 => [0x00, 0xE5, 0xFF],
            3 => [0x69, 0xF0, 0xAE],
            _ => [0xFF, 0xFF, 0xFF],
        }
    }
    pub fn text_color_name(&self) -> &'static str {
        match self.text_color { 1 => "Жёлтый", 2 => "Голубой", 3 => "Зелёный", _ => "Белый" }
    }
    pub fn bg_rgb(&self) -> [u8; 3] {
        match self.bg_color {
            1 => [0x22, 0x22, 0x26],
            2 => [0x0D, 0x1B, 0x2A],
            _ => [0x08, 0x08, 0x08],
        }
    }
    pub fn bg_color_name(&self) -> &'static str {
        match self.bg_color { 1 => "Тёмно-серый", 2 => "Тёмно-синий", _ => "Чёрный" }
    }
    pub fn edge_style_name(&self) -> &'static str {
        match self.edge_style { 1 => "Обводка", 2 => "Нет", _ => "Тень" }
    }
    pub fn cycle_font_scale(&mut self) {
        self.font_scale = match (self.font_scale * 100.0).round() as i32 {
            i32::MIN..=85 => 1.0,
            86..=110 => 1.25,
            111..=135 => 1.5,
            136..=160 => 1.75,
            _ => 0.75,
        };
    }
    pub fn cycle_text_opacity(&mut self) {
        self.text_opacity = if self.text_opacity > 0.85 { 0.75 } else if self.text_opacity > 0.6 { 0.5 } else { 1.0 };
    }
    pub fn cycle_bg_opacity(&mut self) {
        self.bg_opacity = match (self.bg_opacity * 100.0).round() as i32 {
            i32::MIN..=10 => 0.25,
            11..=35 => 0.50,
            36..=60 => 0.75,
            61..=85 => 1.0,
            _ => 0.0,
        };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepModeConfig {
    pub enabled: bool,
    pub screen_filter: SleepScreenFilter,
    /// 0 = off, else TV volume ceiling (5, 10, 15, 20, 25, 30)
    pub volume_cap: u8,
    /// 0 = off, else TV backlight ceiling % (10, 20, 30, 40, 50, 60)
    pub brightness_cap: u8,
    /// Disables dynamic contrast / local dimming / auto energy saving and locks backlight static
    pub fixed_video_brightness: bool,
}

impl Default for SleepModeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            screen_filter: SleepScreenFilter::Warm,
            volume_cap: 15,
            brightness_cap: 30,
            fixed_video_brightness: false,
        }
    }
}

impl SleepModeConfig {
    pub const VOLUME_CAPS: [u8; 7] = [0, 5, 10, 15, 20, 25, 30];
    pub const BRIGHTNESS_CAPS: [u8; 7] = [0, 10, 20, 30, 40, 50, 60];

    pub fn next_volume_cap(cur: u8) -> u8 {
        let pos = Self::VOLUME_CAPS.iter().position(|&v| v == cur).unwrap_or(0);
        Self::VOLUME_CAPS[(pos + 1) % Self::VOLUME_CAPS.len()]
    }

    pub fn next_brightness_cap(cur: u8) -> u8 {
        let pos = Self::BRIGHTNESS_CAPS.iter().position(|&v| v == cur).unwrap_or(0);
        Self::BRIGHTNESS_CAPS[(pos + 1) % Self::BRIGHTNESS_CAPS.len()]
    }

    pub fn volume_cap_label(&self) -> String {
        if self.volume_cap == 0 { "Выкл".into() } else { format!("до {}", self.volume_cap) }
    }

    pub fn brightness_cap_label(&self) -> String {
        if self.brightness_cap == 0 { "Выкл".into() } else { format!("до {}%", self.brightness_cap) }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppConfig {
    pub language: Language,
    pub region_code: String,
    pub max_video_height: u32,
    pub max_video_fps: u32,
    pub preferred_codec: PreferredCodec,
    pub default_playback_speed: f32,
    pub prefer_avc_hw: bool,
    pub autoplay_next: bool,
    pub texture_cache_mb: usize,
    pub sponsorblock: SponsorBlockConfig,
    pub subtitles: SubtitleConfig,
    pub anim_ui: bool,
    pub anim_player_osd: bool,
    pub anim_subtitles: bool,
    pub anim_panels: bool,
    pub anim_focus: bool,
    pub devmode_renew_url: String,
    pub lounge_screen_id: String,
    pub web_remote_enabled: bool,
    pub abr_enabled: bool,
    pub ryd_enabled: bool,
    pub dearrow_enabled: bool,
    pub sleep_mode: SleepModeConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: Language::Ru,
            region_code: "RU".into(),
            max_video_height: 1080,
            max_video_fps: 60,
            preferred_codec: PreferredCodec::Auto,
            default_playback_speed: 1.0,
            prefer_avc_hw: true,
            autoplay_next: true,
            texture_cache_mb: 24,
            sponsorblock: SponsorBlockConfig::default(),
            subtitles: SubtitleConfig::default(),
            anim_ui: true,
            anim_player_osd: true,
            anim_subtitles: true,
            anim_panels: true,
            anim_focus: true,
            devmode_renew_url: String::new(),
            lounge_screen_id: String::new(),
            web_remote_enabled: true,
            abr_enabled: true,
            ryd_enabled: true,
            dearrow_enabled: false,
            sleep_mode: SleepModeConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn playback_profile(&self) -> PlaybackProfile {
        PlaybackProfile {
            max_height: self.max_video_height,
            max_fps: self.max_video_fps,
            preferred_codec: self.preferred_codec,
        }
    }

    /// Returns a writable persistent directory for config & user data on LG webOS 3.5 and Linux.
    pub fn persistent_dir() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                let p = PathBuf::from(xdg).join("rusttube");
                if fs::create_dir_all(&p).is_ok() { return p; }
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                let p = PathBuf::from(home).join(".config").join("rusttube");
                if fs::create_dir_all(&p).is_ok() { return p; }
            }
        }
        let webos_fallback = PathBuf::from("/media/developer/temp/webosbrew/com.rusttube.app");
        if Path::new("/media/developer").exists() && fs::create_dir_all(&webos_fallback).is_ok() {
            return webos_fallback;
        }
        PathBuf::from(".")
    }

    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => JsonValue::parse(&raw).map(|v| {
                let mut cfg = Self::default();
                if let Some(l) = v.get("language").and_then(JsonValue::as_str) {
                    cfg.language = Language::from_code(l);
                }
                if let Some(r) = v.get("region_code").and_then(JsonValue::as_str) {
                    cfg.region_code = r.to_string();
                }
                if let Some(h) = v.get("max_video_height").and_then(JsonValue::as_u64) {
                    cfg.max_video_height = h as u32;
                }
                if let Some(b) = v.get("prefer_avc_hw").and_then(JsonValue::as_bool) {
                    cfg.prefer_avc_hw = b;
                }
                if let Some(b) = v.get("autoplay_next").and_then(JsonValue::as_bool) {
                    cfg.autoplay_next = b;
                }
                if let Some(mb) = v.get("texture_cache_mb").and_then(JsonValue::as_u64) {
                    cfg.texture_cache_mb = (mb as usize).clamp(16, 64);
                }
                if let Some(b) = v.get("sponsorblock_enabled").and_then(JsonValue::as_bool) {
                    cfg.sponsorblock.enabled = b;
                }
                if let Some(b) = v.get("sponsorblock_show_seekbar_markers").and_then(JsonValue::as_bool) {
                    cfg.sponsorblock.show_seekbar_markers = b;
                }
                if let Some(b) = v.get("sponsorblock_show_skip_toast").and_then(JsonValue::as_bool) {
                    cfg.sponsorblock.show_skip_toast = b;
                }
                if let Some(cats) = v.get("sponsorblock_categories").and_then(JsonValue::as_object) {
                    for (k, val) in cats {
                        if let Some(s) = val.as_str() {
                            cfg.sponsorblock.categories.insert(k.clone(), SponsorAction::from_str(s));
                        }
                    }
                }
                if let Some(b) = v.get("subtitles_enabled").and_then(JsonValue::as_bool) {
                    cfg.subtitles.enabled_by_default = b;
                }
                if let Some(l) = v.get("subtitles_lang").and_then(JsonValue::as_str) {
                    cfg.subtitles.preferred_language = l.to_string();
                }
                if let Some(sc) = v.get("subtitles_font_scale").and_then(JsonValue::as_f64) {
                    cfg.subtitles.font_scale = finite_clamp(sc as f32, 1.0, 0.75, 1.75);
                }
                if let Some(op) = v.get("subtitles_bg_opacity").and_then(JsonValue::as_f64) {
                    cfg.subtitles.bg_opacity = finite_clamp(op as f32, 0.75, 0.0, 1.0);
                }
                if let Some(tc) = v.get("subtitles_text_color").and_then(JsonValue::as_u64) {
                    cfg.subtitles.text_color = match tc {
                        0..=3 => tc as u8,
                        _ => 0,
                    };
                }
                if let Some(to) = v.get("subtitles_text_opacity").and_then(JsonValue::as_f64) {
                    cfg.subtitles.text_opacity = finite_clamp(to as f32, 1.0, 0.25, 1.0);
                }
                if let Some(bc) = v.get("subtitles_bg_color").and_then(JsonValue::as_u64) {
                    cfg.subtitles.bg_color = match bc {
                        0..=2 => bc as u8,
                        _ => 0,
                    };
                }
                if let Some(es) = v.get("subtitles_edge_style").and_then(JsonValue::as_u64) {
                    cfg.subtitles.edge_style = match es {
                        0..=2 => es as u8,
                        _ => 1,
                    };
                }
                if let Some(b) = v.get("anim_ui").and_then(JsonValue::as_bool) {
                    cfg.anim_ui = b;
                }
                if let Some(b) = v.get("anim_player_osd").and_then(JsonValue::as_bool) {
                    cfg.anim_player_osd = b;
                }
                if let Some(b) = v.get("anim_subtitles").and_then(JsonValue::as_bool) {
                    cfg.anim_subtitles = b;
                }
                if let Some(b) = v.get("anim_panels").and_then(JsonValue::as_bool) {
                    cfg.anim_panels = b;
                }
                if let Some(b) = v.get("anim_focus").and_then(JsonValue::as_bool) {
                    cfg.anim_focus = b;
                }
                if let Some(u) = v.get("devmode_renew_url").and_then(JsonValue::as_str) {
                    cfg.devmode_renew_url = u.to_string();
                }
                if let Some(id) = v.get("lounge_screen_id").and_then(JsonValue::as_str) {
                    cfg.lounge_screen_id = id.to_string();
                }
                if let Some(b) = v.get("web_remote_enabled").and_then(JsonValue::as_bool) {
                    cfg.web_remote_enabled = b;
                }
                if let Some(b) = v.get("abr_enabled").and_then(JsonValue::as_bool) {
                    cfg.abr_enabled = b;
                }
                if let Some(b) = v.get("ryd_enabled").and_then(JsonValue::as_bool) {
                    cfg.ryd_enabled = b;
                }
                if let Some(b) = v.get("dearrow_enabled").and_then(JsonValue::as_bool) {
                    cfg.dearrow_enabled = b;
                }
                if let Some(c) = v.get("preferred_codec").and_then(JsonValue::as_str) {
                    cfg.preferred_codec = PreferredCodec::from_str(c);
                } else if let Some(avc) = v.get("prefer_avc_hw").and_then(JsonValue::as_bool) {
                    cfg.preferred_codec = if avc { PreferredCodec::Auto } else { PreferredCodec::Vp9 };
                }
                if let Some(fps) = v.get("max_video_fps").and_then(JsonValue::as_u64) {
                    cfg.max_video_fps = if fps <= 30 { 30 } else { 60 };
                }
                if let Some(sp) = v.get("default_playback_speed").and_then(JsonValue::as_f64) {
                    cfg.default_playback_speed = finite_clamp(sp as f32, 1.0, 0.25, 2.0);
                }
                if let Some(sf) = v.get("sleep_screen_filter").and_then(JsonValue::as_str) {
                    cfg.sleep_mode.screen_filter = SleepScreenFilter::from_str(sf);
                }
                if let Some(vc) = v.get("sleep_volume_cap").and_then(JsonValue::as_u64) {
                    cfg.sleep_mode.volume_cap = (vc as u8).min(60);
                }
                if let Some(bc) = v.get("sleep_brightness_cap").and_then(JsonValue::as_u64) {
                    cfg.sleep_mode.brightness_cap = (bc as u8).min(100);
                }
                if let Some(fb) = v.get("sleep_fixed_video_brightness").and_then(JsonValue::as_bool) {
                    cfg.sleep_mode.fixed_video_brightness = fb;
                }
                cfg
            }).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        // Non-blocking save: enqueued to AsyncDiskWriter (creates parent dirs on background thread).
        let cats_json = JsonValue::object(
            self.sponsorblock
                .categories
                .iter()
                .map(|(k, v)| (k.as_str(), JsonValue::String(v.as_str().into())))
                .collect(),
        );
        let root = JsonValue::object(vec![
            ("language", JsonValue::String(self.language.code().into())),
            ("region_code", JsonValue::String(self.region_code.clone())),
            ("max_video_height", JsonValue::Number(self.max_video_height as f64)),
            ("max_video_fps", JsonValue::Number(self.max_video_fps as f64)),
            ("preferred_codec", JsonValue::String(self.preferred_codec.as_str().into())),
            ("default_playback_speed", JsonValue::Number(self.default_playback_speed as f64)),
            ("prefer_avc_hw", JsonValue::Bool(self.preferred_codec != PreferredCodec::Vp9)),
            ("autoplay_next", JsonValue::Bool(self.autoplay_next)),
            ("texture_cache_mb", JsonValue::Number(self.texture_cache_mb as f64)),
            ("sponsorblock_enabled", JsonValue::Bool(self.sponsorblock.enabled)),
            ("sponsorblock_show_seekbar_markers", JsonValue::Bool(self.sponsorblock.show_seekbar_markers)),
            ("sponsorblock_show_skip_toast", JsonValue::Bool(self.sponsorblock.show_skip_toast)),
            ("sponsorblock_categories", cats_json),
            ("subtitles_enabled", JsonValue::Bool(self.subtitles.enabled_by_default)),
            ("subtitles_lang", JsonValue::String(self.subtitles.preferred_language.clone())),
            ("subtitles_font_scale", JsonValue::Number(self.subtitles.font_scale as f64)),
            ("subtitles_bg_opacity", JsonValue::Number(self.subtitles.bg_opacity as f64)),
            ("subtitles_text_color", JsonValue::Number(self.subtitles.text_color as f64)),
            ("subtitles_text_opacity", JsonValue::Number(self.subtitles.text_opacity as f64)),
            ("subtitles_bg_color", JsonValue::Number(self.subtitles.bg_color as f64)),
            ("subtitles_edge_style", JsonValue::Number(self.subtitles.edge_style as f64)),
            ("anim_ui", JsonValue::Bool(self.anim_ui)),
            ("anim_player_osd", JsonValue::Bool(self.anim_player_osd)),
            ("anim_subtitles", JsonValue::Bool(self.anim_subtitles)),
            ("anim_panels", JsonValue::Bool(self.anim_panels)),
            ("anim_focus", JsonValue::Bool(self.anim_focus)),
            ("devmode_renew_url", JsonValue::String(self.devmode_renew_url.clone())),
            ("lounge_screen_id", JsonValue::String(self.lounge_screen_id.clone())),
            ("web_remote_enabled", JsonValue::Bool(self.web_remote_enabled)),
            ("abr_enabled", JsonValue::Bool(self.abr_enabled)),
            ("ryd_enabled", JsonValue::Bool(self.ryd_enabled)),
            ("dearrow_enabled", JsonValue::Bool(self.dearrow_enabled)),
            ("sleep_screen_filter", JsonValue::String(self.sleep_mode.screen_filter.as_str().into())),
            ("sleep_volume_cap", JsonValue::Number(self.sleep_mode.volume_cap as f64)),
            ("sleep_brightness_cap", JsonValue::Number(self.sleep_mode.brightness_cap as f64)),
            ("sleep_fixed_video_brightness", JsonValue::Bool(self.sleep_mode.fixed_video_brightness)),
        ]);
        crate::storage::async_write_private(path.to_path_buf(), root.to_json_string().into_bytes());
        Ok(())
    }
}

#[inline]
pub fn finite_clamp(val: f32, default: f32, min: f32, max: f32) -> f32 {
    if val.is_finite() {
        val.clamp(min, max)
    } else {
        default
    }
}
