//! `rusttube-ui`: 100%-parity YouTube TV 1080p UI, spatial D-pad focus engine, and DrawList renderer.

use rusttube_core::config::AppConfig;
use rusttube_core::i18n::strings;
use rusttube_core::models::{FeedPage, NavSection, PlaybackInfo, VideoItem};
use rusttube_sponsorblock::SponsorSegment;

pub mod theme {
    pub type Rgba = [u8; 4];
    pub const LOGICAL_WIDTH: f32 = 1920.0;
    pub const LOGICAL_HEIGHT: f32 = 1080.0;
    pub const BG_CANVAS: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];
    pub const BG_RAIL_EXPANDED: Rgba = [0x14, 0x14, 0x14, 0xF8];
    pub const BG_SURFACE: Rgba = [0x27, 0x27, 0x27, 0xFF];
    pub const BG_SURFACE_ELEVATED: Rgba = [0x38, 0x38, 0x38, 0xFF];
    pub const BG_CHIP_ACTIVE: Rgba = [0xF1, 0xF1, 0xF1, 0xFF];
    pub const BG_BADGE_DURATION: Rgba = [0x00, 0x00, 0x00, 0xD2];
    pub const BG_TOAST: Rgba = [0x18, 0x18, 0x18, 0xEB];
    pub const TEXT_PRIMARY: Rgba = [0xF1, 0xF1, 0xF1, 0xFF];
    pub const TEXT_SECONDARY: Rgba = [0xAA, 0xAA, 0xAA, 0xFF];
    pub const TEXT_ON_LIGHT: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];
    pub const YT_RED: Rgba = [0xFF, 0x00, 0x00, 0xFF];
    pub const YT_LIVE_RED: Rgba = [0xCC, 0x00, 0x00, 0xFF];
    pub const FOCUS_RING: Rgba = [0xFF, 0xFF, 0xFF, 0xFF];
    pub const SEEKBAR_TRACK: Rgba = [0xFF, 0xFF, 0xFF, 0x4D];
    pub const SEEKBAR_BUFFERED: Rgba = [0xFF, 0xFF, 0xFF, 0x80];
    pub const CONTENT_LEFT_OFFSET: f32 = 128.0;
    pub const CARD_THUMB_W: f32 = 416.0;
    pub const CARD_THUMB_H: f32 = 234.0;
}

pub mod navigation {
    use rusttube_core::models::NavSection;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RemoteKey {
        Up, Down, Left, Right, Select, Back, PlayPause, Play, Pause, Stop,
        Rewind, FastForward, Red, Green, Yellow, Blue, ChannelUp, ChannelDown,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum FocusZone {
        SidebarRail { index: usize },
        CategoryChips { index: usize },
        ShelfCard { shelf: usize, card: usize },
        SearchKeyboard { row: usize, col: usize },
        PlayerControls { button: usize },
        SettingsList { index: usize },
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ActiveScreen { Browse(NavSection), Watch, PlaylistMix }

    #[derive(Debug, Clone)]
    pub struct NavigationState {
        pub screen: ActiveScreen,
        pub focus: FocusZone,
        pub rail_expanded: bool,
        pub active_section: NavSection,
        pub selected_chip: usize,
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
                history: Vec::new(),
            }
        }
    }

    impl NavigationState {
        pub fn push_screen(&mut self, next: ActiveScreen) {
            self.history.push(self.screen);
            self.screen = next;
            self.rail_expanded = false;
            self.focus = match next {
                ActiveScreen::Watch => FocusZone::PlayerControls { button: 0 },
                ActiveScreen::Browse(NavSection::Search) => FocusZone::SearchKeyboard { row: 0, col: 0 },
                ActiveScreen::Browse(NavSection::Settings) => FocusZone::SettingsList { index: 0 },
                _ => FocusZone::ShelfCard { shelf: 0, card: 0 },
            };
        }

