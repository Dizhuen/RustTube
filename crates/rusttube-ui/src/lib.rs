//! `rusttube-ui`: Pixel-accurate 1080p YouTube for TV UI, animated splash screen,
//! real SVG-rasterized icon atlas, Roboto font atlas, spatial D-pad focus engine,
//! TV search keyboard + selectable results, transparent video-plane Watch OSD,
//! OAuth2 activation modal, and Settings.

pub mod font_atlas;
pub mod icon_atlas;
pub mod panels;
pub mod software;

use rusttube_core::config::AppConfig;
use rusttube_core::i18n::strings;
use rusttube_core::models::{ChannelPage, DeviceCodePrompt, FeedPage, NavSection, PlaybackInfo, Playlist, SearchFilter, VideoItem};
use rusttube_sponsorblock::SponsorSegment;

pub mod theme {
    pub type Rgba = [u8; 4];
    pub const LOGICAL_WIDTH: f32 = 1920.0;
    pub const LOGICAL_HEIGHT: f32 = 1080.0;

    pub const BG_TRANSPARENT: Rgba = [0x00, 0x00, 0x00, 0x00];
    pub const BG_SPLASH: Rgba = [0x18, 0x18, 0x18, 0xFF];
    pub const BG_CANVAS: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];
    pub const BG_RAIL_COLLAPSED: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];
    pub const BG_RAIL_EXPANDED: Rgba = [0x12, 0x12, 0x12, 0xFA];
    pub const BG_SURFACE: Rgba = [0x27, 0x27, 0x27, 0xFF];
    pub const BG_SURFACE_ELEVATED: Rgba = [0x38, 0x38, 0x38, 0xFF];
    pub const BG_CHIP_ACTIVE: Rgba = [0xF1, 0xF1, 0xF1, 0xFF];
    pub const BG_BADGE_DURATION: Rgba = [0x00, 0x00, 0x00, 0xD8];
    pub const BG_TOAST: Rgba = [0x1C, 0x1C, 0x1C, 0xF0];
    pub const DIVIDER: Rgba = [0x2A, 0x2A, 0x2A, 0xFF];

    pub const TEXT_PRIMARY: Rgba = [0xF1, 0xF1, 0xF1, 0xFF];
    pub const TEXT_SECONDARY: Rgba = [0xAA, 0xAA, 0xAA, 0xFF];
    pub const TEXT_ON_LIGHT: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];

    pub const YT_RED: Rgba = [0xFF, 0x00, 0x00, 0xFF];
    pub const YT_LIVE_RED: Rgba = [0xCC, 0x00, 0x00, 0xFF];
    pub const FOCUS_RING: Rgba = [0xFF, 0xFF, 0xFF, 0xFF];

    pub const SEEKBAR_TRACK: Rgba = [0xFF, 0xFF, 0xFF, 0x4D];
    pub const SEEKBAR_BUFFERED: Rgba = [0xFF, 0xFF, 0xFF, 0x80];

    pub const RAIL_COLLAPSED_W: f32 = 104.0;
    pub const RAIL_EXPANDED_W: f32 = 324.0;
    pub const CONTENT_LEFT: f32 = 136.0;
    pub const CARD_W: f32 = 496.0;
    pub const CARD_H: f32 = 279.0;
    pub const CARD_GAP: f32 = 32.0;
    pub const SHELF_STEP_Y: f32 = 456.0;
}