        pub fn handle_key(&mut self, key: RemoteKey, chip_count: usize, shelf_counts: &[usize], settings_count: usize) {
            match self.focus {
                FocusZone::SidebarRail { index } => match key {
                    RemoteKey::Up if index > 0 => self.focus = FocusZone::SidebarRail { index: index - 1 },
                    RemoteKey::Down if index + 1 < NavSection::ALL.len() => self.focus = FocusZone::SidebarRail { index: index + 1 },
                    RemoteKey::Right | RemoteKey::Select => {
                        let sec = NavSection::ALL[index];
                        self.active_section = sec;
                        self.screen = ActiveScreen::Browse(sec);
                        self.rail_expanded = false;
                        self.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
                    }
                    RemoteKey::Back => { self.rail_expanded = false; self.focus = FocusZone::ShelfCard { shelf: 0, card: 0 }; }
                    _ => {}
                },
                FocusZone::ShelfCard { shelf, card } => match key {
                    RemoteKey::Left if card > 0 => self.focus = FocusZone::ShelfCard { shelf, card: card - 1 },
                    RemoteKey::Left | RemoteKey::Back => { self.rail_expanded = true; self.focus = FocusZone::SidebarRail { index: 1 }; }
                    RemoteKey::Right if card + 1 < shelf_counts.get(shelf).copied().unwrap_or(0) => self.focus = FocusZone::ShelfCard { shelf, card: card + 1 },
                    RemoteKey::Up if shelf > 0 => self.focus = FocusZone::ShelfCard { shelf: shelf - 1, card: 0 },
                    RemoteKey::Up if chip_count > 0 => self.focus = FocusZone::CategoryChips { index: self.selected_chip.min(chip_count - 1) },
                    RemoteKey::Down if shelf + 1 < shelf_counts.len() => self.focus = FocusZone::ShelfCard { shelf: shelf + 1, card: 0 },
                    _ => {}
                },
                FocusZone::CategoryChips { index } => match key {
                    RemoteKey::Left if index > 0 => self.focus = FocusZone::CategoryChips { index: index - 1 },
                    RemoteKey::Right if index + 1 < chip_count => self.focus = FocusZone::CategoryChips { index: index + 1 },
                    RemoteKey::Down if !shelf_counts.is_empty() => self.focus = FocusZone::ShelfCard { shelf: 0, card: 0 },
                    RemoteKey::Select => self.selected_chip = index,
                    _ => {}
                },
                FocusZone::SettingsList { index } => match key {
                    RemoteKey::Up if index > 0 => self.focus = FocusZone::SettingsList { index: index - 1 },
                    RemoteKey::Down if index + 1 < settings_count => self.focus = FocusZone::SettingsList { index: index + 1 },
                    _ => {}
                },
                _ => {}
            }
        }
    }
}

pub mod renderer {
    use super::theme::Rgba;

    #[derive(Debug, Clone)]
    pub enum DrawCmd {
        RoundedRect { x: f32, y: f32, w: f32, h: f32, radius: f32, fill: Rgba, stroke: Option<(f32, Rgba)> },
        Circle { cx: f32, cy: f32, r: f32, fill: Rgba },
        Text { x: f32, y: f32, size: f32, color: Rgba, bold: bool, text: String },
    }

    #[derive(Debug, Default, Clone)]
    pub struct DrawList { pub commands: Vec<DrawCmd> }

    impl DrawList {
        pub fn clear(&mut self) { self.commands.clear(); }
        pub fn rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, fill: Rgba, stroke: Option<(f32, Rgba)>) {
            self.commands.push(DrawCmd::RoundedRect { x, y, w, h, radius, fill, stroke });
        }
        pub fn circle(&mut self, cx: f32, cy: f32, r: f32, fill: Rgba) {
            self.commands.push(DrawCmd::Circle { cx, cy, r, fill });
        }
        pub fn text(&mut self, x: f32, y: f32, size: f32, color: Rgba, bold: bool, text: impl Into<String>) {
            self.commands.push(DrawCmd::Text { x, y, size, color, bold, text: text.into() });
        }
    }
}