pub mod navigation {
    use rusttube_core::models::NavSection;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RemoteKey {
        Up, Down, Left, Right, Select, Back, PlayPause, Play, Pause, Stop,
        Rewind, FastForward, Red, Green, Yellow, Blue, ChannelUp, ChannelDown, Digit(u8), Info, Menu,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum FocusZone {
        SidebarRail { index: usize },
        SearchBar,
        CategoryChips { index: usize },
        ShelfCard { shelf: usize, card: usize },
        SearchKeyboard { row: usize, col: usize },
        SearchResult { index: usize },
        PlayerSeekbar,
        PlayerControls { button: usize },
        SettingsList { index: usize },
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ActiveScreen {
        Splash,
        Browse(NavSection),
        Watch,
        PlaylistMix,
        Channel,
        ShortsPlayer,
    }

    #[derive(Debug, Clone)]
    pub struct NavigationState {
        pub screen: ActiveScreen,
        pub focus: FocusZone,
        pub rail_expanded: bool,
        pub active_section: NavSection,
        pub selected_chip: usize,
        pub shelf_scroll_y: usize,
        pub card_scroll_x: usize,
        pub search_cyrillic: bool,
        pub search_layout: u8,
        pub splash_progress: f32,
        pub history: Vec<ActiveScreen>,
    }

    impl Default for NavigationState {
        fn default() -> Self {
            Self {
                screen: ActiveScreen::Browse(NavSection::Home),
                focus: FocusZone::ShelfCard { shelf: 0, card: 0 },
                rail_expanded: false,
                active_section: NavSection::Home,
                selected_chip: 0,
                shelf_scroll_y: 0,
                card_scroll_x: 0,
                search_cyrillic: true,
                search_layout: 0,
                splash_progress: 1.0,
                history: Vec::new(),
            }
        }
    }

    impl NavigationState {
        pub fn with_splash() -> Self {
            Self { screen: ActiveScreen::Splash, splash_progress: 0.0, ..Self::default() }
        }

        pub fn push_screen(&mut self, next: ActiveScreen) {
            if self.screen != ActiveScreen::Splash { self.history.push(self.screen); }
            self.screen = next;
            self.rail_expanded = false;
            self.shelf_scroll_y = 0;
            self.card_scroll_x = 0;
            self.focus = match next {
                ActiveScreen::Splash => FocusZone::ShelfCard { shelf: 0, card: 0 },
                ActiveScreen::Watch => FocusZone::PlayerControls { button: 1 },
                ActiveScreen::Browse(NavSection::Search) => FocusZone::SearchKeyboard { row: 0, col: 0 },
                ActiveScreen::Browse(NavSection::Settings) => FocusZone::SettingsList { index: 0 },
                _ => FocusZone::ShelfCard { shelf: 0, card: 0 },
            };
        }

        pub fn pop_screen(&mut self) -> bool {
            if let Some(prev) = self.history.pop() {
                self.screen = prev;
                self.focus = match prev {
                    ActiveScreen::Browse(NavSection::Search) => FocusZone::SearchKeyboard { row: 0, col: 0 },
                    ActiveScreen::Browse(NavSection::Settings) => FocusZone::SettingsList { index: 0 },
                    _ => FocusZone::ShelfCard { shelf: 0, card: 0 },
                };
                true
            } else {
                false
            }
        }

        pub fn handle_key(&mut self, key: RemoteKey, chip_count: usize, shelf_counts: &[usize], settings_count: usize) {
            if self.screen == ActiveScreen::Splash {
                self.splash_progress = 1.0;
                self.screen = ActiveScreen::Browse(NavSection::Home);
                return;
            }
            let search_results = shelf_counts.first().copied().unwrap_or(0).min(4);
            match self.focus {
                FocusZone::SidebarRail { index } => match key {
                    RemoteKey::Up if index > 0 => self.focus = FocusZone::SidebarRail { index: index - 1 },
                    RemoteKey::Down if index + 1 < NavSection::ALL.len() => self.focus = FocusZone::SidebarRail { index: index + 1 },
                    RemoteKey::Right | RemoteKey::Select => {
                        let sec = NavSection::ALL[index];
                        self.active_section = sec;
                        self.screen = ActiveScreen::Browse(sec);
                        self.rail_expanded = false;
                        self.shelf_scroll_y = 0;
                        self.card_scroll_x = 0;
                        self.focus = match sec {
                            NavSection::Search => FocusZone::SearchKeyboard { row: 0, col: 0 },
                            NavSection::Settings => FocusZone::SettingsList { index: 0 },
                            _ => FocusZone::ShelfCard { shelf: 0, card: 0 },
                        };
                    }
                    RemoteKey::Back => { self.rail_expanded = false; self.focus = FocusZone::ShelfCard { shelf: 0, card: 0 }; }
                    _ => {}
                },
                FocusZone::SearchBar => match key {
                    RemoteKey::Left | RemoteKey::Back => { self.rail_expanded = true; self.focus = FocusZone::SidebarRail { index: 0 }; }
                    RemoteKey::Down => {
                        if chip_count > 0 { self.focus = FocusZone::CategoryChips { index: self.selected_chip.min(chip_count - 1) }; }
                        else if !shelf_counts.is_empty() { self.focus = FocusZone::ShelfCard { shelf: 0, card: 0 }; }
                    }
                    RemoteKey::Select => { self.active_section = NavSection::Search; self.push_screen(ActiveScreen::Browse(NavSection::Search)); }
                    _ => {}
                },
                FocusZone::CategoryChips { index } => match key {
                    RemoteKey::Left if index > 0 => self.focus = FocusZone::CategoryChips { index: index - 1 },
                    RemoteKey::Left | RemoteKey::Back => {
                        self.rail_expanded = true;
                        let sec_idx = NavSection::ALL.iter().position(|&s| s == self.active_section).unwrap_or(1);
                        self.focus = FocusZone::SidebarRail { index: sec_idx };
                    }
                    RemoteKey::Right if index + 1 < chip_count => self.focus = FocusZone::CategoryChips { index: index + 1 },
                    RemoteKey::Up => self.focus = FocusZone::SearchBar,
                    RemoteKey::Down if !shelf_counts.is_empty() => self.focus = FocusZone::ShelfCard { shelf: 0, card: 0 },
                    RemoteKey::Select => self.selected_chip = index,
                    _ => {}
                },
                FocusZone::ShelfCard { shelf, card } => match key {
                    RemoteKey::Left if card > 0 => {
                        let next_c = card - 1;
                        if next_c < self.card_scroll_x { self.card_scroll_x = next_c; }
                        self.focus = FocusZone::ShelfCard { shelf, card: next_c };
                    }
                    RemoteKey::Left | RemoteKey::Back => {
                        self.rail_expanded = true;
                        let sec_idx = NavSection::ALL.iter().position(|&s| s == self.active_section).unwrap_or(1);
                        self.focus = FocusZone::SidebarRail { index: sec_idx };
                    }
                    RemoteKey::Right if card + 1 < shelf_counts.get(shelf).copied().unwrap_or(0) => {
                        let next_c = card + 1;
                        if next_c >= self.card_scroll_x + 3 { self.card_scroll_x = next_c - 2; }
                        self.focus = FocusZone::ShelfCard { shelf, card: next_c };
                    }
                    RemoteKey::Up if shelf > 0 => {
                        let next_s = shelf - 1;
                        if next_s < self.shelf_scroll_y { self.shelf_scroll_y = next_s; }
                        self.card_scroll_x = 0;
                        self.focus = FocusZone::ShelfCard { shelf: next_s, card: 0 };
                    }
                    RemoteKey::Up if chip_count > 0 => {
                        self.focus = FocusZone::CategoryChips { index: self.selected_chip.min(chip_count - 1) };
                    }
                    RemoteKey::Down if shelf + 1 < shelf_counts.len() => {
                        let next_s = shelf + 1;
                        if next_s >= self.shelf_scroll_y + 2 { self.shelf_scroll_y = next_s - 1; }
                        self.card_scroll_x = 0;
                        self.focus = FocusZone::ShelfCard { shelf: next_s, card: 0 };
                    }
                    _ => {}
                },
                FocusZone::SearchKeyboard { row, col } => match key {
                    RemoteKey::Up if row > 0 => self.focus = FocusZone::SearchKeyboard { row: row - 1, col },
                    RemoteKey::Down if row < 4 => self.focus = FocusZone::SearchKeyboard { row: row + 1, col: col.min(if row + 1 == 4 { 2 } else { 7 }) },
                    RemoteKey::Left if col > 0 => self.focus = FocusZone::SearchKeyboard { row, col: col - 1 },
                    RemoteKey::Left | RemoteKey::Back => { self.rail_expanded = true; self.focus = FocusZone::SidebarRail { index: 0 }; }
                    RemoteKey::Right => {
                        let max_c = if row == 4 { 2 } else { 7 };
                        if col < max_c {
                            self.focus = FocusZone::SearchKeyboard { row, col: col + 1 };
                        } else if search_results > 0 {
                            self.focus = FocusZone::SearchResult { index: 0 };
                        }
                    }
                    _ => {}
                },
                FocusZone::SearchResult { index } => match key {
                    RemoteKey::Left => {
                        if index % 2 == 1 {
                            self.focus = FocusZone::SearchResult { index: index - 1 };
                        } else {
                            self.focus = FocusZone::SearchKeyboard { row: 0, col: 7 };
                        }
                    }
                    RemoteKey::Right if index + 1 < search_results && index % 2 == 0 => {
                        self.focus = FocusZone::SearchResult { index: index + 1 };
                    }
                    RemoteKey::Down if index + 2 < search_results => {
                        self.focus = FocusZone::SearchResult { index: index + 2 };
                    }
                    RemoteKey::Up if index >= 2 => {
                        self.focus = FocusZone::SearchResult { index: index - 2 };
                    }
                    RemoteKey::Back => {
                        self.focus = FocusZone::SearchKeyboard { row: 0, col: 0 };
                    }
                    _ => {}
                },
                FocusZone::PlayerSeekbar => match key {
                    RemoteKey::Down => self.focus = FocusZone::PlayerControls { button: 1 },
                    RemoteKey::Back => { self.pop_screen(); }
                    _ => {}
                },
                FocusZone::PlayerControls { button } => match key {
                    RemoteKey::Left if button > 0 => self.focus = FocusZone::PlayerControls { button: button - 1 },
                    RemoteKey::Right if button < 11 => self.focus = FocusZone::PlayerControls { button: button + 1 },
                    RemoteKey::Up => self.focus = FocusZone::PlayerSeekbar,
                    RemoteKey::Back => { self.pop_screen(); }
                    _ => {}
                },
                FocusZone::SettingsList { index } => match key {
                    RemoteKey::Up if index > 0 => self.focus = FocusZone::SettingsList { index: index - 1 },
                    RemoteKey::Down if index + 1 < settings_count => self.focus = FocusZone::SettingsList { index: index + 1 },
                    RemoteKey::Left | RemoteKey::Back => {
                        self.rail_expanded = true;
                        self.focus = FocusZone::SidebarRail { index: NavSection::ALL.len() - 1 };
                    }
                    _ => {}
                },
            }
        }
    }
}

pub mod renderer {
    use super::icon_atlas::IconKind;
    use super::theme::Rgba;

    #[derive(Debug, Clone)]
    pub enum DrawCmd {
        RoundedRect { x: f32, y: f32, w: f32, h: f32, radius: f32, fill: Rgba, stroke: Option<(f32, Rgba)> },
        GradientRect { x: f32, y: f32, w: f32, h: f32, radius: f32, top: Rgba, bottom: Rgba },
        Circle { cx: f32, cy: f32, r: f32, fill: Rgba },
        Icon { kind: IconKind, cx: f32, cy: f32, size: f32, tint: Rgba },
        Image { key: String, x: f32, y: f32, w: f32, h: f32, radius: f32 },
        Text { x: f32, y: f32, size: f32, color: Rgba, bold: bool, text: String, max_width: Option<f32> },
    }

    #[derive(Debug, Default, Clone)]
    pub struct DrawList { pub commands: Vec<DrawCmd> }

    impl DrawList {
        pub fn clear(&mut self) { self.commands.clear(); }
        pub fn rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, fill: Rgba, stroke: Option<(f32, Rgba)>) {
            self.commands.push(DrawCmd::RoundedRect { x, y, w, h, radius, fill, stroke });
        }
        pub fn gradient_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, top: Rgba, bottom: Rgba) {
            self.commands.push(DrawCmd::GradientRect { x, y, w, h, radius, top, bottom });
        }
        pub fn circle(&mut self, cx: f32, cy: f32, r: f32, fill: Rgba) {
            self.commands.push(DrawCmd::Circle { cx, cy, r, fill });
        }
        pub fn icon(&mut self, kind: IconKind, cx: f32, cy: f32, size: f32, tint: Rgba) {
            self.commands.push(DrawCmd::Icon { kind, cx, cy, size, tint });
        }
        pub fn image(&mut self, key: impl Into<String>, x: f32, y: f32, w: f32, h: f32, radius: f32) {
            self.commands.push(DrawCmd::Image { key: key.into(), x, y, w, h, radius });
        }
        pub fn text(&mut self, x: f32, y: f32, size: f32, color: Rgba, bold: bool, text: impl Into<String>) {
            self.commands.push(DrawCmd::Text { x, y, size, color, bold, text: text.into(), max_width: None });
        }
        pub fn text_clipped(&mut self, x: f32, y: f32, size: f32, color: Rgba, bold: bool, text: impl Into<String>, max_width: f32) {
            self.commands.push(DrawCmd::Text { x, y, size, color, bold, text: text.into(), max_width: Some(max_width) });
        }
    }
}