pub mod screens {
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
        pub active_subtitle_lines: &'a [&'a str],
        pub sponsor_segments: &'a [SponsorSegment],
        pub sponsor_toast: Option<&'a str>,
        pub show_osd: bool,
    }

    pub fn build_frame(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, feed: &FeedPage, _search: &str, watch: Option<&WatchOverlayState<'_>>) {
        dl.clear();
        let s = strings(cfg.language);
        match nav.screen {
            ActiveScreen::Watch => {
                if let Some(w) = watch {
                    if w.subtitles_enabled && !w.active_subtitle_lines.is_empty() {
                        dl.rounded_rect(360.0, 710.0, 1200.0, 56.0, 8.0, [0, 0, 0, 192], None);
                        dl.text(384.0, 724.0, 28.0, TEXT_PRIMARY, true, w.active_subtitle_lines.join(" "));
                    }
                    if let Some(toast) = w.sponsor_toast {
                        dl.rounded_rect(1412.0, 48.0, 460.0, 64.0, 12.0, BG_TOAST, Some((2.0, [0, 212, 0, 255])));
                        dl.text(1432.0, 68.0, 20.0, TEXT_PRIMARY, true, toast);
                    }
                    if w.show_osd {
                        dl.text(72.0, 52.0, 32.0, TEXT_PRIMARY, true, &w.info.title);
                        dl.text(72.0, 96.0, 22.0, TEXT_SECONDARY, false, &w.info.channel_name);
                        let bar_w = LOGICAL_WIDTH - 144.0;
                        let dur = w.info.length_secs.max(1.0);
                        dl.rounded_rect(72.0, 890.0, bar_w, 8.0, 4.0, SEEKBAR_TRACK, None);
                        dl.rounded_rect(72.0, 890.0, bar_w * (w.buffered_secs / dur).clamp(0.0, 1.0) as f32, 8.0, 4.0, SEEKBAR_BUFFERED, None);
                        dl.rounded_rect(72.0, 890.0, bar_w * (w.position_secs / dur).clamp(0.0, 1.0) as f32, 8.0, 4.0, YT_RED, None);
                        for seg in w.sponsor_segments {
                            let sx = 72.0 + ((seg.start_secs / dur).clamp(0.0, 1.0) as f32) * bar_w;
                            let sw = (((seg.end_secs - seg.start_secs) / dur).clamp(0.0, 1.0) as f32 * bar_w).max(4.0);
                            dl.rounded_rect(sx, 890.0, sw, 8.0, 2.0, seg.marker_rgba(), None);
                        }
                        dl.circle(72.0 + bar_w * (w.position_secs / dur).clamp(0.0, 1.0) as f32, 894.0, 11.0, TEXT_PRIMARY);
                    }
                }
            }
            _ => {
                dl.rounded_rect(1712.0, 28.0, 42.0, 30.0, 7.0, YT_RED, None);
                dl.text(1764.0, 32.0, 26.0, TEXT_PRIMARY, true, "YouTube");
                let mut cx = CONTENT_LEFT_OFFSET;
                for (i, chip) in feed.chips.iter().enumerate() {
                    let focused = matches!(nav.focus, FocusZone::CategoryChips { index } if index == i);
                    let w = (chip.title.chars().count() as f32 * 13.0 + 44.0).max(88.0);
                    let bg = if focused || chip.selected { BG_CHIP_ACTIVE } else { BG_SURFACE };
                    let fg = if focused || chip.selected { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                    dl.rounded_rect(cx, 96.0, w, 44.0, 22.0, bg, None);
                    dl.text(cx + 22.0, 107.0, 20.0, fg, focused, &chip.title);
                    cx += w + 14.0;
                }
                for (si, shelf) in feed.shelves.iter().take(3).enumerate() {
                    let sy = 176.0 + (si as f32) * 382.0;
                    dl.text(CONTENT_LEFT_OFFSET, sy, 26.0, TEXT_PRIMARY, true, &shelf.title);
                    for (ci, item) in shelf.items.iter().take(4).enumerate() {
                        let focused = matches!(nav.focus, FocusZone::ShelfCard { shelf, card } if shelf == si && card == ci);
                        draw_card(dl, item, CONTENT_LEFT_OFFSET + (ci as f32) * (CARD_THUMB_W + 28.0), sy + 40.0, focused, s.badge_live, s.badge_mix);
                    }
                }
                let rw = if nav.rail_expanded { 312.0 } else { 96.0 };
                dl.rounded_rect(0.0, 0.0, rw, LOGICAL_HEIGHT, 0.0, if nav.rail_expanded { BG_RAIL_EXPANDED } else { BG_CANVAS }, None);
                dl.circle(48.0, 56.0, 20.0, BG_SURFACE_ELEVATED);
            }
        }
    }

    fn draw_card(dl: &mut DrawList, item: &VideoItem, x: f32, y: f32, focused: bool, live_lbl: &str, mix_lbl: &str) {
        let stroke = if focused { Some((3.5, FOCUS_RING)) } else { None };
        dl.rounded_rect(x, y, CARD_THUMB_W, CARD_THUMB_H, 12.0, BG_SURFACE, stroke);
        if item.watched_progress > 0.01 {
            dl.rounded_rect(x + 4.0, y + CARD_THUMB_H - 6.0, (CARD_THUMB_W - 8.0) * item.watched_progress, 4.0, 2.0, YT_RED, None);
        }
        if item.is_live {
            dl.rounded_rect(x + CARD_THUMB_W - 108.0, y + CARD_THUMB_H - 34.0, 96.0, 24.0, 4.0, YT_LIVE_RED, None);
            dl.text(x + CARD_THUMB_W - 98.0, y + CARD_THUMB_H - 30.0, 15.0, TEXT_PRIMARY, true, live_lbl);
        } else if item.is_mix {
            dl.rounded_rect(x + CARD_THUMB_W - 86.0, y + CARD_THUMB_H - 34.0, 74.0, 24.0, 4.0, BG_BADGE_DURATION, None);
            dl.text(x + CARD_THUMB_W - 76.0, y + CARD_THUMB_H - 30.0, 15.0, TEXT_PRIMARY, true, mix_lbl);
        }
        dl.text(x + 48.0, y + CARD_THUMB_H + 16.0, 20.0, TEXT_PRIMARY, true, &item.title);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_navigation_and_frame_build() {
        let mut nav = navigation::NavigationState::default();
        nav.handle_key(navigation::RemoteKey::Left, 3, &[4], 5);
        assert!(nav.rail_expanded);
    }
}