pub mod screens {
    use super::font_atlas::measure_text;
    use super::icon_atlas::IconKind;
    use super::navigation::{ActiveScreen, FocusZone, NavigationState};
    use super::renderer::DrawList;
    use super::theme::*;
    use super::*;

    pub struct WatchOverlayState<'a> {
        pub info: &'a PlaybackInfo,
        pub position_secs: f64,
        pub buffered_secs: f64,
        pub is_paused: bool,
        pub speed: f32,
        pub subtitles_enabled: bool,
        pub sponsorblock_enabled: bool,
        pub quality_label: &'a str,
        pub status_message: Option<&'a str>,
        pub active_subtitle_lines: &'a [&'a str],
        pub sponsor_segments: &'a [SponsorSegment],
        pub sponsor_toast: Option<&'a str>,
        pub sponsor_prompt: Option<&'a str>,
        pub show_osd: bool,
    }

    pub struct FrameExtra<'a> {
        pub feed_loading: bool,
        pub feed_error: Option<&'a str>,
        pub device_code: Option<&'a DeviceCodePrompt>,
        pub account_name: Option<&'a str>,
        pub backend_name: &'a str,
        pub panel_data: Option<crate::panels::PanelData<'a>>,
        pub channel: Option<&'a ChannelPage>,
        pub channel_tab: usize,
        pub is_channel_subscribed: bool,
        pub playlist: Option<&'a Playlist>,
        pub playlist_idx: usize,
        pub shorts_items: &'a [VideoItem],
        pub shorts_idx: usize,
        pub shorts_liked: bool,
        pub search_suggestions: &'a [String],
        pub search_filter: SearchFilter,
    }

    impl<'a> Default for FrameExtra<'a> {
        fn default() -> Self {
            Self {
                feed_loading: false,
                feed_error: None,
                device_code: None,
                account_name: None,
                backend_name: "",
                panel_data: None,
                channel: None,
                channel_tab: 0,
                is_channel_subscribed: false,
                playlist: None,
                playlist_idx: 0,
                shorts_items: &[],
                shorts_idx: 0,
                shorts_liked: false,
                search_suggestions: &[],
                search_filter: SearchFilter::All,
            }
        }
    }

    pub fn build_frame(
        dl: &mut DrawList,
        nav: &NavigationState,
        cfg: &AppConfig,
        feed: &FeedPage,
        search: &str,
        watch: Option<&WatchOverlayState<'_>>,
        extra: &FrameExtra<'_>,
    ) {
        dl.clear();
        match nav.screen {
            ActiveScreen::Splash => draw_splash(dl, nav.splash_progress),
            ActiveScreen::Watch => draw_watch(dl, nav, cfg, watch, extra),
            ActiveScreen::ShortsPlayer => {
                if let Some(item) = extra.shorts_items.get(extra.shorts_idx) {
                    crate::panels::draw_shorts_overlay(dl, item, extra.shorts_idx, extra.shorts_items.len(), extra.shorts_liked);
                }
            }
            ActiveScreen::Channel => {
                if let Some(ch) = extra.channel {
                    crate::panels::draw_channel_screen(dl, ch, nav, extra.channel_tab, extra.is_channel_subscribed);
                }
                draw_sidebar(dl, nav, cfg, extra);
            }
            ActiveScreen::PlaylistMix => {
                if let Some(pl) = extra.playlist {
                    crate::panels::draw_playlist_screen(dl, pl, extra.playlist_idx);
                }
                draw_sidebar(dl, nav, cfg, extra);
            }
            ActiveScreen::Browse(NavSection::Search) => {
                draw_search_screen(dl, nav, feed, search, extra);
                draw_sidebar(dl, nav, cfg, extra);
            }
            ActiveScreen::Browse(NavSection::Settings) => {
                draw_settings_screen(dl, nav, cfg, extra);
                draw_sidebar(dl, nav, cfg, extra);
            }
            _ => {
                draw_home_screen(dl, nav, cfg, feed, extra);
                draw_sidebar(dl, nav, cfg, extra);
            }
        }
    }

    fn draw_splash(dl: &mut DrawList, progress: f32) {
        let p = progress.clamp(0.0, 1.0);
        dl.rounded_rect(0.0, 0.0, LOGICAL_WIDTH, LOGICAL_HEIGHT, 0.0, BG_SPLASH, None);
        let cx = LOGICAL_WIDTH * 0.5;
        let cy = LOGICAL_HEIGHT * 0.5;
        if p < 0.35 {
            let t = p / 0.35;
            let bar_w = 540.0 * t;
            dl.rounded_rect(cx - bar_w * 0.5, cy - 4.0, bar_w, 8.0, 4.0, YT_RED, None);
            dl.circle(cx + bar_w * 0.5, cy, 12.0 * (0.5 + 0.5 * t), YT_RED);
            return;
        }
        let alpha_t = ((p - 0.35) / 0.30).clamp(0.0, 1.0);
        let alpha = (alpha_t * 255.0) as u8;
        let logo_h = 104.0 * (0.90 + 0.10 * alpha_t);
        let logo_w = logo_h * 1.4285;
        let word_w = measure_text("YouTube", 86.0, true);
        let total_w = logo_w + 22.0 + word_w;
        let start_x = cx - total_w * 0.5;

        dl.icon(IconKind::YoutubeBadge, start_x + logo_w * 0.5, cy, logo_h, [0xFF, 0xFF, 0xFF, alpha]);
        dl.text(start_x + logo_w + 20.0, cy - 44.0, 86.0, [0xFF, 0xFF, 0xFF, alpha], true, "YouTube");

        let load_w = 240.0;
        let lx = cx - load_w * 0.5;
        let ly = cy + 128.0;
        dl.rounded_rect(lx, ly, load_w, 4.0, 2.0, [0x38, 0x38, 0x38, alpha], None);
        dl.rounded_rect(lx, ly, load_w * p, 4.0, 2.0, [0xFF, 0x00, 0x00, alpha], None);
    }

    fn draw_top_brand(dl: &mut DrawList) {
        dl.icon(IconKind::YoutubeBadge, 1710.0, 56.0, 32.0, [0xFF, 0xFF, 0xFF, 0xFF]);
        dl.text(1742.0, 39.0, 31.0, TEXT_PRIMARY, true, "YouTube");
    }

    fn draw_home_screen(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, feed: &FeedPage, extra: &FrameExtra<'_>) {
        let s = strings(cfg.language);
        let left = if nav.rail_expanded { RAIL_EXPANDED_W + 32.0 } else { CONTENT_LEFT };

        let sb_focused = matches!(nav.focus, FocusZone::SearchBar);
        let sb_bg = if sb_focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
        let sb_fg = if sb_focused { TEXT_ON_LIGHT } else { TEXT_SECONDARY };
        dl.rounded_rect(left, 30.0, 620.0, 52.0, 26.0, sb_bg, if sb_focused { Some((3.0, FOCUS_RING)) } else { None });
        dl.icon(IconKind::Search, left + 30.0, 56.0, 24.0, sb_fg);
        dl.text(left + 58.0, 44.0, 22.0, sb_fg, false, s.nav_search);

        draw_top_brand(dl);

        let mut cx = left;
        for (i, chip) in feed.chips.iter().enumerate() {
            let focused = matches!(nav.focus, FocusZone::CategoryChips { index } if index == i);
            let active = i == nav.selected_chip || chip.selected;
            let tw = measure_text(&chip.title, 20.0, focused || active);
            let w = (tw + 44.0).max(86.0);
            if cx + w > LOGICAL_WIDTH - 40.0 { break; }
            let bg = if focused || active { BG_CHIP_ACTIVE } else { BG_SURFACE };
            let fg = if focused || active { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
            let stroke = if focused { Some((3.0, FOCUS_RING)) } else { None };
            dl.rounded_rect(cx, 102.0, w, 44.0, 22.0, bg, stroke);
            dl.text(cx + 22.0, 113.0, 20.0, fg, focused || active, &chip.title);
            cx += w + 14.0;
        }

        if feed.shelves.is_empty() {
            if let Some(err) = extra.feed_error {
                dl.rounded_rect(left, 220.0, 960.0, 180.0, 20.0, BG_SURFACE, Some((2.0, YT_RED)));
                dl.text(left + 36.0, 256.0, 28.0, TEXT_PRIMARY, true, "Нет подключения к YouTube");
                dl.text_clipped(left + 36.0, 304.0, 20.0, TEXT_SECONDARY, false, err, 888.0);
                dl.text(left + 36.0, 348.0, 20.0, TEXT_PRIMARY, true, "Нажмите OK для повторной загрузки");
            } else {
                dl.text(left, 178.0, 28.0, TEXT_SECONDARY, true, "Загрузка ленты YouTube...");
                for row in 0..2 {
                    let sy = 222.0 + (row as f32) * SHELF_STEP_Y;
                    for col in 0..3 {
                        let x = left + (col as f32) * (CARD_W + CARD_GAP);
                        dl.rounded_rect(x, sy, CARD_W, CARD_H, 16.0, [0x1E, 0x1E, 0x1E, 0xFF], None);
                        dl.circle(x + 20.0, sy + CARD_H + 34.0, 20.0, [0x22, 0x22, 0x22, 0xFF]);
                        dl.rounded_rect(x + 52.0, sy + CARD_H + 18.0, 340.0, 18.0, 6.0, [0x22, 0x22, 0x22, 0xFF], None);
                        dl.rounded_rect(x + 52.0, sy + CARD_H + 46.0, 210.0, 14.0, 6.0, [0x1C, 0x1C, 0x1C, 0xFF], None);
                    }
                }
            }
            return;
        }

        for (vis_idx, (si, shelf)) in feed.shelves.iter().enumerate().skip(nav.shelf_scroll_y).take(3).enumerate() {
            let sy = 178.0 + (vis_idx as f32) * SHELF_STEP_Y;
            if sy > LOGICAL_HEIGHT { break; }
            dl.text(left, sy, 28.0, TEXT_PRIMARY, true, &shelf.title);
            let scroll_c = if matches!(nav.focus, FocusZone::ShelfCard { shelf: fs, .. } if fs == si) { nav.card_scroll_x } else { 0 };
            for (vis_c, (ci, item)) in shelf.items.iter().enumerate().skip(scroll_c).take(4).enumerate() {
                let card_x = left + (vis_c as f32) * (CARD_W + CARD_GAP);
                if card_x > LOGICAL_WIDTH { break; }
                let focused = matches!(nav.focus, FocusZone::ShelfCard { shelf: fs, card: fc } if fs == si && fc == ci);
                draw_video_card(dl, item, card_x, sy + 44.0, focused, s.badge_live, s.badge_mix);
            }
        }
    }

    fn draw_video_card(dl: &mut DrawList, item: &VideoItem, x: f32, y: f32, focused: bool, live_lbl: &str, mix_lbl: &str) {
        let stroke = if focused { Some((4.0, FOCUS_RING)) } else { None };
        dl.rounded_rect(x, y, CARD_W, CARD_H, 16.0, BG_SURFACE, stroke);
        if !item.thumbnail_url.is_empty() {
            dl.image(&item.video_id, x, y, CARD_W, CARD_H, 16.0);
        } else {
            dl.gradient_rect(x, y, CARD_W, CARD_H, 16.0, [0x2C, 0x2C, 0x34, 0xFF], [0x18, 0x18, 0x1D, 0xFF]);
        }
        if focused {
            dl.rounded_rect(x, y, CARD_W, CARD_H, 16.0, [0, 0, 0, 0], Some((4.0, FOCUS_RING)));
        }
        dl.gradient_rect(x, y + CARD_H - 64.0, CARD_W, 64.0, 16.0, [0, 0, 0, 0], [0, 0, 0, 140]);

        if item.watched_progress > 0.01 {
            dl.rounded_rect(x + 8.0, y + CARD_H - 7.0, (CARD_W - 16.0) * item.watched_progress.clamp(0.0, 1.0), 4.0, 2.0, YT_RED, None);
        }

        if item.is_live {
            let bw = measure_text(live_lbl, 16.0, true) + 28.0;
            dl.rounded_rect(x + CARD_W - bw - 12.0, y + CARD_H - 38.0, bw, 26.0, 6.0, YT_LIVE_RED, None);
            dl.circle(x + CARD_W - bw - 1.0, y + CARD_H - 25.0, 4.0, TEXT_PRIMARY);
            dl.text(x + CARD_W - bw + 8.0, y + CARD_H - 33.0, 16.0, TEXT_PRIMARY, true, live_lbl);
        } else if item.is_mix {
            let bw = measure_text(mix_lbl, 16.0, true) + 20.0;
            dl.rounded_rect(x + CARD_W - bw - 12.0, y + CARD_H - 38.0, bw, 26.0, 6.0, BG_BADGE_DURATION, None);
            dl.text(x + CARD_W - bw - 2.0, y + CARD_H - 33.0, 16.0, TEXT_PRIMARY, true, mix_lbl);
        } else if let Some(ref dur) = item.duration_text {
            let bw = measure_text(dur, 16.0, true) + 18.0;
            dl.rounded_rect(x + CARD_W - bw - 12.0, y + CARD_H - 38.0, bw, 26.0, 6.0, BG_BADGE_DURATION, None);
            dl.text(x + CARD_W - bw - 3.0, y + CARD_H - 33.0, 16.0, TEXT_PRIMARY, true, dur);
        }

        let meta_y = y + CARD_H + 14.0;
        let av_cx = x + 20.0;
        let av_cy = meta_y + 22.0;
        dl.circle(av_cx, av_cy, 20.0, avatar_color(&item.channel_name));
        if let Some(ch) = item.channel_name.chars().next() {
            let s_ch = ch.to_uppercase().to_string();
            let cw = measure_text(&s_ch, 19.0, true);
            dl.text(av_cx - cw * 0.5, av_cy - 10.0, 19.0, TEXT_PRIMARY, true, s_ch);
        }

        let text_x = x + 52.0;
        let text_w = CARD_W - 54.0;
        let (line1, line2) = wrap_two_lines(&item.title, 21.0, true, text_w);
        dl.text_clipped(text_x, meta_y, 21.0, TEXT_PRIMARY, true, line1, text_w);
        let sub_y = if !line2.is_empty() {
            dl.text_clipped(text_x, meta_y + 27.0, 21.0, TEXT_PRIMARY, true, line2, text_w);
            meta_y + 56.0
        } else {
            meta_y + 30.0
        };

        if !item.channel_name.is_empty() {
            dl.text_clipped(text_x, sub_y, 17.0, TEXT_SECONDARY, false, &item.channel_name, text_w);
        }
        let mut stats = String::new();
        if let Some(ref v) = item.views_text { stats.push_str(v); }
        if let Some(ref p) = item.published_text {
            if !stats.is_empty() { stats.push_str(" • "); }
            stats.push_str(p);
        }
        if !stats.is_empty() {
            dl.text_clipped(text_x, sub_y + 22.0, 16.0, TEXT_SECONDARY, false, stats, text_w);
        }
    }

    fn draw_sidebar(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, extra: &FrameExtra<'_>) {
        let s = strings(cfg.language);
        let rw = if nav.rail_expanded { RAIL_EXPANDED_W } else { RAIL_COLLAPSED_W };
        let bg = if nav.rail_expanded { BG_RAIL_EXPANDED } else { BG_RAIL_COLLAPSED };
        dl.rounded_rect(0.0, 0.0, rw, LOGICAL_HEIGHT, 0.0, bg, None);
        if nav.rail_expanded {
            dl.gradient_rect(rw, 0.0, 36.0, LOGICAL_HEIGHT, 0.0, [0, 0, 0, 130], [0, 0, 0, 130]);
        }

        dl.icon(IconKind::User, 52.0, 56.0, 42.0, [0x4E, 0x8F, 0xDF, 0xFF]);
        if nav.rail_expanded {
            dl.text(92.0, 44.0, 22.0, TEXT_PRIMARY, true, extra.account_name.unwrap_or("Войти"));
        }

        let entries: [(NavSection, IconKind, &str, f32); 7] = [
            (NavSection::Search, IconKind::Search, s.nav_search, 146.0),
            (NavSection::Home, IconKind::Home, s.nav_home, 214.0),
            (NavSection::Shorts, IconKind::Shorts, s.nav_shorts, 304.0),
            (NavSection::Subscriptions, IconKind::Subscriptions, s.nav_subscriptions, 372.0),
            (NavSection::Music, IconKind::Music, s.nav_music, 462.0),
            (NavSection::Library, IconKind::Library, s.nav_library, 530.0),
            (NavSection::Settings, IconKind::Settings, s.nav_settings, 976.0),
        ];

        if nav.rail_expanded {
            dl.rounded_rect(24.0, 276.0, rw - 48.0, 1.5, 0.0, DIVIDER, None);
            dl.rounded_rect(24.0, 434.0, rw - 48.0, 1.5, 0.0, DIVIDER, None);
        } else {
            dl.rounded_rect(30.0, 276.0, 44.0, 1.5, 0.0, DIVIDER, None);
            dl.rounded_rect(30.0, 434.0, 44.0, 1.5, 0.0, DIVIDER, None);
        }

        for (i, &(sec, icon, label, y)) in entries.iter().enumerate() {
            let focused = matches!(nav.focus, FocusZone::SidebarRail { index } if index == i);
            let active = nav.active_section == sec;
            let pill_x = 18.0;
            let pill_w = if nav.rail_expanded { rw - 36.0 } else { 68.0 };
            if focused {
                dl.rounded_rect(pill_x, y, pill_w, 56.0, 28.0, BG_CHIP_ACTIVE, None);
            } else if active {
                dl.rounded_rect(pill_x, y, pill_w, 56.0, 28.0, BG_SURFACE, None);
            }
            let fg = if focused { TEXT_ON_LIGHT } else if active { TEXT_PRIMARY } else { TEXT_SECONDARY };
            dl.icon(icon, 52.0, y + 28.0, 28.0, fg);
            if nav.rail_expanded {
                dl.text(92.0, y + 16.0, 22.0, fg, focused || active, label);
            }
        }
    }

    fn draw_search_screen(dl: &mut DrawList, nav: &NavigationState, feed: &FeedPage, query: &str, extra: &FrameExtra<'_>) {
        let left = CONTENT_LEFT + 16.0;
        draw_top_brand(dl);

        dl.rounded_rect(left, 44.0, 1100.0, 62.0, 31.0, BG_SURFACE, None);
        dl.icon(IconKind::Search, left + 34.0, 75.0, 26.0, TEXT_SECONDARY);
        let disp = if query.is_empty() { "Поиск на YouTube..." } else { query };
        let col = if query.is_empty() { TEXT_SECONDARY } else { TEXT_PRIMARY };
        dl.text(left + 68.0, 61.0, 26.0, col, !query.is_empty(), disp);

        let rows_en: [&[&str]; 4] = [
            &["A", "B", "C", "D", "E", "F", "G", "BS"],
            &["H", "I", "J", "K", "L", "M", "N", "123"],
            &["O", "P", "Q", "R", "S", "T", "U", "RU"],
            &["V", "W", "X", "Y", "Z", "-", "'", "OK"],
        ];
        let rows_ru: [&[&str]; 4] = [
            &["А", "Б", "В", "Г", "Д", "Е", "Ё", "BS"],
            &["Ж", "З", "И", "Й", "К", "Л", "М", "123"],
            &["Н", "О", "П", "Р", "С", "Т", "У", "EN"],
            &["Ф", "Х", "Ц", "Ч", "Ш", "Щ", "Ь", "OK"],
        ];
        let rows_num: [&[&str]; 4] = [
            &["1", "2", "3", "4", "5", "6", "7", "BS"],
            &["8", "9", "0", "Ъ", "Ы", "Э", "Ю", "Я"],
            &["-", "_", ".", ",", "?", "!", ":", "RU"],
            &["#", "@", "&", "+", "/", "(", ")", "OK"],
        ];
        let rows = match nav.search_layout {
            1 => rows_en,
            2 => rows_num,
            _ => if nav.search_cyrillic { rows_ru } else { rows_en },
        };

        let kx0 = left;
        let ky0 = 156.0;
        let cell = 74.0;
        let gap = 10.0;

        for (r, row) in rows.iter().enumerate() {
            for (c, &lbl) in row.iter().enumerate() {
                let focused = matches!(nav.focus, FocusZone::SearchKeyboard { row: fr, col: fc } if fr == r && fc == c);
                let x = kx0 + (c as f32) * (cell + gap);
                let y = ky0 + (r as f32) * (cell + gap);
                let bg = if focused { BG_CHIP_ACTIVE } else if c == 7 { BG_SURFACE_ELEVATED } else { BG_SURFACE };
                let fg = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                dl.rounded_rect(x, y, cell, cell, 12.0, bg, None);
                if lbl == "BS" {
                    dl.icon(IconKind::Backspace, x + cell * 0.5, y + cell * 0.5, 28.0, fg);
                } else {
                    let tw = measure_text(lbl, 24.0, true);
                    dl.text(x + (cell - tw) * 0.5, y + 24.0, 24.0, fg, true, lbl);
                }
            }
        }

        let actions = ["ПРОБЕЛ", "ОЧИСТИТЬ", "ПОИСК"];
        let aw = 212.0;
        let ay = ky0 + 4.0 * (cell + gap) + 8.0;
        for (c, &lbl) in actions.iter().enumerate() {
            let focused = matches!(nav.focus, FocusZone::SearchKeyboard { row: 4, col: fc } if fc == c);
            let x = kx0 + (c as f32) * (aw + 14.0);
            let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE_ELEVATED };
            let fg = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
            dl.rounded_rect(x, ay, aw, 64.0, 12.0, bg, None);
            let tw = measure_text(lbl, 20.0, true);
            dl.text(x + (aw - tw) * 0.5, ay + 20.0, 20.0, fg, true, lbl);
        }

        let mut fx = left;
        let fy = ay + 84.0;
        for f in SearchFilter::ALL {
            let active = extra.search_filter == f;
            let bg = if active { BG_CHIP_ACTIVE } else { BG_SURFACE };
            let fg = if active { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
            let w = (measure_text(f.label_ru(), 18.0, true) + 34.0).max(96.0);
            dl.rounded_rect(fx, fy, w, 40.0, 20.0, bg, None);
            dl.text(fx + 17.0, fy + 10.0, 18.0, fg, active, f.label_ru());
            fx += w + 10.0;
        }
        if !extra.search_suggestions.is_empty() {
            dl.text(left, fy + 58.0, 19.0, TEXT_SECONDARY, true, "Подсказки:");
            for (si, sug) in extra.search_suggestions.iter().take(5).enumerate() {
                let sy = fy + 90.0 + si as f32 * 44.0;
                dl.rounded_rect(left, sy, 660.0, 38.0, 10.0, BG_SURFACE, None);
                dl.text_clipped(left + 16.0, sy + 9.0, 19.0, TEXT_PRIMARY, false, sug, 628.0);
            }
        }

        let rx = left + 706.0;
        dl.text(rx, 156.0, 26.0, TEXT_PRIMARY, true, "Результаты поиска");
        if let Some(shelf) = feed.shelves.first() {
            let focused_row = match nav.focus {
                FocusZone::SearchResult { index } => index / 2,
                _ => 0,
            };
            let scroll_row = focused_row.saturating_sub(1);
            let skip_items = scroll_row * 2;
            for (vis_i, item) in shelf.items.iter().skip(skip_items).take(4).enumerate() {
                let abs_i = skip_items + vis_i;
                let col_i = vis_i % 2;
                let row_i = vis_i / 2;
                let cx = rx + (col_i as f32) * 518.0;
                let cy = 204.0 + (row_i as f32) * 412.0;
                let focused = matches!(nav.focus, FocusZone::SearchResult { index } if index == abs_i);
                draw_video_card(dl, item, cx, cy, focused, "ЭФИР", "Джем");
            }
        }
    }

    fn draw_watch(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, watch: Option<&WatchOverlayState<'_>>, extra: &FrameExtra<'_>) {
        let w = match watch { Some(w) => w, None => return };
        if w.show_osd {
            dl.gradient_rect(0.0, 0.0, LOGICAL_WIDTH, 220.0, 0.0, [0, 0, 0, 215], [0, 0, 0, 0]);
            dl.gradient_rect(0.0, 740.0, LOGICAL_WIDTH, 340.0, 0.0, [0, 0, 0, 0], [0, 0, 0, 235]);
        }

        if let Some(msg) = w.status_message {
            let tw = measure_text(msg, 24.0, true);
            let bw = (tw + 72.0).clamp(320.0, 1200.0);
            let bx = (LOGICAL_WIDTH - bw) * 0.5;
            dl.rounded_rect(bx, 480.0, bw, 68.0, 16.0, BG_TOAST, Some((2.0, BG_SURFACE_ELEVATED)));
            dl.text(bx + 36.0, 502.0, 24.0, TEXT_PRIMARY, true, msg);
        }

        if w.subtitles_enabled && !w.active_subtitle_lines.is_empty() {
            let fs = (30.0 * cfg.subtitles.font_scale).clamp(22.0, 52.0);
            let alpha = (cfg.subtitles.bg_opacity * 255.0).round().clamp(0.0, 255.0) as u8;
            let base_y = if w.show_osd { 690.0 } else { 900.0 };
            let lines: Vec<&str> = w.active_subtitle_lines.iter().copied().take(3).collect();
            let line_h = fs + 14.0;
            let total_h = lines.len() as f32 * line_h + 16.0;
            let max_tw = lines.iter().map(|l| measure_text(l, fs, true)).fold(0.0f32, f32::max);
            let bw = (max_tw + 48.0).min(1560.0);
            let bx = (LOGICAL_WIDTH - bw) * 0.5;
            let by = base_y - total_h;
            dl.rounded_rect(bx, by, bw, total_h, 10.0, [0, 0, 0, alpha], None);
            for (i, line) in lines.iter().enumerate() {
                dl.text_clipped(bx + 24.0, by + 10.0 + i as f32 * line_h, fs, TEXT_PRIMARY, true, *line, bw - 48.0);
            }
        }

        if let Some(toast) = w.sponsor_toast {
            let tw = measure_text(toast, 20.0, true);
            let bw = (tw + 84.0).max(380.0);
            let bx = LOGICAL_WIDTH - bw - 56.0;
            dl.rounded_rect(bx, 48.0, bw, 60.0, 14.0, BG_TOAST, Some((2.0, [0x00, 0xD4, 0x00, 0xFF])));
            dl.icon(IconKind::Shield, bx + 34.0, 78.0, 26.0, [0x00, 0xD4, 0x00, 0xFF]);
            dl.text(bx + 60.0, 66.0, 20.0, TEXT_PRIMARY, true, toast);
        }
        if let Some(prompt) = w.sponsor_prompt {
            crate::panels::draw_sponsor_prompt(dl, prompt);
        }

        if !w.show_osd { return; }

        dl.text_clipped(72.0, 48.0, 34.0, TEXT_PRIMARY, true, &w.info.title, 1280.0);
        dl.circle(92.0, 118.0, 20.0, avatar_color(&w.info.channel_name));
        dl.text(124.0, 106.0, 22.0, TEXT_SECONDARY, false, &w.info.channel_name);

        let dur = w.info.length_secs.max(1.0);
        let time_str = format!("{} / {}", fmt_time(w.position_secs), fmt_time(dur));
        dl.text(72.0, 838.0, 22.0, TEXT_PRIMARY, true, time_str);
        if w.info.is_live {
            dl.rounded_rect(250.0, 834.0, 96.0, 30.0, 6.0, YT_LIVE_RED, None);
            dl.text(266.0, 840.0, 18.0, TEXT_PRIMARY, true, "ЭФИР");
        } else {
            let q = if w.quality_label.is_empty() { "1080p" } else { w.quality_label };
            let qw = (measure_text(q, 17.0, true) + 28.0).max(86.0);
            dl.rounded_rect(LOGICAL_WIDTH - 72.0 - qw, 834.0, qw, 30.0, 6.0, BG_SURFACE_ELEVATED, None);
            dl.text(LOGICAL_WIDTH - 72.0 - qw + 14.0, 840.0, 17.0, TEXT_PRIMARY, true, q);
        }

        let bar_x = 72.0;
        let bar_y = 882.0;
        let bar_w = LOGICAL_WIDTH - 144.0;
        let bar_focused = matches!(nav.focus, FocusZone::PlayerSeekbar);
        let bar_h = if bar_focused { 12.0 } else { 8.0 };
        dl.rounded_rect(bar_x, bar_y, bar_w, bar_h, bar_h * 0.5, SEEKBAR_TRACK, None);
        dl.rounded_rect(bar_x, bar_y, bar_w * (w.buffered_secs / dur).clamp(0.0, 1.0) as f32, bar_h, bar_h * 0.5, SEEKBAR_BUFFERED, None);
        dl.rounded_rect(bar_x, bar_y, bar_w * (w.position_secs / dur).clamp(0.0, 1.0) as f32, bar_h, bar_h * 0.5, YT_RED, None);
        for seg in w.sponsor_segments {
            let sx = bar_x + ((seg.start_secs / dur).clamp(0.0, 1.0) as f32) * bar_w;
            let sw = (((seg.end_secs - seg.start_secs) / dur).clamp(0.0, 1.0) as f32 * bar_w).max(6.0);
            dl.rounded_rect(sx, bar_y, sw, bar_h, 2.0, seg.marker_rgba(), None);
        }
        let knob_x = bar_x + bar_w * (w.position_secs / dur).clamp(0.0, 1.0) as f32;
        dl.circle(knob_x, bar_y + bar_h * 0.5, if bar_focused { 14.0 } else { 11.0 }, TEXT_PRIMARY);

        if !w.info.chapters.is_empty() {
            for ch in &w.info.chapters {
                let cx = bar_x + ((ch.start_secs / dur).clamp(0.0, 1.0) as f32) * bar_w;
                dl.rounded_rect(cx - 1.5, bar_y, 3.0, bar_h, 0.0, BG_CANVAS, None);
            }
            if let Some(active_ch) = w.info.chapters.iter().rev().find(|c| w.position_secs >= c.start_secs) {
                dl.text_clipped(250.0, 838.0, 20.0, TEXT_SECONDARY, false, format!("• {}", active_ch.title), 900.0);
            }
        }

        let pd = extra.panel_data.as_ref();
        let is_liked = pd.map(|p| p.is_liked).unwrap_or(false);
        let is_wl = pd.map(|p| p.is_watch_later).unwrap_or(false);
        let loop_lbl = pd.map(|p| p.loop_mode.label_ru()).unwrap_or("Повтор");
        let chat_lbl = if w.info.is_live { "Чат эфира" } else { "Комментарии" };

        let buttons: [(IconKind, &str); 12] = [
            (IconKind::Prev, "Назад"),
            (if w.is_paused { IconKind::Play } else { IconKind::Pause }, if w.is_paused { "Пуск" } else { "Пауза" }),
            (IconKind::Next, "Далее"),
            (IconKind::ThumbUp, if is_liked { "Нравится ✓" } else { "Нравится" }),
            (IconKind::Library, if is_wl { "В списке ✓" } else { "Позже" }),
            (IconKind::User, "Канал"),
            (IconKind::Subtitles, "Субтитры"),
            (IconKind::Settings, "Качество"),
            (IconKind::Globe, "Скорость"),
            (IconKind::Playlist, "Главы / Джем"),
            (IconKind::Subscriptions, chat_lbl),
            (IconKind::Shield, "SponsorBlock / Инфо"),
        ];
        for (i, &(icon, label)) in buttons.iter().enumerate() {
            let focused = matches!(nav.focus, FocusZone::PlayerControls { button } if button == i);
            let bx = 104.0 + (i as f32) * 108.0;
            let by = 964.0;
            let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
            let fg = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
            dl.circle(bx, by, 28.0, bg);
            dl.icon(icon, bx, by, 26.0, fg);
            let active_ind = match i {
                3 if is_liked => Some(YT_RED),
                4 if is_wl => Some(YT_RED),
                6 if w.subtitles_enabled => Some(YT_RED),
                11 if w.sponsorblock_enabled => Some([0x00, 0xD4, 0x00, 0xFF]),
                _ => None,
            };
            if let Some(ind) = active_ind {
                dl.rounded_rect(bx - 12.0, by + 20.0, 24.0, 3.0, 1.5, ind, None);
            }
            if focused {
                let tw = measure_text(label, 16.0, true);
                dl.text(bx - tw * 0.5, by + 36.0, 16.0, TEXT_PRIMARY, true, label);
            }
        }
        dl.text(1420.0, 954.0, 16.0, TEXT_SECONDARY, false, format!("▼ Похожие • {} • Инфо", loop_lbl));

        if let Some(pd) = pd {
            if pd.show_up_next {
                crate::panels::draw_up_next_shelf(dl, &w.info.related_videos, pd.up_next_idx);
            }
            if pd.panel != crate::panels::PlayerPanel::None {
                crate::panels::draw_player_panel(dl, w.info, cfg, pd);
            }
            if let Some(secs) = pd.autoplay_countdown {
                if let Some(next_v) = w.info.related_videos.first() {
                    crate::panels::draw_autoplay_countdown(dl, next_v, secs);
                }
            }
        }
    }

    fn draw_settings_screen(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, extra: &FrameExtra<'_>) {
        let left = CONTENT_LEFT + 32.0;
        draw_top_brand(dl);
        dl.text(left, 56.0, 36.0, TEXT_PRIMARY, true, "Настройки");

        let qual_desc = format!("Макс. разрешение: {}p (H.264 / Hardware NDL)", cfg.max_video_height);
        let sub_desc = if cfg.subtitles.enabled_by_default {
            format!("Включены • Язык: {}", cfg.subtitles.preferred_language.to_uppercase())
        } else {
            "Выключены (нажмите OK для включения)".into()
        };
        let lang_desc = format!("{} ({})", if cfg.language.code() == "ru" { "Русский" } else { "English" }, cfg.region_code);
        let about_desc = format!("RustTube v0.5.0 • {} • Кэш {} МБ", if extra.backend_name.is_empty() { "NDL DirectMedia v1" } else { extra.backend_name }, cfg.texture_cache_mb);
        let acc_desc = extra.account_name.map(|a| format!("Выполнен вход: {}", a)).unwrap_or_else(|| "Нажмите OK для входа через youtube.com/activate".into());

        let autoplay_desc = if cfg.autoplay_next { "Включено — переход к следующему видео через 5 сек." } else { "Выключено (нажмите OK)" };

        let items: [(&str, &str); 9] = [
            ("Аккаунт YouTube", &acc_desc),
            ("SponsorBlock", if cfg.sponsorblock.enabled { "Включён — автопропуск спонсоров, интро и аутро" } else { "Выключен (нажмите OK)" }),
            ("Блокировка рекламы", "Включена постоянно (нулевое внедрение рекламы)"),
            ("Качество видео", &qual_desc),
            ("Субтитры", &sub_desc),
            ("Язык и регион", &lang_desc),
            ("Автовоспроизведение", autoplay_desc),
            ("История и кэш", "Нажмите OK для очистки локальной истории просмотра"),
            ("О приложении / Выход", &about_desc),
        ];

        let focused_idx = match nav.focus {
            FocusZone::SettingsList { index } => index,
            _ => 0,
        };
        let scroll_off = focused_idx.saturating_sub(6);
        for (vis_i, &(title, desc)) in items.iter().skip(scroll_off).take(7).enumerate() {
            let i = scroll_off + vis_i;
            let focused = focused_idx == i && matches!(nav.focus, FocusZone::SettingsList { .. });
            let y = 148.0 + (vis_i as f32) * 108.0;
            let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
            let fg1 = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
            let fg2 = if focused { [0x33, 0x33, 0x33, 0xFF] } else { TEXT_SECONDARY };
            dl.rounded_rect(left, y, 1080.0, 88.0, 16.0, bg, None);
            dl.text(left + 28.0, y + 18.0, 24.0, fg1, true, title);
            dl.text(left + 28.0, y + 50.0, 18.0, fg2, false, desc);
        }

        if let Some(dc) = extra.device_code {
            let mx = 1280.0;
            let my = 200.0;
            dl.rounded_rect(mx, my, 540.0, 320.0, 20.0, BG_SURFACE, Some((3.0, FOCUS_RING)));
            dl.text(mx + 32.0, my + 32.0, 26.0, TEXT_PRIMARY, true, "Вход в аккаунт YouTube");
            dl.text(mx + 32.0, my + 84.0, 20.0, TEXT_SECONDARY, false, "1. Откройте на телефоне или ПК:");
            dl.text(mx + 32.0, my + 118.0, 24.0, TEXT_PRIMARY, true, &dc.verification_url);
            dl.text(mx + 32.0, my + 170.0, 20.0, TEXT_SECONDARY, false, "2. Введите код активации:");
            dl.rounded_rect(mx + 32.0, my + 208.0, 476.0, 74.0, 14.0, BG_CANVAS, None);
            dl.text(mx + 64.0, my + 226.0, 42.0, YT_RED, true, &dc.user_code);
        }
    }

    fn fmt_time(secs: f64) -> String {
        let s = secs.max(0.0) as u64;
        let h = s / 3600;
        let m = (s % 3600) / 60;
        let sec = s % 60;
        if h > 0 { format!("{}:{:02}:{:02}", h, m, sec) } else { format!("{}:{:02}", m, sec) }
    }

    fn avatar_color(name: &str) -> Rgba {
        let palette: [Rgba; 6] = [
            [0xC6, 0x28, 0x28, 0xFF], [0x15, 0x65, 0xC0, 0xFF], [0x2E, 0x7D, 0x32, 0xFF],
            [0x6A, 0x1B, 0x9A, 0xFF], [0xEF, 0x6C, 0x00, 0xFF], [0x00, 0x83, 0x8F, 0xFF],
        ];
        let hash: usize = name.bytes().fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
        palette[hash % palette.len()]
    }

    fn wrap_two_lines(text: &str, size: f32, bold: bool, max_w: f32) -> (String, String) {
        let mut l1 = String::new();
        let mut l2 = String::new();
        for word in text.split_whitespace() {
            let cand = if l1.is_empty() { word.to_string() } else { format!("{} {}", l1, word) };
            if l2.is_empty() && measure_text(&cand, size, bold) <= max_w {
                l1 = cand;
            } else {
                let cand2 = if l2.is_empty() { word.to_string() } else { format!("{} {}", l2, word) };
                if measure_text(&cand2, size, bold) <= max_w - 20.0 {
                    l2 = cand2;
                } else {
                    if !l2.ends_with("…") { l2.push('…'); }
                    break;
                }
            }
        }
        (l1, l2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_navigation_and_splash() {
        let mut nav = navigation::NavigationState::with_splash();
        assert_eq!(nav.screen, navigation::ActiveScreen::Splash);
        nav.handle_key(navigation::RemoteKey::Select, 3, &[4], 5);
        assert_eq!(nav.screen, navigation::ActiveScreen::Browse(NavSection::Home));
        nav.handle_key(navigation::RemoteKey::Left, 3, &[4], 5);
        assert!(nav.rail_expanded);
    }
}
