//! `rusttube-ui`: Pixel-accurate 1080p YouTube for TV UI (1:1 parity with official YouTube TV),
//! Account Picker («Кто смотрит?»), collapsed & expanded 10-item sidebar, large 16:9 shelves,
//! animated splash screen, SVG-rasterized icon atlas, Roboto font atlas, spatial D-pad focus engine,
//! TV search keyboard + selectable results, transparent video-plane Watch OSD,
//! OAuth2 activation modal, and Settings.

pub mod font_atlas;
pub mod icon_atlas;
pub mod panels;
pub mod software;

pub mod qr {
    pub fn encode(data: &[u8]) -> Option<(usize, Vec<bool>)> {
        let (ver, data_cw, ecc_cw) = if data.len() <= 17 {
            (1usize, 19usize, 7usize)
        } else if data.len() <= 32 {
            (2, 34, 10)
        } else if data.len() <= 53 {
            (3, 55, 15)
        } else if data.len() <= 78 {
            (4, 80, 20)
        } else {
            return None;
        };

        let mut bits: Vec<bool> = Vec::with_capacity(data_cw * 8);
        let push_bits = |bits: &mut Vec<bool>, val: usize, len: usize| {
            let mut i = len;
            while i > 0 {
                i -= 1;
                bits.push(((val >> i) & 1) != 0);
            }
        };
        push_bits(&mut bits, 0b0100, 4);
        push_bits(&mut bits, data.len(), 8);
        for &b in data {
            push_bits(&mut bits, b as usize, 8);
        }
        let max_bits = data_cw * 8;
        let term = (max_bits - bits.len()).min(4);
        for _ in 0..term {
            bits.push(false);
        }
        while bits.len() % 8 != 0 {
            bits.push(false);
        }

        let mut codewords: Vec<u8> = Vec::with_capacity(data_cw + ecc_cw);
        for chunk in bits.chunks(8) {
            let mut byte = 0u8;
            for (i, &bit) in chunk.iter().enumerate() {
                if bit {
                    byte |= 1 << (7 - i);
                }
            }
            codewords.push(byte);
        }
        let pads = [0xECu8, 0x11u8];
        let mut pad_i = 0;
        while codewords.len() < data_cw {
            codewords.push(pads[pad_i & 1]);
            pad_i += 1;
        }

        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut x: u16 = 1;
        for i in 0..255 {
            exp[i] = x as u8;
            exp[i + 255] = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if (x & 0x100) != 0 {
                x ^= 0x11D;
            }
        }
        let gf_mul = |a: u8, b: u8| -> u8 {
            if a == 0 || b == 0 {
                0
            } else {
                exp[log[a as usize] as usize + log[b as usize] as usize]
            }
        };

        let mut gen = vec![1u8];
        for i in 0..ecc_cw {
            let mut next = vec![0u8; gen.len() + 1];
            let factor = exp[i];
            for j in 0..gen.len() {
                next[j] ^= gen[j];
                next[j + 1] ^= gf_mul(gen[j], factor);
            }
            gen = next;
        }

        let mut rem = vec![0u8; ecc_cw];
        for &b in &codewords {
            let factor = b ^ rem[0];
            for j in 0..(ecc_cw - 1) {
                rem[j] = rem[j + 1] ^ gf_mul(gen[j + 1], factor);
            }
            rem[ecc_cw - 1] = gf_mul(gen[ecc_cw], factor);
        }
        codewords.extend_from_slice(&rem);

        let n = 4 * ver + 17;
        let mut modules = vec![false; n * n];
        let mut is_func = vec![false; n * n];

        let set_func = |modules: &mut [bool], is_func: &mut [bool], r: isize, c: isize, val: bool| {
            if r >= 0 && (r as usize) < n && c >= 0 && (c as usize) < n {
                let idx = (r as usize) * n + (c as usize);
                modules[idx] = val;
                is_func[idx] = true;
            }
        };

        for &(fr, fc) in &[(0isize, 0isize), (0, (n - 7) as isize), ((n - 7) as isize, 0)] {
            for dr in -1isize..=7 {
                for dc in -1isize..=7 {
                    let val = if dr < 0 || dr > 6 || dc < 0 || dc > 6 {
                        false
                    } else {
                        let d = (dr - 3).abs().max((dc - 3).abs());
                        d != 2
                    };
                    set_func(&mut modules, &mut is_func, fr + dr, fc + dc, val);
                }
            }
        }

        if ver >= 2 {
            let ac = (n - 7) as isize;
            for dr in -2isize..=2 {
                for dc in -2isize..=2 {
                    let d = dr.abs().max(dc.abs());
                    set_func(&mut modules, &mut is_func, ac + dr, ac + dc, d != 1);
                }
            }
        }

        for i in 8..(n - 8) {
            let val = i % 2 == 0;
            set_func(&mut modules, &mut is_func, 6, i as isize, val);
            set_func(&mut modules, &mut is_func, i as isize, 6, val);
        }

        set_func(&mut modules, &mut is_func, (4 * ver + 9) as isize, 8, true);

        for i in 0..=8 {
            if i != 6 {
                set_func(&mut modules, &mut is_func, 8, i as isize, false);
                set_func(&mut modules, &mut is_func, i as isize, 8, false);
            }
        }
        for i in (n - 8)..n {
            set_func(&mut modules, &mut is_func, 8, i as isize, false);
        }
        for i in (n - 7)..n {
            set_func(&mut modules, &mut is_func, i as isize, 8, false);
        }

        let total_bits = codewords.len() * 8;
        let mut bit_idx = 0usize;
        let mut col = (n - 1) as isize;
        let mut up = true;
        while col > 0 {
            if col == 6 {
                col -= 1;
            }
            for i in 0..n {
                let r = if up { n - 1 - i } else { i };
                for dc in 0..2isize {
                    let c = (col - dc) as usize;
                    let idx = r * n + c;
                    if !is_func[idx] {
                        let bit = if bit_idx < total_bits {
                            ((codewords[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1) != 0
                        } else {
                            false
                        };
                        bit_idx += 1;
                        modules[idx] = bit;
                    }
                }
            }
            col -= 2;
            up = !up;
        }

        for r in 0..n {
            for c in 0..n {
                let idx = r * n + c;
                if !is_func[idx] && (r + c) % 2 == 0 {
                    modules[idx] = !modules[idx];
                }
            }
        }

        let fmt: u16 = 0x77C4;
        for i in 0..15 {
            let bit = ((fmt >> i) & 1) != 0;
            if i < 6 {
                modules[i * n + 8] = bit;
            } else if i < 8 {
                modules[(i + 1) * n + 8] = bit;
            } else {
                modules[(n - 15 + i) * n + 8] = bit;
            }
            if i < 8 {
                modules[8 * n + (n - 1 - i)] = bit;
            } else if i < 9 {
                modules[8 * n + 7] = bit;
            } else {
                modules[8 * n + (14 - i)] = bit;
            }
        }

        Some((n, modules))
    }
}

use rusttube_core::config::AppConfig;
use rusttube_core::i18n::strings;
use rusttube_core::models::{
    AuthTokens, ChannelPage, DeviceCodePrompt, FeedPage, NavSection, PlaybackInfo, Playlist,
    SearchFilter, VideoItem,
};
use rusttube_sponsorblock::SponsorSegment;

#[derive(Debug, Clone)]
pub struct DevModeModalInfo {
    pub local_url: String,
    pub status_text: String,
    pub is_web_remote: bool,
}

#[derive(Debug, Clone)]
pub struct LoungeModalInfo {
    pub formatted_code: String,
    pub status_text: String,
}

pub mod theme {
    pub type Rgba = [u8; 4];
    pub const LOGICAL_WIDTH: f32 = 1920.0;
    pub const LOGICAL_HEIGHT: f32 = 1080.0;

    pub const BG_TRANSPARENT: Rgba = [0x00, 0x00, 0x00, 0x00];
    pub const BG_SPLASH: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];
    pub const BG_CANVAS: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];
    pub const BG_RAIL_COLLAPSED: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];
    pub const BG_RAIL_EXPANDED: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];
    pub const BG_SURFACE: Rgba = [0x27, 0x27, 0x27, 0xFF];
    pub const BG_SURFACE_ELEVATED: Rgba = [0x33, 0x33, 0x33, 0xFF];
    pub const BG_CHIP_ACTIVE: Rgba = [0xF1, 0xF1, 0xF1, 0xFF];
    pub const BG_BADGE_DURATION: Rgba = [0x00, 0x00, 0x00, 0xDC];
    pub const BG_TOAST: Rgba = [0x18, 0x18, 0x18, 0xF5];
    pub const DIVIDER: Rgba = [0x28, 0x28, 0x28, 0xFF];

    pub const TEXT_PRIMARY: Rgba = [0xF1, 0xF1, 0xF1, 0xFF];
    pub const TEXT_SECONDARY: Rgba = [0xAA, 0xAA, 0xAA, 0xFF];
    pub const TEXT_MUTED: Rgba = [0x8E, 0x8E, 0x8E, 0xFF];
    pub const TEXT_ON_LIGHT: Rgba = [0x0F, 0x0F, 0x0F, 0xFF];

    pub const YT_RED: Rgba = [0xFF, 0x00, 0x00, 0xFF];
    pub const YT_LIVE_RED: Rgba = [0xCC, 0x00, 0x00, 0xFF];
    pub const FOCUS_RING: Rgba = [0xFF, 0xFF, 0xFF, 0xFF];

    pub const SEEKBAR_TRACK: Rgba = [0xFF, 0xFF, 0xFF, 0x4D];
    pub const SEEKBAR_BUFFERED: Rgba = [0xFF, 0xFF, 0xFF, 0x80];

    pub const RAIL_COLLAPSED_W: f32 = 108.0;
    pub const RAIL_EXPANDED_W: f32 = 368.0;
    pub const CONTENT_LEFT: f32 = 124.0;
    pub const CARD_W: f32 = 544.0;
    pub const CARD_H: f32 = 306.0;
    pub const CARD_GAP: f32 = 32.0;
    pub const SHELF_STEP_Y: f32 = 500.0;
}

/// Safely joins optional view count and publish date with a single `" • "` separator,
/// stripping empty or separator-only segments so `"• •"`, `"••"`, or trailing `"•"` never appear.
pub fn format_video_stats(views: Option<&str>, published: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for raw in [views, published].into_iter().flatten() {
        for piece in raw.split(['•', '·', '∙']) {
            let clean = piece.trim();
            if !clean.is_empty() && parts.last().map(|p| p.as_str()) != Some(clean) {
                parts.push(clean.to_string());
            }
        }
    }
    parts.join(" • ")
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
        /// index 0 = Account Profile; index 1..=9 = NavSection::ALL[index - 1]
        SidebarRail { index: usize },
        CategoryChips { index: usize },
        ShelfCard { shelf: usize, card: usize },
        SearchKeyboard { row: usize, col: usize },
        SearchFilter { index: usize },
        SearchSuggestion { index: usize },
        SearchResult { index: usize },
        PlayerSeekbar,
        PlayerControls { button: usize },
        SettingsList { index: usize },
        AccountPickerAvatar { index: usize },
        AccountPickerGear { index: usize },
        AccountPickerGuest,
        ShortsRail { index: usize },
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ActiveScreen {
        Splash,
        AccountPicker,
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
        pub shelf_scrolls_x: Vec<usize>,
        pub last_shelf_focus: (usize, usize),
        pub search_cyrillic: bool,
        pub search_layout: u8,
        pub splash_progress: f32,
        pub history: Vec<ActiveScreen>, pub settings_tab: usize,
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
                shelf_scrolls_x: Vec::new(),
                last_shelf_focus: (0, 0),
                search_cyrillic: true,
                search_layout: 0,
                splash_progress: 1.0,
                history: Vec::new(), settings_tab: 0,
            }
        }
    }

    pub const SEARCH_KB_COLS: usize = 8;
    pub const SEARCH_KB_KEY_ROWS: usize = 5;
    pub const SEARCH_KB_ACTION_ROW: usize = 5;
    pub const SEARCH_KB_ACTION_COLS: usize = 3;

    pub fn search_key_rows(layout: u8, cyrillic: bool) -> [[&'static str; SEARCH_KB_COLS]; SEARCH_KB_KEY_ROWS] {
        let rows_en: [[&'static str; SEARCH_KB_COLS]; SEARCH_KB_KEY_ROWS] = [
            ["A", "B", "C", "D", "E", "F", "G", "BS"],
            ["H", "I", "J", "K", "L", "M", "N", "123"],
            ["O", "P", "Q", "R", "S", "T", "U", "RU"],
            ["V", "W", "X", "Y", "Z", "-", "'", "OK"],
            ["0", "1", "2", "3", "4", "5", "6", "."],
        ];
        let rows_ru: [[&'static str; SEARCH_KB_COLS]; SEARCH_KB_KEY_ROWS] = [
            ["А", "Б", "В", "Г", "Д", "Е", "Ё", "BS"],
            ["Ж", "З", "И", "Й", "К", "Л", "М", "123"],
            ["Н", "О", "П", "Р", "С", "Т", "У", "EN"],
            ["Ф", "Х", "Ц", "Ч", "Ш", "Щ", "Ъ", "OK"],
            ["Ы", "Ь", "Э", "Ю", "Я", "-", ".", ","],
        ];
        let rows_num: [[&'static str; SEARCH_KB_COLS]; SEARCH_KB_KEY_ROWS] = [
            ["1", "2", "3", "4", "5", "6", "7", "BS"],
            ["8", "9", "0", "-", "_", ".", ",", "EN"],
            ["?", "!", ":", ";", "'", "\"", "/", "RU"],
            ["#", "@", "&", "+", "=", "(", ")", "OK"],
            ["*", "%", "$", "€", "[", "]", "<", ">"],
        ];
        match layout {
            1 => rows_en,
            2 => rows_num,
            _ => if cyrillic { rows_ru } else { rows_en },
        }
    }

    pub fn sidebar_index_for(sec: NavSection) -> usize {
        1 + NavSection::ALL.iter().position(|&s| s == sec).unwrap_or(1)
    }

    impl NavigationState {
        pub fn with_splash() -> Self {
            Self { screen: ActiveScreen::Splash, splash_progress: 0.0, ..Self::default() }
        }

        pub fn open_account_picker(&mut self, account_count: usize) {
            self.screen = ActiveScreen::AccountPicker;
            self.rail_expanded = false;
            self.focus = FocusZone::AccountPickerAvatar {
                index: if account_count > 0 { 0 } else { 0 },
            };
        }

        pub fn shelf_scroll_x(&self, shelf: usize) -> usize {
            self.shelf_scrolls_x.get(shelf).copied().unwrap_or(0)
        }

        fn set_shelf_scroll_x(&mut self, shelf: usize, val: usize) {
            if self.shelf_scrolls_x.len() <= shelf {
                self.shelf_scrolls_x.resize(shelf + 1, 0);
            }
            self.shelf_scrolls_x[shelf] = val;
            self.card_scroll_x = val;
        }

        pub fn reset_feed_scroll(&mut self) {
            self.shelf_scroll_y = 0;
            self.card_scroll_x = 0;
            self.shelf_scrolls_x.clear();
            self.last_shelf_focus = (0, 0);
        }

        fn sync_vertical_scroll(&mut self, shelf: usize) {
            if shelf < self.shelf_scroll_y {
                self.shelf_scroll_y = shelf;
            } else if shelf >= self.shelf_scroll_y + 2 {
                self.shelf_scroll_y = shelf - 1;
            }
        }

        fn restore_shelf_focus(&mut self, shelf_counts: &[usize]) -> FocusZone {
            if shelf_counts.is_empty() {
                self.shelf_scroll_y = 0;
                self.card_scroll_x = 0;
                return FocusZone::ShelfCard { shelf: 0, card: 0 };
            }
            let (saved_s, saved_c) = self.last_shelf_focus;
            let s = saved_s.min(shelf_counts.len() - 1);
            let len = shelf_counts[s];
            let c = if len > 0 { saved_c.min(len - 1) } else { 0 };
            let mut scroll = self.shelf_scroll_x(s);
            if c < scroll {
                scroll = c;
            } else if c >= scroll + 3 {
                scroll = c - 2;
            }
            self.set_shelf_scroll_x(s, scroll);
            self.sync_vertical_scroll(s);
            self.last_shelf_focus = (s, c);
            FocusZone::ShelfCard { shelf: s, card: c }
        }

        pub fn push_screen(&mut self, next: ActiveScreen) {
            if let FocusZone::ShelfCard { shelf, card } = self.focus {
                self.last_shelf_focus = (shelf, card);
            }
            if self.screen != ActiveScreen::Splash { self.history.push(self.screen); }
            self.screen = next;
            self.rail_expanded = false;
            if matches!(next, ActiveScreen::Channel | ActiveScreen::Browse(_)) {
                self.reset_feed_scroll();
            }
            self.focus = match next {
                ActiveScreen::Splash => FocusZone::ShelfCard { shelf: 0, card: 0 },
                ActiveScreen::AccountPicker => FocusZone::AccountPickerAvatar { index: 0 },
                ActiveScreen::Watch => FocusZone::PlayerControls { button: 4 },
                ActiveScreen::Browse(NavSection::Search) => FocusZone::SearchKeyboard { row: 0, col: 0 },
                ActiveScreen::Browse(NavSection::Settings) => FocusZone::SettingsList { index: 0 },
                _ => FocusZone::ShelfCard { shelf: 0, card: 0 },
            };
        }

        pub fn pop_screen(&mut self) -> bool {
            if let Some(prev) = self.history.pop() {
                self.screen = prev;
                self.focus = match prev {
                    ActiveScreen::AccountPicker => FocusZone::AccountPickerAvatar { index: 0 },
                    ActiveScreen::Browse(NavSection::Search) => FocusZone::SearchKeyboard { row: 0, col: 0 },
                    ActiveScreen::Browse(NavSection::Settings) => FocusZone::SettingsList { index: 0 },
                    _ => {
                        let (s, c) = self.last_shelf_focus;
                        self.card_scroll_x = self.shelf_scroll_x(s);
                        self.sync_vertical_scroll(s);
                        FocusZone::ShelfCard { shelf: s, card: c }
                    }
                };
                true
            } else {
                false
            }
        }

        pub fn handle_account_picker_key(&mut self, key: RemoteKey, account_count: usize) {
            // Row items: 0..account_count are saved accounts, account_count is "Добавить аккаунт"
            let max_row_idx = account_count;
            match self.focus {
                FocusZone::AccountPickerAvatar { index } => match key {
                    RemoteKey::Left if index > 0 => {
                        self.focus = FocusZone::AccountPickerAvatar { index: index - 1 };
                    }
                    RemoteKey::Right if index < max_row_idx => {
                        self.focus = FocusZone::AccountPickerAvatar { index: index + 1 };
                    }
                    RemoteKey::Down => {
                        if index < account_count {
                            self.focus = FocusZone::AccountPickerGear { index };
                        } else {
                            self.focus = FocusZone::AccountPickerGuest;
                        }
                    }
                    _ => {}
                },
                FocusZone::AccountPickerGear { index } => match key {
                    RemoteKey::Up => {
                        self.focus = FocusZone::AccountPickerAvatar { index };
                    }
                    RemoteKey::Down => {
                        self.focus = FocusZone::AccountPickerGuest;
                    }
                    RemoteKey::Left if index > 0 => {
                        self.focus = FocusZone::AccountPickerAvatar { index: index - 1 };
                    }
                    RemoteKey::Right if index < max_row_idx => {
                        self.focus = FocusZone::AccountPickerAvatar { index: index + 1 };
                    }
                    _ => {}
                },
                FocusZone::AccountPickerGuest => match key {
                    RemoteKey::Up => {
                        self.focus = FocusZone::AccountPickerAvatar { index: 0 };
                    }
                    _ => {}
                },
                _ => {
                    self.focus = FocusZone::AccountPickerAvatar { index: 0 };
                }
            }
        }

        pub fn handle_key(&mut self, key: RemoteKey, chip_count: usize, shelf_counts: &[usize], _settings_count: usize) {
            if self.screen == ActiveScreen::Splash {
                self.splash_progress = 1.0;
                self.screen = ActiveScreen::Browse(NavSection::Home);
                return;
            }
            let sidebar_total = 1 + NavSection::ALL.len(); // 0 = Account, 1..=9 = NavSection
            let search_results = shelf_counts.first().copied().unwrap_or(0);
            match self.focus {
                FocusZone::SidebarRail { index } => match key {
                    RemoteKey::Up if index > 0 => {
                        self.focus = FocusZone::SidebarRail { index: index - 1 };
                    }
                    RemoteKey::Down if index + 1 < sidebar_total => {
                        self.focus = FocusZone::SidebarRail { index: index + 1 };
                    }
                    RemoteKey::Select => {
                        if index == 0 {
                            self.rail_expanded = false;
                            self.screen = ActiveScreen::AccountPicker;
                            self.focus = FocusZone::AccountPickerAvatar { index: 0 };
                        } else if let Some(&sec) = NavSection::ALL.get(index - 1) {
                            self.active_section = sec;
                            self.screen = ActiveScreen::Browse(sec);
                            self.rail_expanded = false;
                            self.reset_feed_scroll();
                            self.focus = match sec {
                                NavSection::Search => FocusZone::SearchKeyboard { row: 0, col: 0 },
                                NavSection::Settings => FocusZone::SettingsList { index: 0 },
                                _ => FocusZone::ShelfCard { shelf: 0, card: 0 },
                            };
                        }
                    }
                    RemoteKey::Right | RemoteKey::Back => {
                        self.rail_expanded = false;
                        self.focus = match self.screen {
                            ActiveScreen::Browse(NavSection::Search) => FocusZone::SearchKeyboard { row: 0, col: 0 },
                            ActiveScreen::Browse(NavSection::Settings) => FocusZone::SettingsList { index: 0 },
                            _ => self.restore_shelf_focus(shelf_counts),
                        };
                    }
                    _ => {}
                },
                FocusZone::CategoryChips { index } => match key {
                    RemoteKey::Left if index > 0 => self.focus = FocusZone::CategoryChips { index: index - 1 },
                    RemoteKey::Left | RemoteKey::Back => {
                        self.rail_expanded = true;
                        self.focus = FocusZone::SidebarRail { index: sidebar_index_for(self.active_section) };
                    }
                    RemoteKey::Right if index + 1 < chip_count => self.focus = FocusZone::CategoryChips { index: index + 1 },
                    RemoteKey::Up => {}
                    RemoteKey::Down if !shelf_counts.is_empty() => {
                        let s0_scroll = self.shelf_scroll_x(0);
                        let s0_len = shelf_counts.first().copied().unwrap_or(0);
                        let c = if s0_len > 0 { s0_scroll.min(s0_len - 1) } else { 0 };
                        self.shelf_scroll_y = 0;
                        self.set_shelf_scroll_x(0, c.min(s0_scroll));
                        self.last_shelf_focus = (0, c);
                        self.focus = FocusZone::ShelfCard { shelf: 0, card: c };
                    }
                    RemoteKey::Select => self.selected_chip = index,
                    _ => {}
                },
                FocusZone::ShelfCard { shelf: _, card } if self.screen == ActiveScreen::Browse(NavSection::Shorts) => {
                    let total = shelf_counts.first().copied().unwrap_or(0);
                    let cols = 5usize;
                    match key {
                        RemoteKey::Left if card % cols > 0 => {
                            let next_c = card - 1;
                            self.last_shelf_focus = (0, next_c);
                            self.focus = FocusZone::ShelfCard { shelf: 0, card: next_c };
                        }
                        RemoteKey::Left | RemoteKey::Back => {
                            self.last_shelf_focus = (0, card);
                            self.rail_expanded = true;
                            self.focus = FocusZone::SidebarRail { index: sidebar_index_for(self.active_section) };
                        }
                        RemoteKey::Right if card + 1 < total => {
                            let next_c = card + 1;
                            let row = next_c / cols;
                            if row >= self.shelf_scroll_y + 2 {
                                self.shelf_scroll_y = row - 1;
                            }
                            self.last_shelf_focus = (0, next_c);
                            self.focus = FocusZone::ShelfCard { shelf: 0, card: next_c };
                        }
                        RemoteKey::Up if card >= cols => {
                            let next_c = card - cols;
                            let row = next_c / cols;
                            if row < self.shelf_scroll_y {
                                self.shelf_scroll_y = row;
                            }
                            self.last_shelf_focus = (0, next_c);
                            self.focus = FocusZone::ShelfCard { shelf: 0, card: next_c };
                        }
                        RemoteKey::Down if total > 0 && ((card / cols) + 1) * cols < total => {
                            let next_c = (card + cols).min(total - 1);
                            let row = next_c / cols;
                            if row >= self.shelf_scroll_y + 2 {
                                self.shelf_scroll_y = row - 1;
                            }
                            self.last_shelf_focus = (0, next_c);
                            self.focus = FocusZone::ShelfCard { shelf: 0, card: next_c };
                        }
                        _ => {}
                    }
                }
                FocusZone::ShelfCard { shelf, card } => match key {
                    RemoteKey::Left if card > 0 => {
                        let next_c = card - 1;
                        let mut scroll = self.shelf_scroll_x(shelf);
                        if next_c < scroll {
                            scroll = next_c;
                        }
                        self.set_shelf_scroll_x(shelf, scroll);
                        self.last_shelf_focus = (shelf, next_c);
                        self.focus = FocusZone::ShelfCard { shelf, card: next_c };
                    }
                    RemoteKey::Left | RemoteKey::Back => {
                        self.last_shelf_focus = (shelf, card);
                        self.rail_expanded = true;
                        self.focus = FocusZone::SidebarRail { index: sidebar_index_for(self.active_section) };
                    }
                    RemoteKey::Right if card + 1 < shelf_counts.get(shelf).copied().unwrap_or(0) => {
                        let next_c = card + 1;
                        let mut scroll = self.shelf_scroll_x(shelf);
                        if next_c >= scroll + 3 {
                            scroll = next_c - 2;
                        }
                        self.set_shelf_scroll_x(shelf, scroll);
                        self.last_shelf_focus = (shelf, next_c);
                        self.focus = FocusZone::ShelfCard { shelf, card: next_c };
                    }
                    RemoteKey::Up if shelf > 0 => {
                        let cur_scroll = self.shelf_scroll_x(shelf);
                        let visual_slot = card.saturating_sub(cur_scroll);
                        let next_s = shelf - 1;
                        let next_len = shelf_counts.get(next_s).copied().unwrap_or(0);
                        let mut next_scroll = self.shelf_scroll_x(next_s);
                        let new_card = if next_len > 0 {
                            next_scroll = next_scroll.min(next_len - 1);
                            (next_scroll + visual_slot).min(next_len - 1)
                        } else {
                            next_scroll = 0;
                            0
                        };
                        if new_card < next_scroll {
                            next_scroll = new_card;
                        } else if new_card >= next_scroll + 3 {
                            next_scroll = new_card - 2;
                        }
                        self.set_shelf_scroll_x(next_s, next_scroll);
                        self.sync_vertical_scroll(next_s);
                        self.last_shelf_focus = (next_s, new_card);
                        self.focus = FocusZone::ShelfCard { shelf: next_s, card: new_card };
                    }
                    RemoteKey::Up if chip_count > 0 => {
                        self.last_shelf_focus = (shelf, card);
                        self.focus = FocusZone::CategoryChips { index: self.selected_chip.min(chip_count - 1) };
                    }
                    RemoteKey::Up => {
                        // Official YouTube TV has no top SearchBar on Home/Browse
                        self.last_shelf_focus = (shelf, card);
                    }
                    RemoteKey::Down if shelf + 1 < shelf_counts.len() => {
                        let cur_scroll = self.shelf_scroll_x(shelf);
                        let visual_slot = card.saturating_sub(cur_scroll);
                        let next_s = shelf + 1;
                        let next_len = shelf_counts.get(next_s).copied().unwrap_or(0);
                        let mut next_scroll = self.shelf_scroll_x(next_s);
                        let new_card = if next_len > 0 {
                            next_scroll = next_scroll.min(next_len - 1);
                            (next_scroll + visual_slot).min(next_len - 1)
                        } else {
                            next_scroll = 0;
                            0
                        };
                        if new_card < next_scroll {
                            next_scroll = new_card;
                        } else if new_card >= next_scroll + 3 {
                            next_scroll = new_card - 2;
                        }
                        self.set_shelf_scroll_x(next_s, next_scroll);
                        self.sync_vertical_scroll(next_s);
                        self.last_shelf_focus = (next_s, new_card);
                        self.focus = FocusZone::ShelfCard { shelf: next_s, card: new_card };
                    }
                    _ => {}
                },
                FocusZone::SearchKeyboard { row, col } => match key {
                    RemoteKey::Up if row > 0 => self.focus = FocusZone::SearchKeyboard { row: row - 1, col },
                    RemoteKey::Down if row < SEARCH_KB_ACTION_ROW => {
                        self.focus = FocusZone::SearchKeyboard {
                            row: row + 1,
                            col: col.min(if row + 1 == SEARCH_KB_ACTION_ROW { SEARCH_KB_ACTION_COLS - 1 } else { SEARCH_KB_COLS - 1 }),
                        };
                    }
                    RemoteKey::Down => {
                        self.focus = FocusZone::SearchFilter { index: col.min(rusttube_core::models::SearchFilter::ALL.len() - 1) };
                    }
                    RemoteKey::Left if col > 0 => self.focus = FocusZone::SearchKeyboard { row, col: col - 1 },
                    RemoteKey::Left | RemoteKey::Back => {
                        self.rail_expanded = true;
                        self.focus = FocusZone::SidebarRail { index: sidebar_index_for(NavSection::Search) };
                    }
                    RemoteKey::Right => {
                        let max_c = if row == SEARCH_KB_ACTION_ROW { SEARCH_KB_ACTION_COLS - 1 } else { SEARCH_KB_COLS - 1 };
                        if col < max_c {
                            self.focus = FocusZone::SearchKeyboard { row, col: col + 1 };
                        } else if search_results > 0 {
                            self.focus = FocusZone::SearchResult { index: 0 };
                        }
                    }
                    _ => {}
                },
                FocusZone::SearchFilter { index } => match key {
                    RemoteKey::Left if index > 0 => self.focus = FocusZone::SearchFilter { index: index - 1 },
                    RemoteKey::Left => {
                        self.rail_expanded = true;
                        self.focus = FocusZone::SidebarRail { index: sidebar_index_for(NavSection::Search) };
                    }
                    RemoteKey::Right if index + 1 < rusttube_core::models::SearchFilter::ALL.len() => {
                        self.focus = FocusZone::SearchFilter { index: index + 1 };
                    }
                    RemoteKey::Right if search_results > 0 => {
                        self.focus = FocusZone::SearchResult { index: 0 };
                    }
                    RemoteKey::Up => {
                        self.focus = FocusZone::SearchKeyboard { row: SEARCH_KB_ACTION_ROW, col: index.min(SEARCH_KB_ACTION_COLS - 1) };
                    }
                    RemoteKey::Down if chip_count > 0 => {
                        self.focus = FocusZone::SearchSuggestion { index: 0 };
                    }
                    RemoteKey::Back => {
                        self.focus = FocusZone::SearchKeyboard { row: 0, col: 0 };
                    }
                    _ => {}
                },
                FocusZone::SearchSuggestion { index } => match key {
                    RemoteKey::Up if index > 0 => self.focus = FocusZone::SearchSuggestion { index: index - 1 },
                    RemoteKey::Up => self.focus = FocusZone::SearchFilter { index: 0 },
                    RemoteKey::Down if index + 1 < chip_count => {
                        self.focus = FocusZone::SearchSuggestion { index: index + 1 };
                    }
                    RemoteKey::Left => {
                        self.rail_expanded = true;
                        self.focus = FocusZone::SidebarRail { index: sidebar_index_for(NavSection::Search) };
                    }
                    RemoteKey::Right if search_results > 0 => {
                        self.focus = FocusZone::SearchResult { index: 0 };
                    }
                    RemoteKey::Back => {
                        self.focus = FocusZone::SearchKeyboard { row: 0, col: 0 };
                    }
                    _ => {}
                },
                FocusZone::SearchResult { index } => match key {
                    RemoteKey::Left => {
                        if index % 3 > 0 {
                            self.focus = FocusZone::SearchResult { index: index - 1 };
                        } else {
                            self.focus = FocusZone::SearchKeyboard { row: 0, col: 7 };
                        }
                    }
                    RemoteKey::Right if index + 1 < search_results && index % 3 < 2 => {
                        self.focus = FocusZone::SearchResult { index: index + 1 };
                    }
                    RemoteKey::Down if index + 3 < search_results => {
                        self.focus = FocusZone::SearchResult { index: index + 3 };
                    }
                    RemoteKey::Up if index >= 3 => {
                        self.focus = FocusZone::SearchResult { index: index - 3 };
                    }
                    RemoteKey::Back => {
                        self.focus = FocusZone::SearchKeyboard { row: 0, col: 0 };
                    }
                    _ => {}
                },
                FocusZone::PlayerSeekbar => match key {
                    RemoteKey::Down => self.focus = FocusZone::PlayerControls { button: 4 },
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
                FocusZone::SettingsList { index } => {
                    let max_rows = match self.settings_tab {
                        1 => 5,
                        2 => 3 + crate::panels::SB_CATS.len(),
                        _ => 19,
                    };
                    match key {
                    RemoteKey::Up if index > 0 => self.focus = FocusZone::SettingsList { index: index - 1 },
                    RemoteKey::Down if index + 1 < max_rows => self.focus = FocusZone::SettingsList { index: index + 1 },
                    RemoteKey::Right if self.settings_tab < 2 => {
                        self.settings_tab += 1;
                        let new_max = if self.settings_tab == 1 { 5 } else { 3 + crate::panels::SB_CATS.len() };
                        self.focus = FocusZone::SettingsList { index: index.min(new_max - 1) };
                    }
                    RemoteKey::Left if self.settings_tab > 0 => {
                        self.settings_tab -= 1;
                        let new_max = if self.settings_tab == 1 { 5 } else { 19 };
                        self.focus = FocusZone::SettingsList { index: index.min(new_max - 1) };
                    }
                    RemoteKey::Left | RemoteKey::Back => {
                        self.rail_expanded = true;
                        self.focus = FocusZone::SidebarRail { index: sidebar_index_for(NavSection::Settings) };
                    }
                    _ => {} }
                },
                FocusZone::AccountPickerAvatar { .. }
                | FocusZone::AccountPickerGear { .. }
                | FocusZone::AccountPickerGuest
                | FocusZone::ShortsRail { .. } => {}
            }
        }
    }
}

pub mod animation {
    use crate::navigation::{ActiveScreen, FocusZone, NavigationState};
    use crate::theme::{RAIL_COLLAPSED_W, RAIL_EXPANDED_W};

    #[inline]
    pub fn exp_damp(current: f32, target: f32, speed: f32, dt: f32) -> f32 {
        let t = 1.0 - (-speed * dt.clamp(0.0, 0.1)).exp();
        current + (target - current) * t
    }

    #[inline]
    pub fn ease_out_cubic(t: f32) -> f32 {
        let u = 1.0 - t.clamp(0.0, 1.0);
        1.0 - u * u * u
    }

    #[inline]
    pub fn ease_out_back(t: f32) -> f32 {
        let x = t.clamp(0.0, 1.0);
        let c1 = 1.70158_f32;
        let c3 = c1 + 1.0;
        1.0 + c3 * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2)
    }

    #[derive(Debug, Clone)]
    pub struct UiAnimState {
        pub sidebar_w: f32,
        pub shelf_scroll_y: f32,
        pub card_scroll_x: f32,
        pub focus_pop: f32,
        pub watch_osd_alpha: f32,
        pub seekbar_focus: f32,
        pub up_next_lift: f32,
        pub up_next_scroll_x: f32,
        pub up_next_focus_pop: f32,
        pub panel_slide: f32,
        pub panel_focus_pop: f32,
        pub sb_prompt_alpha: f32,
        pub sb_prompt_progress: f32,
        pub sub_slide_y: f32,
        target_up_next_scroll: f32,
        last_up_next_idx: usize,
        last_panel_idx: usize,
        has_sb_prompt: bool,
        last_sub_hash: u64,
        last_shelf: Option<usize>,
        last_focus: Option<FocusZone>,
        last_screen: Option<ActiveScreen>,
    }

    impl Default for UiAnimState {
        fn default() -> Self {
            Self {
                sidebar_w: RAIL_COLLAPSED_W,
                shelf_scroll_y: 0.0,
                card_scroll_x: 0.0,
                focus_pop: 1.0,
                watch_osd_alpha: 1.0,
                seekbar_focus: 0.0,
                up_next_lift: 0.0,
                up_next_scroll_x: 0.0,
                up_next_focus_pop: 1.0,
                panel_slide: 0.0,
                panel_focus_pop: 1.0,
                sb_prompt_alpha: 0.0,
                sb_prompt_progress: 1.0,
                sub_slide_y: 0.0,
                target_up_next_scroll: 0.0,
                last_up_next_idx: 0,
                last_panel_idx: 0,
                has_sb_prompt: false,
                last_sub_hash: 0,
                last_shelf: None,
                last_focus: None,
                last_screen: None,
            }
        }
    }

    impl UiAnimState {
        pub fn notify_subtitle_hash(&mut self, hash: u64) {
            if hash != self.last_sub_hash {
                self.last_sub_hash = hash;
                if hash != 0 {
                    self.sub_slide_y = 8.0;
                }
            }
        }

        pub fn notify_watch_ui(
            &mut self,
            show_up_next: bool,
            up_next_idx: usize,
            up_next_len: usize,
            panel_idx: usize,
            has_sb_prompt: bool,
            sb_prompt_progress: f32,
        ) {
            self.target_up_next_scroll = if !show_up_next || up_next_len <= 4 {
                0.0
            } else {
                up_next_idx.saturating_sub(1).min(up_next_len.saturating_sub(4)) as f32
            };
            if up_next_idx != self.last_up_next_idx {
                self.last_up_next_idx = up_next_idx;
                self.up_next_focus_pop = 0.0;
            }
            if panel_idx != self.last_panel_idx {
                self.last_panel_idx = panel_idx;
                self.panel_focus_pop = 0.0;
            }
            self.has_sb_prompt = has_sb_prompt;
            self.sb_prompt_progress = sb_prompt_progress.clamp(0.0, 1.0);
        }

        pub fn step(&mut self, dt: f32, nav: &NavigationState, show_osd: bool, show_up_next: bool, has_panel: bool) { self.step_with_config(dt, nav, show_osd, show_up_next, has_panel, &rusttube_core::config::AppConfig::default()); } pub fn step_with_config(&mut self, dt: f32, nav: &NavigationState, watch_show_osd: bool, show_up_next: bool, has_panel: bool, cfg: &rusttube_core::config::AppConfig) {
            if self.last_screen != Some(nav.screen) {
                self.last_screen = Some(nav.screen);
                self.shelf_scroll_y = nav.shelf_scroll_y as f32;
                self.card_scroll_x = nav.card_scroll_x as f32;
                self.focus_pop = 0.0;
            }
            if self.last_focus != Some(nav.focus) {
                self.last_focus = Some(nav.focus);
                self.focus_pop = 0.0;
            }
            let cur_shelf = match nav.focus {
                FocusZone::ShelfCard { shelf, .. } => Some(shelf),
                _ => None,
            };
            if cur_shelf != self.last_shelf {
                self.last_shelf = cur_shelf;
                self.card_scroll_x = nav.card_scroll_x as f32;
            }
            let target_rail = if nav.rail_expanded { RAIL_EXPANDED_W } else { RAIL_COLLAPSED_W };
            self.sidebar_w = exp_damp(self.sidebar_w, target_rail, 16.0, dt);
            self.shelf_scroll_y = exp_damp(self.shelf_scroll_y, nav.shelf_scroll_y as f32, 13.0, dt);
            self.card_scroll_x = exp_damp(self.card_scroll_x, nav.card_scroll_x as f32, 14.0, dt);
            self.focus_pop = exp_damp(self.focus_pop, 1.0, 18.0, dt);
            self.watch_osd_alpha = exp_damp(self.watch_osd_alpha, if watch_show_osd { 1.0 } else { 0.0 }, 20.0, dt); if (self.watch_osd_alpha - if watch_show_osd { 1.0 } else { 0.0 }).abs() < 0.03 { self.watch_osd_alpha = if watch_show_osd { 1.0 } else { 0.0 }; }
            self.seekbar_focus = exp_damp(self.seekbar_focus, if matches!(nav.focus, FocusZone::PlayerSeekbar) { 1.0 } else { 0.0 }, 18.0, dt);
            self.up_next_lift = exp_damp(self.up_next_lift, if show_up_next { 1.0 } else { 0.0 }, 14.0, dt);
            self.up_next_scroll_x = exp_damp(self.up_next_scroll_x, self.target_up_next_scroll, 14.0, dt);
            self.up_next_focus_pop = exp_damp(self.up_next_focus_pop, 1.0, 18.0, dt);
            self.panel_slide = exp_damp(self.panel_slide, if has_panel { 1.0 } else { 0.0 }, 16.0, dt);
            self.panel_focus_pop = exp_damp(self.panel_focus_pop, 1.0, 18.0, dt);
            let target_sb = if self.has_sb_prompt { 1.0 } else { 0.0 };
            self.sb_prompt_alpha = exp_damp(self.sb_prompt_alpha, target_sb, 16.0, dt);
            if (self.sb_prompt_alpha - target_sb).abs() < 0.02 { self.sb_prompt_alpha = target_sb; }
            self.sub_slide_y = exp_damp(self.sub_slide_y, 0.0, 34.0, dt);
            if self.sub_slide_y.abs() < 0.5 { self.sub_slide_y = 0.0; }
            let target_osd = if watch_show_osd { 1.0 } else { 0.0 };
            if !(cfg.anim_ui && cfg.anim_player_osd) {
                self.watch_osd_alpha = target_osd;
                self.sb_prompt_alpha = target_sb;
            }
            if !(cfg.anim_ui && cfg.anim_subtitles) {
                self.sub_slide_y = 0.0;
            }
            if !(cfg.anim_ui && cfg.anim_panels) {
                self.panel_slide = if has_panel { 1.0 } else { 0.0 };
                self.up_next_lift = if show_up_next { 1.0 } else { 0.0 };
            }
            if !(cfg.anim_ui && cfg.anim_focus) {
                self.sidebar_w = target_rail;
                self.shelf_scroll_y = nav.shelf_scroll_y as f32;
                self.card_scroll_x = nav.card_scroll_x as f32;
                self.focus_pop = 1.0;
                self.up_next_scroll_x = self.target_up_next_scroll;
                self.up_next_focus_pop = 1.0;
                self.panel_focus_pop = 1.0;
                self.seekbar_focus = if matches!(nav.focus, FocusZone::PlayerSeekbar) { 1.0 } else { 0.0 };
            }
        }

        pub fn is_settled(&self, nav: &NavigationState, show_osd: bool, show_up_next: bool, has_panel: bool) -> bool {
            let target_rail = if nav.rail_expanded { RAIL_EXPANDED_W } else { RAIL_COLLAPSED_W };
            let target_sb = if self.has_sb_prompt { 1.0 } else { 0.0 };
            (self.sidebar_w - target_rail).abs() < 0.35
                && (self.shelf_scroll_y - nav.shelf_scroll_y as f32).abs() < 0.004
                && (self.card_scroll_x - nav.card_scroll_x as f32).abs() < 0.004
                && (self.focus_pop - 1.0).abs() < 0.01
                && (self.watch_osd_alpha - if show_osd { 1.0 } else { 0.0 }).abs() < 0.03
                && (self.seekbar_focus - if matches!(nav.focus, FocusZone::PlayerSeekbar) { 1.0 } else { 0.0 }).abs() < 0.01
                && (self.up_next_lift - if show_up_next { 1.0 } else { 0.0 }).abs() < 0.01
                && (self.up_next_scroll_x - self.target_up_next_scroll).abs() < 0.004
                && (self.up_next_focus_pop - 1.0).abs() < 0.01
                && (self.panel_slide - if has_panel { 1.0 } else { 0.0 }).abs() < 0.01
                && (self.panel_focus_pop - 1.0).abs() < 0.01
                && (self.sb_prompt_alpha - target_sb).abs() < 0.02
                && !self.has_sb_prompt
                && self.sub_slide_y.abs() < 0.5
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
        pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: Rgba) { self.rounded_rect(x, y, w, h, 0.0, fill, None); }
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
        pub seek_preview_secs: Option<f64>,
    }

    pub struct FrameExtra<'a> {
        pub feed_loading: bool,
        pub feed_error: Option<&'a str>,
        pub device_code: Option<&'a DeviceCodePrompt>,
        pub account_name: Option<&'a str>,
        pub active_account_idx: Option<usize>,
        pub accounts: &'a [AuthTokens],
        pub toast_message: Option<&'a str>,
        pub backend_name: &'a str,
        pub panel_data: Option<crate::panels::PanelData<'a>>,
        pub channel: Option<&'a ChannelPage>,
        pub channel_tab: usize,
        pub is_channel_subscribed: bool,
        pub playlist: Option<&'a Playlist>,
        pub playlist_idx: usize,
        pub playlist_action_focus: Option<usize>,
        pub shorts_items: &'a [VideoItem],
        pub shorts_idx: usize,
        pub shorts_liked: bool,
        pub shorts_disliked: bool,
        pub shorts_subtitles_on: bool,
        pub shorts_pos_secs: f64,
        pub shorts_len_secs: f64,
        pub search_suggestions: &'a [String],
        pub search_filter: SearchFilter,
        pub anim: Option<&'a crate::animation::UiAnimState>,
        pub devmode_modal: Option<&'a DevModeModalInfo>,
        pub lounge_modal: Option<&'a LoungeModalInfo>,
        pub storyboard_preview_key: Option<&'a str>,
        pub ryd_dislikes_text: Option<&'a str>,
        pub audio_only: bool,
        pub context_menu: Option<&'a crate::panels::ContextMenuState>,
    }

    impl<'a> Default for FrameExtra<'a> {
        fn default() -> Self {
            Self {
                feed_loading: false,
                feed_error: None,
                device_code: None,
                account_name: None,
                active_account_idx: None,
                accounts: &[],
                toast_message: None,
                backend_name: "",
                panel_data: None,
                channel: None,
                channel_tab: 0,
                is_channel_subscribed: false,
                playlist: None,
                playlist_idx: 0,
                playlist_action_focus: None,
                shorts_items: &[],
                shorts_idx: 0,
                shorts_liked: false,
                shorts_disliked: false,
                shorts_subtitles_on: false,
                shorts_pos_secs: 0.0,
                shorts_len_secs: 60.0,
                search_suggestions: &[],
                search_filter: SearchFilter::All,
                anim: None,
                devmode_modal: None,
                lounge_modal: None,
                storyboard_preview_key: None,
                ryd_dislikes_text: None,
                audio_only: false,
                context_menu: None,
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
            ActiveScreen::AccountPicker => draw_account_picker(dl, nav, cfg, extra),
            ActiveScreen::Watch => draw_watch(dl, nav, cfg, watch, extra),
            ActiveScreen::ShortsPlayer => {
                if let Some(item) = extra.shorts_items.get(extra.shorts_idx) {
                    let focused_rail = match nav.focus {
                        FocusZone::ShortsRail { index } => Some(index),
                        _ => None,
                    };
                    let comments_open = extra
                        .panel_data
                        .as_ref()
                        .map(|p| matches!(p.panel, crate::panels::PlayerPanel::Comments))
                        .unwrap_or(false);
                    crate::panels::draw_shorts_overlay(
                        dl,
                        item,
                        extra.shorts_idx,
                        extra.shorts_items.len(),
                        extra.shorts_liked,
                        extra.shorts_disliked,
                        extra.shorts_subtitles_on,
                        comments_open,
                        extra.shorts_pos_secs,
                        extra.shorts_len_secs,
                        focused_rail,
                    );
                    if let Some(ref pd) = extra.panel_data {
                        if pd.panel != crate::panels::PlayerPanel::None {
                            let slide = extra.anim.map(|a| a.panel_slide).unwrap_or(1.0);
                            let pop = extra.anim.map(|a| a.panel_focus_pop).unwrap_or(1.0);
                            if let Some(w) = watch {
                                crate::panels::draw_player_panel(dl, w.info, cfg, pd, slide, pop);
                            } else {
                                let stub = PlaybackInfo {
                                    video_id: item.video_id.clone(),
                                    title: item.title.clone(),
                                    channel_name: item.channel_name.clone(),
                                    channel_id: item.channel_id.clone(),
                                    channel_avatar_url: item.channel_avatar_url.clone(),
                                    description: String::new(),
                                    length_secs: extra.shorts_len_secs.max(1.0),
                                    view_count: None,
                                    like_count_text: None,
                                    publish_date: None,
                                    is_live: false,
                                    live_info: None,
                                    video_streams: Vec::new(),
                                    audio_streams: Vec::new(),
                                    captions: Vec::new(),
                                    chapters: Vec::new(),
                                    related_videos: Vec::new(),
                                    mix_playlist_id: None,
                                    comments_continuation: None,
                                    stream_user_agent: String::new(),
                                    stream_profile: String::new(),
                                    playback_url: None,
                                    watchtime_url: None,
                                    tracking_cpn: String::new(),
                                    storyboard: None,
            is_liked: None,
            is_disliked: None,
            is_subscribed: None,
                                };
                                crate::panels::draw_player_panel(dl, &stub, cfg, pd, slide, pop);
                            }
                        }
                    }
                }
            }
            ActiveScreen::Channel => {
                if let Some(ch) = extra.channel {
                    let pop = extra.anim.map(|a| a.focus_pop).unwrap_or(1.0);
                    crate::panels::draw_channel_screen(dl, ch, nav, extra.channel_tab, extra.is_channel_subscribed, pop);
                }
                draw_sidebar(dl, nav, cfg, extra);
                if extra.context_menu.is_none() && extra.toast_message.is_none() {
                    let hint = "Меню / Жёлтая — действия с видео";
                    let hw = measure_text(hint, 16.0, false);
                    dl.text(LOGICAL_WIDTH - 48.0 - hw, 1046.0, 16.0, TEXT_MUTED, false, hint);
                }
            }
            ActiveScreen::PlaylistMix => {
                if let Some(pl) = extra.playlist {
                    let pop = extra.anim.map(|a| a.focus_pop).unwrap_or(1.0);
                    crate::panels::draw_playlist_screen(dl, pl, extra.playlist_idx, extra.playlist_action_focus, pop);
                }
                draw_sidebar(dl, nav, cfg, extra);
            }
            ActiveScreen::Browse(NavSection::Search) => {
                draw_search_screen(dl, nav, feed, search, extra);
                draw_sidebar(dl, nav, cfg, extra);
            }
            ActiveScreen::Browse(NavSection::Shorts) => {
                draw_shorts_browse_screen(dl, nav, feed, extra);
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

        if let Some(cm) = extra.context_menu {
            let pop = extra.anim.map(|a| a.focus_pop).unwrap_or(1.0);
            crate::panels::draw_context_menu(dl, cm, pop);
        }

        // Global non-watch toast notification (OAuth errors, account switch, etc.)
        if !matches!(nav.screen, ActiveScreen::Watch | ActiveScreen::Splash) {
            if let Some(msg) = extra.toast_message {
                let tw = measure_text(msg, 20.0, true);
                let bw = (tw + 64.0).clamp(280.0, 1100.0);
                let bx = (LOGICAL_WIDTH - bw) * 0.5;
                dl.rounded_rect(bx, 984.0, bw, 56.0, 28.0, BG_TOAST, Some((1.5, BG_SURFACE_ELEVATED)));
                dl.text_clipped(bx + 32.0, 1002.0, 20.0, TEXT_PRIMARY, true, msg, bw - 64.0);
            }
        }
    }

    fn draw_splash(dl: &mut DrawList, progress: f32) {
        use crate::animation::{ease_out_back, ease_out_cubic};
        let p = progress.clamp(0.0, 1.0);
        let cx = LOGICAL_WIDTH * 0.5;
        let cy = LOGICAL_HEIGHT * 0.5;

        let final_logo_h = 112.0_f32;
        let final_logo_w = final_logo_h * 1.4285;
        let word_size = 96.0_f32;
        let word_w = measure_text("YouTube", word_size, true);
        let gap = 22.0_f32;
        let total_w = final_logo_w + gap + word_w;
        let final_badge_cx = cx - total_w * 0.5 + final_logo_w * 0.5;
        let final_word_x = cx - total_w * 0.5 + final_logo_w + gap;

        let exit_alpha = if p > 0.88 { 1.0 - ease_out_cubic((p - 0.88) / 0.12) } else { 1.0 };

        if p < 0.28 {
            let t = p / 0.28;
            let scale = 0.52 + 0.48 * ease_out_back(t);
            let alpha = (ease_out_cubic((t * 1.6).min(1.0)) * 255.0) as u8;
            dl.icon(IconKind::YoutubeBadge, cx, cy, final_logo_h * scale, [0xFF, 0xFF, 0xFF, alpha]);
            return;
        }

        let slide_t = ease_out_cubic(((p - 0.28) / 0.34).clamp(0.0, 1.0));
        let badge_cx = cx + (final_badge_cx - cx) * slide_t;
        let badge_alpha = (exit_alpha * 255.0).round().clamp(0.0, 255.0) as u8;

        let word_t = ease_out_cubic(((p - 0.34) / 0.28).clamp(0.0, 1.0));
        let word_alpha = (word_t * exit_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        let word_x = final_word_x - (1.0 - word_t) * 44.0;

        if word_alpha > 4 {
            dl.text(word_x, cy - word_size * 0.50, word_size, [0xFF, 0xFF, 0xFF, word_alpha], true, "YouTube");
        }
        dl.icon(IconKind::YoutubeBadge, badge_cx, cy, final_logo_h, [0xFF, 0xFF, 0xFF, badge_alpha]);
    }

    /// 1:1 Official YouTube TV Account Picker («Кто смотрит?»).
    fn draw_account_picker(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, extra: &FrameExtra<'_>) {
        let is_ru = cfg.language.code() == "ru";
        dl.rounded_rect(0.0, 0.0, LOGICAL_WIDTH, LOGICAL_HEIGHT, 0.0, [0x0A, 0x0A, 0x0A, 0xFF], None);
        
        // Soft layered magenta/pink ambient wave glow in bottom-left corner (official YouTube TV art)
        dl.circle(140.0, 1080.0, 520.0, [0x4A, 0x10, 0x38, 0x45]);
        dl.circle(90.0, 1060.0, 390.0, [0x7E, 0x1A, 0x58, 0x62]);
        dl.circle(320.0, 1040.0, 260.0, [0xB4, 0x34, 0x82, 0x7A]);
        dl.circle(180.0, 960.0, 240.0, [0xD9, 0x5B, 0xA8, 0x88]);
        dl.circle(60.0, 920.0, 210.0, [0xEC, 0x82, 0xC0, 0x92]);
        dl.circle(260.0, 1070.0, 190.0, [0xF2, 0x9B, 0xCC, 0x78]);

        // Top center YouTube logo
        let logo_h = 40.0;
        let logo_w = logo_h * 1.4285;
        let word_w = measure_text("YouTube", 36.0, true);
        let total_logo_w = logo_w + 10.0 + word_w;
        let logo_x = (LOGICAL_WIDTH - total_logo_w) * 0.5;
        dl.icon(IconKind::YoutubeBadge, logo_x + logo_w * 0.5, 92.0, logo_h, [0xFF, 0xFF, 0xFF, 0xFF]);
        dl.text(logo_x + logo_w + 10.0, 74.0, 36.0, TEXT_PRIMARY, true, "YouTube");

        // Center horizontal row of circular profile avatars + "Добавить аккаунт"
        let acc_count = extra.accounts.len();
        let total_items = acc_count + 1;
        let radius = 108.0;
        let step = 286.0;
        let row_w = (total_items.saturating_sub(1) as f32) * step;
        let start_cx = (LOGICAL_WIDTH - row_w) * 0.5;
        let cy = 468.0;

        for i in 0..total_items {
            let cx = start_cx + (i as f32) * step;
            let focused = matches!(nav.focus, FocusZone::AccountPickerAvatar { index } if index == i);
            let gear_focused = matches!(nav.focus, FocusZone::AccountPickerGear { index } if index == i);

            if focused {
                // Crisp pure-white outer focus ring with subtle 4px dark gap
                dl.circle(cx, cy, radius + 9.0, FOCUS_RING);
                dl.circle(cx, cy, radius + 4.0, BG_CANVAS);
            }

            if i < acc_count {
                let acc = &extra.accounts[i];
                let name = acc.account_name.as_deref().unwrap_or("Аккаунт Google");
                let col = account_avatar_color(i, name);
                dl.circle(cx, cy, radius, col);

                let initial = name.chars().next().unwrap_or('G').to_uppercase().to_string();
                let iw = measure_text(&initial, 92.0, false);
                dl.text(cx - iw * 0.5, cy - 48.0, 92.0, TEXT_PRIMARY, false, initial);
                if acc.account_avatar_url.is_some() {
                    dl.image(format!("acc:{}", i), cx - radius, cy - radius, radius * 2.0, radius * 2.0, radius);
                }

                // Name below avatar
                let nw = measure_text(name, 24.0, focused).min(248.0);
                dl.text_clipped(cx - nw * 0.5, cy + radius + 28.0, 24.0, if focused { TEXT_PRIMARY } else { TEXT_SECONDARY }, focused, name, 248.0);

                // @handle below name
                if let Some(ref handle) = acc.account_handle {
                    let hw = measure_text(handle, 17.0, false).min(248.0);
                    dl.text_clipped(cx - hw * 0.5, cy + radius + 62.0, 17.0, TEXT_SECONDARY, false, handle, 248.0);
                }

                // Small circular settings gear button under focused account (or when gear itself is focused)
                if focused || gear_focused {
                    let gy = cy + radius + 126.0;
                    let g_bg = if gear_focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
                    let g_fg = if gear_focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                    if gear_focused {
                        dl.circle(cx, gy, 30.0, FOCUS_RING);
                    }
                    dl.circle(cx, gy, 26.0, g_bg);
                    dl.icon(IconKind::Settings, cx, gy, 24.0, g_fg);
                    if gear_focused {
                        let hint = if is_ru { "Нажмите OK, чтобы удалить аккаунт" } else { "Press OK to remove account" };
                        let hw = measure_text(hint, 17.0, false);
                        dl.text(cx - hw * 0.5, gy + 38.0, 17.0, TEXT_SECONDARY, false, hint);
                    }
                }
            } else {
                // "Добавить аккаунт" circle with centered '+' SVG icon
                dl.circle(cx, cy, radius, if focused { BG_CHIP_ACTIVE } else { BG_SURFACE });
                dl.icon(IconKind::Plus, cx, cy, 78.0, if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY });

                let add_lbl = if is_ru { "Добавить аккаунт" } else { "Add account" };
                let aw = measure_text(add_lbl, 23.0, focused).min(256.0);
                dl.text_clipped(cx - aw * 0.5, cy + radius + 28.0, 23.0, if focused { TEXT_PRIMARY } else { TEXT_SECONDARY }, focused, add_lbl, 256.0);
            }
        }

        // Bottom center pill: "Войти как гость"
        let guest_lbl = if is_ru { "Войти как гость" } else { "Use signed out" };
        let guest_focused = matches!(nav.focus, FocusZone::AccountPickerGuest);
        let gw = 276.0;
        let gh = 56.0;
        let gx = (LOGICAL_WIDTH - gw) * 0.5;
        let gy = 856.0;
        let g_bg = if guest_focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
        let g_fg = if guest_focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
        let g_stroke = if guest_focused { Some((3.0, FOCUS_RING)) } else { None };
        dl.rounded_rect(gx, gy, gw, gh, 28.0, g_bg, g_stroke);
        let tw = measure_text(guest_lbl, 21.0, true);
        dl.text(gx + (gw - tw) * 0.5, gy + 17.0, 21.0, g_fg, true, guest_lbl);

        // OAuth2 TV Device Code activation modal overlay
        if let Some(dc) = extra.device_code {
            draw_device_code_modal(dl, dc, is_ru);
        }
    }

    fn draw_device_code_modal(dl: &mut DrawList, dc: &DeviceCodePrompt, is_ru: bool) {
        dl.rounded_rect(0.0, 0.0, LOGICAL_WIDTH, LOGICAL_HEIGHT, 0.0, [0, 0, 0, 185], None);
        let mw = 1060.0;
        let mh = 560.0;
        let mx = (LOGICAL_WIDTH - mw) * 0.5;
        let my = (LOGICAL_HEIGHT - mh) * 0.5;
        dl.rounded_rect(mx, my, mw, mh, 24.0, [0x18, 0x1A, 0x20, 0xFF], Some((3.0, FOCUS_RING)));

        let title = if is_ru { "Вход в аккаунт YouTube" } else { "Sign in to YouTube" };
        let step1 = if is_ru { "1. Откройте на телефоне или компьютере:" } else { "1. Visit on your phone or computer:" };
        let step2 = if is_ru { "2. Введите код активации:" } else { "2. Enter activation code:" };
        let wait = if is_ru { "Ожидание подтверждения... (Назад — отмена)" } else { "Waiting for confirmation... (Back to cancel)" };

        let left_w = 540.0;
        dl.text(mx + 44.0, my + 44.0, 30.0, TEXT_PRIMARY, true, title);
        dl.text(mx + 44.0, my + 116.0, 22.0, TEXT_SECONDARY, false, step1);
        dl.text_clipped(mx + 44.0, my + 154.0, 26.0, TEXT_PRIMARY, true, &dc.verification_url, left_w);
        dl.text(mx + 44.0, my + 224.0, 22.0, TEXT_SECONDARY, false, step2);
        dl.rounded_rect(mx + 44.0, my + 264.0, left_w, 102.0, 16.0, BG_CANVAS, Some((1.5, DIVIDER)));
        let cw = measure_text(&dc.user_code, 52.0, true);
        dl.text(mx + 44.0 + (left_w - cw) * 0.5, my + 288.0, 52.0, TEXT_PRIMARY, true, &dc.user_code);
        dl.text(mx + 44.0, my + 488.0, 19.0, TEXT_SECONDARY, false, wait);

        let full_url = format!("{}?user_code={}", dc.verification_url, dc.user_code);
        let qr_url = if full_url.len() <= 78 { full_url.as_str() } else { dc.verification_url.as_str() };
        if let Some((size, modules)) = crate::qr::encode(qr_url.as_bytes()) {
            let quiet = 22.0;
            let qr_draw = 340.0;
            let box_size = qr_draw + quiet * 2.0;
            let qx = mx + mw - 44.0 - box_size;
            let qy = my + 68.0;
            dl.rounded_rect(qx, qy, box_size, box_size, 20.0, [0xFF, 0xFF, 0xFF, 0xFF], None);
            let cell = qr_draw / (size as f32);
            for r in 0..size {
                for c in 0..size {
                    if modules[r * size + c] {
                        dl.rect(qx + quiet + (c as f32) * cell, qy + quiet + (r as f32) * cell, cell, cell, [0x00, 0x00, 0x00, 0xFF]);
                    }
                }
            }
            let qr_hint = if is_ru { "Наведите камеру телефона" } else { "Scan with your phone" };
            let h_tw = measure_text(qr_hint, 19.0, false);
            dl.text(qx + (box_size - h_tw) * 0.5, qy + box_size + 18.0, 19.0, TEXT_SECONDARY, false, qr_hint);
        }
    }


    fn draw_lounge_modal(dl: &mut DrawList, lm: &LoungeModalInfo) {
        dl.rect(0.0, 0.0, LOGICAL_WIDTH, LOGICAL_HEIGHT, [0x00, 0x00, 0x00, 0xCC]);
        let mw = 980.0;
        let mh = 420.0;
        let mx = (LOGICAL_WIDTH - mw) * 0.5;
        let my = (LOGICAL_HEIGHT - mh) * 0.5;
        dl.rounded_rect(mx, my, mw, mh, 24.0, [0x1C, 0x1C, 0x1C, 0xFF], Some((2.0, DIVIDER)));
        dl.text(mx + 48.0, my + 44.0, 32.0, TEXT_PRIMARY, true, "Связь с телефоном по ТВ-коду (YouTube Cast)");
        dl.text(mx + 48.0, my + 102.0, 21.0, TEXT_SECONDARY, false, "1. Откройте YouTube на телефоне → Настройки → Просмотр на телевизоре");
        dl.text(mx + 48.0, my + 138.0, 21.0, TEXT_SECONDARY, false, "2. Выберите «Связать с помощью ТВ-кода» и введите код ниже:");
        dl.rounded_rect(mx + 48.0, my + 190.0, mw - 96.0, 96.0, 16.0, BG_SURFACE, Some((2.0, YT_RED)));
        let code_txt = if lm.formatted_code.is_empty() { "Получение ТВ-кода..." } else { lm.formatted_code.as_str() };
        let cw = measure_text(code_txt, 46.0, true);
        dl.text(mx + (mw - cw) * 0.5, my + 216.0, 46.0, TEXT_PRIMARY, true, code_txt);
        dl.text(mx + 48.0, my + 314.0, 20.0, TEXT_SECONDARY, false, &lm.status_text);
        dl.text(mx + 48.0, my + 360.0, 18.0, TEXT_MUTED, false, "Нажмите Назад, чтобы закрыть (связь продолжит работать в фоне)");
    }

    fn draw_devmode_modal(dl: &mut DrawList, dm: &DevModeModalInfo) {
        dl.rounded_rect(0.0, 0.0, LOGICAL_WIDTH, LOGICAL_HEIGHT, 0.0, [0, 0, 0, 185], None);
        let mw = 1060.0;
        let mh = 560.0;
        let mx = (LOGICAL_WIDTH - mw) * 0.5;
        let my = (LOGICAL_HEIGHT - mh) * 0.5;
        dl.rounded_rect(mx, my, mw, mh, 24.0, [0x18, 0x18, 0x18, 0xF5], Some((3.0, FOCUS_RING)));

        let left_w = 540.0;
        let modal_title = if dm.is_web_remote { "Веб-пульт и поиск с телефона" } else { "Продление LG DevMode" };
        dl.text(mx + 44.0, my + 44.0, 30.0, TEXT_PRIMARY, true, modal_title);
        dl.text(mx + 44.0, my + 110.0, 21.0, TEXT_SECONDARY, false, "1. Откройте ссылку или QR на телефоне");
        let step2 = if dm.is_web_remote { "2. Вводите поиск, ссылки YouTube или управляйте плеером" } else { "2. Вставьте ссылку ResetDevModeSession.dev или токен" };
        dl.text(mx + 44.0, my + 146.0, 21.0, TEXT_SECONDARY, false, step2);
        dl.rounded_rect(mx + 44.0, my + 196.0, left_w, 84.0, 16.0, BG_CANVAS, Some((1.5, DIVIDER)));
        dl.text_clipped(mx + 64.0, my + 224.0, 25.0, TEXT_PRIMARY, true, &dm.local_url, left_w - 40.0);
        dl.text_clipped(mx + 44.0, my + 314.0, 22.0, TEXT_PRIMARY, false, &dm.status_text, left_w);
        dl.text(mx + 44.0, my + 488.0, 19.0, TEXT_SECONDARY, false, "Назад — закрыть");

        if let Some((size, modules)) = crate::qr::encode(dm.local_url.as_bytes()) {
            let box_size = 340.0;
            let quiet = 20.0;
            let qr_draw = box_size - quiet * 2.0;
            let qx = mx + mw - 44.0 - box_size;
            let qy = my + 68.0;
            dl.rounded_rect(qx, qy, box_size, box_size, 20.0, [0xFF, 0xFF, 0xFF, 0xFF], None);
            let cell = qr_draw / (size as f32);
            for r in 0..size {
                for c in 0..size {
                    if modules[r * size + c] {
                        dl.rect(qx + quiet + (c as f32) * cell, qy + quiet + (r as f32) * cell, cell, cell, [0x00, 0x00, 0x00, 0xFF]);
                    }
                }
            }
            let qr_hint = "Откройте в браузере телефона";
            let h_tw = measure_text(qr_hint, 19.0, false);
            dl.text(qx + (box_size - h_tw) * 0.5, qy + box_size + 18.0, 19.0, TEXT_SECONDARY, false, qr_hint);
        }
    }

    fn draw_top_brand(dl: &mut DrawList) {
        dl.icon(IconKind::YoutubeBadge, 1672.0, 68.0, 44.0, [0xFF, 0xFF, 0xFF, 0xFF]);
        dl.text(1716.0, 46.0, 42.0, TEXT_PRIMARY, true, "YouTube");
    }

    fn draw_shorts_browse_screen(dl: &mut DrawList, nav: &NavigationState, feed: &FeedPage, extra: &FrameExtra<'_>) {
        let left = extra.anim.map(|a| a.sidebar_w + 28.0).unwrap_or(if nav.rail_expanded { RAIL_EXPANDED_W + 32.0 } else { CONTENT_LEFT });
        draw_top_brand(dl);

        dl.icon(IconKind::Shorts, left + 18.0, 68.0, 34.0, YT_RED);
        dl.text(left + 44.0, 48.0, 34.0, TEXT_PRIMARY, true, "Shorts");

        let items: &[VideoItem] = feed.shelves.first().map(|sh| sh.items.as_slice()).unwrap_or(&[]);
        if items.is_empty() {
            if let Some(err) = extra.feed_error {
                dl.rounded_rect(left, 180.0, 980.0, 180.0, 20.0, BG_SURFACE, Some((2.0, YT_RED)));
                dl.text(left + 36.0, 216.0, 28.0, TEXT_PRIMARY, true, "Не удалось загрузить Shorts");
                dl.text_clipped(left + 36.0, 264.0, 20.0, TEXT_SECONDARY, false, err, 908.0);
                dl.text(left + 36.0, 312.0, 20.0, TEXT_PRIMARY, true, "Нажмите OK для повторной загрузки или Влево для меню");
            } else {
                dl.text(left, 118.0, 24.0, TEXT_SECONDARY, true, "Загрузка ленты Shorts...");
                let card_w = 296.0_f32;
                let card_h = 526.0_f32;
                let gap_x = 26.0_f32;
                for col in 0..5 {
                    let x = left + (col as f32) * (card_w + gap_x);
                    if x > LOGICAL_WIDTH { break; }
                    dl.rounded_rect(x, 166.0, card_w, card_h, 16.0, [0x1C, 0x1E, 0x24, 0xFF], None);
                }
            }
            return;
        }

        let cols = 5usize;
        let card_w = 296.0_f32;
        let card_h = 526.0_f32;
        let gap_x = 26.0_f32;
        let step_y = card_h + 28.0;
        let content_y = 112.0_f32;
        let focus_pop = extra.anim.map(|a| a.focus_pop).unwrap_or(1.0);
        let focused_idx = match nav.focus {
            FocusZone::ShelfCard { card, .. } => Some(card),
            _ => None,
        };
        let scroll_row = nav.shelf_scroll_y;
        for (idx, item) in items.iter().enumerate() {
            let row = idx / cols;
            if row < scroll_row || row >= scroll_row + 2 {
                continue;
            }
            let vis_row = row - scroll_row;
            let col = idx % cols;
            let cx = left + (col as f32) * (card_w + gap_x);
            let cy = content_y + (vis_row as f32) * step_y;
            if cy > LOGICAL_HEIGHT || cx > LOGICAL_WIDTH {
                continue;
            }
            let focused = focused_idx == Some(idx);
            crate::panels::draw_shorts_card(dl, item, cx, cy, card_w, card_h, focused, focus_pop);
        }
    }

    fn draw_home_screen(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, feed: &FeedPage, extra: &FrameExtra<'_>) {
        let s = strings(cfg.language);
        let left = extra.anim.map(|a| a.sidebar_w + 28.0).unwrap_or(if nav.rail_expanded { RAIL_EXPANDED_W + 32.0 } else { CONTENT_LEFT });

        draw_top_brand(dl);

        let is_subs_strip = nav.active_section == NavSection::Subscriptions && !feed.subscribed_channels.is_empty();
        let has_chips = !is_subs_strip && !feed.chips.is_empty();

        if is_subs_strip {
            let channels = &feed.subscribed_channels;
            let count = channels.len().min(16);
            let focused_idx = match nav.focus {
                FocusZone::CategoryChips { index } => Some(index),
                _ => None,
            };
            let step = 114.0_f32;
            let max_vis = (((1610.0 - left) / step).floor() as usize).max(1);
            let scroll = focused_idx.map(|fi| fi.saturating_sub(max_vis.saturating_sub(1))).unwrap_or(0);
            let r = 40.0_f32;
            let cy = 82.0_f32;
            for (vis_i, ch) in channels.iter().take(count).skip(scroll).take(max_vis).enumerate() {
                let abs_i = scroll + vis_i;
                let cx = left + r + 4.0 + (vis_i as f32) * step;
                if cx + r > 1620.0 { break; }
                let focused = focused_idx == Some(abs_i);
                if focused {
                    dl.circle(cx, cy, r + 6.0, FOCUS_RING);
                    dl.circle(cx, cy, r + 2.5, BG_CANVAS);
                }
                let col = account_avatar_color(abs_i + 1, &ch.name);
                dl.circle(cx, cy, r, col);
                let init = ch.name.chars().next().unwrap_or('Y').to_uppercase().to_string();
                let iw = measure_text(&init, 32.0, true);
                dl.text(cx - iw * 0.5, cy - 17.0, 32.0, TEXT_PRIMARY, true, init);
                if ch.avatar_url.is_some() {
                    dl.image(format!("av:{}", ch.channel_id), cx - r, cy - r, r * 2.0, r * 2.0, r);
                }
                let lbl: String = if ch.name.chars().count() > 14 {
                    format!("{}…", ch.name.chars().take(13).collect::<String>())
                } else {
                    ch.name.clone()
                };
                let lw = measure_text(&lbl, 16.0, focused).min(104.0);
                let fg = if focused { TEXT_PRIMARY } else { TEXT_SECONDARY };
                dl.text_clipped(cx - lw * 0.5, cy + r + 10.0, 16.0, fg, focused, lbl, 104.0);
            }
            dl.rect(left, 162.0, LOGICAL_WIDTH - left - 48.0, 1.0, DIVIDER);
        } else if has_chips {
            let mut cx = left;
            for (i, chip) in feed.chips.iter().enumerate() {
                let focused = matches!(nav.focus, FocusZone::CategoryChips { index } if index == i);
                let active = i == nav.selected_chip || chip.selected;
                let tw = measure_text(&chip.title, 22.0, focused || active);
                let w = (tw + 38.0).max(76.0);
                if cx + w > 1610.0 { break; }
                let bg = if focused || active { BG_CHIP_ACTIVE } else { BG_SURFACE };
                let fg = if focused || active { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                let stroke = if focused { Some((3.0, FOCUS_RING)) } else { None };
                dl.rounded_rect(cx, 44.0, w, 46.0, 23.0, bg, stroke);
                dl.text(cx + 19.0, 55.0, 22.0, fg, focused || active, &chip.title);
                cx += w + 12.0;
            }
        }

        let shelf_base_y = if is_subs_strip {
            182.0
        } else if has_chips {
            116.0
        } else {
            92.0
        };

        if feed.shelves.is_empty() {
            if let Some(err) = extra.feed_error {
                dl.rounded_rect(left, 220.0, 980.0, 186.0, 20.0, BG_SURFACE, Some((2.0, YT_RED)));
                dl.text(left + 36.0, 256.0, 28.0, TEXT_PRIMARY, true, "Нет подключения к YouTube");
                dl.text_clipped(left + 36.0, 304.0, 20.0, TEXT_SECONDARY, false, err, 908.0);
                dl.text(left + 36.0, 352.0, 20.0, TEXT_PRIMARY, true, "Нажмите OK для повторной загрузки или Влево для меню");
            } else if !extra.feed_loading && matches!(nav.active_section, NavSection::Subscriptions | NavSection::Library) && extra.account_name.is_none() {
                dl.rounded_rect(left, 220.0, 920.0, 190.0, 20.0, BG_SURFACE, None);
                dl.icon(IconKind::User, left + 68.0, 288.0, 52.0, TEXT_PRIMARY);
                dl.text(left + 120.0, 260.0, 28.0, TEXT_PRIMARY, true, "Войдите в аккаунт Google");
                dl.text(left + 120.0, 304.0, 20.0, TEXT_SECONDARY, false, "Чтобы видеть ваши подписки, историю и плейлисты YouTube.");
                dl.text(left + 120.0, 348.0, 20.0, TEXT_PRIMARY, true, "Нажмите Влево → профиль вверху для входа через youtube.com/activate");
            } else {
                // Dark YouTube TV skeleton cards while real feed loads
                dl.text(left, shelf_base_y, 26.0, TEXT_SECONDARY, true, "Загрузка ленты YouTube...");
                for row in 0..2 {
                    let sy = shelf_base_y + 44.0 + (row as f32) * SHELF_STEP_Y;
                    if sy > LOGICAL_HEIGHT { break; }
                    for col in 0..4 {
                        let x = left + (col as f32) * (CARD_W + CARD_GAP);
                        if x > LOGICAL_WIDTH { break; }
                        dl.rounded_rect(x, sy, CARD_W, CARD_H, 16.0, [0x1C, 0x1E, 0x24, 0xFF], None);
                        dl.circle(x + 20.0, sy + CARD_H + 36.0, 20.0, [0x20, 0x22, 0x28, 0xFF]);
                        dl.rounded_rect(x + 54.0, sy + CARD_H + 18.0, 410.0, 20.0, 6.0, [0x20, 0x22, 0x28, 0xFF], None);
                        dl.rounded_rect(x + 54.0, sy + CARD_H + 48.0, 250.0, 16.0, 6.0, [0x1A, 0x1C, 0x22, 0xFF], None);
                    }
                }
            }
            return;
        }

        for (vis_idx, (si, shelf)) in feed.shelves.iter().enumerate().skip(nav.shelf_scroll_y).take(3).enumerate() {
            let anim_y_frac = extra.anim.map(|a| a.shelf_scroll_y - (nav.shelf_scroll_y as f32)).unwrap_or(0.0);
            let focus_pop = extra.anim.map(|a| a.focus_pop).unwrap_or(1.0);
            let sy = shelf_base_y + ((vis_idx as f32) - anim_y_frac) * SHELF_STEP_Y;
            if sy > LOGICAL_HEIGHT { break; }
            dl.text(left, sy, 32.0, TEXT_PRIMARY, true, &shelf.title);
            let scroll_c = nav.shelf_scroll_x(si);
            for (vis_c, (ci, item)) in shelf.items.iter().enumerate().skip(scroll_c).take(4).enumerate() {
                let anim_x_frac = if matches!(nav.focus, FocusZone::ShelfCard { shelf: fs, .. } if fs == si) { extra.anim.map(|a| a.card_scroll_x - (nav.card_scroll_x as f32)).unwrap_or(0.0) } else { 0.0 };
                let card_x = left + ((vis_c as f32) - anim_x_frac) * (CARD_W + CARD_GAP);
                if card_x > LOGICAL_WIDTH { break; }
                let focused = matches!(nav.focus, FocusZone::ShelfCard { shelf: fs, card: fc } if fs == si && fc == ci);
                draw_video_card(dl, item, card_x, sy + 44.0, CARD_W, CARD_H, focused, if focused { focus_pop } else { 0.0 }, s.badge_live, s.badge_mix);
            }
        }

        if extra.context_menu.is_none() && extra.toast_message.is_none() {
            let hint = "Меню / Жёлтая — действия с видео";
            let hw = measure_text(hint, 16.0, false);
            dl.text(LOGICAL_WIDTH - 48.0 - hw, 1046.0, 16.0, TEXT_MUTED, false, hint);
        }
    }

    fn draw_video_card(
        dl: &mut DrawList,
        item: &VideoItem,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        focused: bool,
    focus_pop: f32,
        live_lbl: &str,
        mix_lbl: &str,
    ) {
        let pad = if focused { 4.0 * focus_pop.clamp(0.0, 1.0) } else { 0.0 }; let pad_y = pad * (h / w);
        let rx = x - pad;
        let ry = y - pad_y;
        let rw = w + pad * 2.0;
        let rh = h + pad_y * 2.0;

        if item.is_mix || item.playlist_id.is_some() {
            dl.rounded_rect(rx + 22.0, ry - 12.0, (rw - 44.0).max(20.0), 5.0, 2.5, [0xFF, 0xFF, 0xFF, 0x26], None);
            dl.rounded_rect(rx + 11.0, ry - 6.0, (rw - 22.0).max(20.0), 5.0, 2.5, [0xFF, 0xFF, 0xFF, 0x48], None);
        }
        dl.rounded_rect(rx, ry, rw, rh, 16.0, [0x1E, 0x20, 0x26, 0xFF], None);
        if !item.thumbnail_url.is_empty() {
            dl.image(&item.video_id, rx, ry, rw, rh, 16.0);
        } else {
            // Subtle dark placeholder gradient for offline verification cards
            dl.gradient_rect(rx, ry, rw, rh, 16.0, [0x2A, 0x2D, 0x36, 0xFF], [0x17, 0x19, 0x1F, 0xFF]);
        }
        dl.gradient_rect(rx, ry + rh - 60.0, rw, 60.0, 16.0, [0, 0, 0, 0], [0, 0, 0, 130]);

        if item.watched_progress > 0.01 { dl.rounded_rect(rx + 8.0, ry + rh - 7.0, rw - 16.0, 4.0, 2.0, [0xFF, 0xFF, 0xFF, 0x4D], None);
            dl.rounded_rect(
                rx + 8.0,
                ry + rh - 7.0,
                (rw - 16.0) * item.watched_progress.clamp(0.0, 1.0),
                4.0,
                2.0,
                YT_RED,
                None,
            );
        }

        if item.is_live {
            let bw = measure_text(live_lbl, 17.0, true) + 24.0;
            dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 36.0, bw, 26.0, 6.0, YT_LIVE_RED, None);
            dl.circle(rx + rw - bw, ry + rh - 23.0, 3.5, TEXT_PRIMARY);
            dl.text(rx + rw - bw + 8.0, ry + rh - 32.0, 17.0, TEXT_PRIMARY, true, live_lbl);
        } else if item.is_mix {
            let bw = measure_text(mix_lbl, 17.0, true) + 18.0;
            dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 36.0, bw, 26.0, 6.0, BG_BADGE_DURATION, None);
            dl.text(rx + rw - bw - 1.0, ry + rh - 32.0, 17.0, TEXT_PRIMARY, true, mix_lbl);
        } else if let Some(ref dur) = item.duration_text {
            if !dur.is_empty() {
                let bw = measure_text(dur, 18.0, true) + 16.0;
                dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 36.0, bw, 26.0, 6.0, BG_BADGE_DURATION, None);
                dl.text(rx + rw - bw - 2.0, ry + rh - 32.0, 18.0, TEXT_PRIMARY, true, dur);
            }
        }

        // Crisp 4.5px pure white focus border (official YouTube TV style)
        if focused {
            dl.rounded_rect(rx, ry, rw, rh, 16.0, [0, 0, 0, 0], Some((4.5, FOCUS_RING)));
        }

        // 1:1 Official YouTube TV metadata: circular channel avatar (r=20px, 40x40) + 2-line 26px bold title
        let meta_y = y + h + 16.0;
        let av_r = 20.0_f32;
        let av_cx = x + av_r;
        let av_cy = meta_y + av_r + 2.0;
        let av_seed = item.channel_name.bytes().fold(1usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
        dl.circle(av_cx, av_cy, av_r, account_avatar_color(av_seed, &item.channel_name));
        let av_init = item.channel_name.chars().next().unwrap_or('Y').to_uppercase().to_string();
        let av_iw = measure_text(&av_init, 19.0, true);
        dl.text(av_cx - av_iw * 0.5, av_cy - 10.0, 19.0, TEXT_PRIMARY, true, av_init);
        if item.channel_avatar_url.is_some() {
            if let Some(ref cid) = item.channel_id {
                dl.image(format!("av:{}", cid), x, meta_y + 2.0, av_r * 2.0, av_r * 2.0, av_r);
            }
        }

        let text_x = x + av_r * 2.0 + 14.0;
        let text_w = (w - (av_r * 2.0 + 18.0)).max(80.0);
        let (line1, line2) = wrap_two_lines(&item.title, 26.0, true, text_w);
        dl.text_clipped(text_x, meta_y, 26.0, TEXT_PRIMARY, true, line1, text_w);
        let sub_y = if !line2.is_empty() {
            dl.text_clipped(text_x, meta_y + 32.0, 26.0, TEXT_PRIMARY, true, line2, text_w);
            meta_y + 68.0
        } else {
            meta_y + 36.0
        };

        if !item.channel_name.is_empty() {
            dl.text_clipped(text_x, sub_y, 20.0, TEXT_SECONDARY, false, &item.channel_name, text_w);
        }
        let stats = crate::format_video_stats(item.views_text.as_deref(), item.published_text.as_deref());
        if !stats.is_empty() {
            dl.text_clipped(text_x, sub_y + 26.0, 19.0, TEXT_MUTED, false, stats, text_w);
        }
    }

    /// 1:1 Official YouTube TV Sidebar (collapsed 96px icon rail & expanded 340px 10-item menu).
    fn draw_sidebar(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, extra: &FrameExtra<'_>) {
        let s = strings(cfg.language);
        let rw = extra.anim.map(|a| a.sidebar_w).unwrap_or(if nav.rail_expanded { RAIL_EXPANDED_W } else { RAIL_COLLAPSED_W });
        let expanded = rw > RAIL_COLLAPSED_W + 48.0;
        if rw > RAIL_COLLAPSED_W + 4.0 { let t = ((rw - RAIL_COLLAPSED_W) / (RAIL_EXPANDED_W - RAIL_COLLAPSED_W)).clamp(0.0, 1.0); let dim_alpha = (t * 140.0).round() as u8; dl.rect(rw, 0.0, LOGICAL_WIDTH - rw, LOGICAL_HEIGHT, [0, 0, 0, dim_alpha]); } dl.rounded_rect(0.0, 0.0, rw, LOGICAL_HEIGHT, 0.0, BG_CANVAS, None);
        if expanded {
            // Subtle 1px vertical separator on right edge of expanded sidebar
            dl.rounded_rect(rw - 1.0, 0.0, 1.0, LOGICAL_HEIGHT, 0.0, DIVIDER, None);
        }

        // Index 0: Account Profile row
        let acc_focused = matches!(nav.focus, FocusZone::SidebarRail { index: 0 });
        let acc_cy = 68.0;
        let icon_cx = if expanded { 56.0 } else { 48.0 };
        if expanded && acc_focused {
            dl.rounded_rect(20.0, 40.0, rw - 40.0, 56.0, 26.0, BG_CHIP_ACTIVE, None);
        }
        if let Some(name) = extra.account_name {
            let color_idx = extra.active_account_idx.unwrap_or(0);
            dl.circle(icon_cx, acc_cy, 20.0, account_avatar_color(color_idx, name));
            let ch = name.chars().next().unwrap_or('G').to_uppercase().to_string();
            let cw = measure_text(&ch, 19.0, true);
            dl.text(icon_cx - cw * 0.5, acc_cy - 10.0, 19.0, TEXT_PRIMARY, true, ch);
            if let Some(idx) = extra.active_account_idx {
                if extra.accounts.get(idx).and_then(|a| a.account_avatar_url.as_ref()).is_some() {
                    dl.image(format!("acc:{}", idx), icon_cx - 20.0, acc_cy - 20.0, 40.0, 40.0, 20.0);
                }
            }
        } else {
            let u_bg = if acc_focused { [0x22, 0x26, 0x2E, 0xFF] } else { BG_SURFACE };
            dl.circle(icon_cx, acc_cy, 20.0, u_bg);
            dl.icon(IconKind::User, icon_cx, acc_cy, 30.0, TEXT_PRIMARY);
        }
        if expanded {
            let acc_fg = if acc_focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
            dl.text_clipped(104.0, 54.0, 29.0, acc_fg, true, extra.account_name.unwrap_or("Войти"), (rw - 128.0).max(20.0));
        }

        // Indices 1..=9: Official 9 YouTube TV sections in exact order
        let entries: [(NavSection, IconKind, &str, f32); 9] = [
            (NavSection::Search, IconKind::Search, s.nav_search, 128.0),
            (NavSection::Home, IconKind::Home, s.nav_home, 192.0),
            (NavSection::Shorts, IconKind::Shorts, s.nav_shorts, 256.0),
            (NavSection::Subscriptions, IconKind::Subscriptions, s.nav_subscriptions, 320.0),
            (NavSection::Library, IconKind::Library, s.nav_library, 384.0),
            (NavSection::Gaming, IconKind::Gaming, s.nav_gaming, 476.0),
            (NavSection::Music, IconKind::Music, s.nav_music, 540.0),
            (NavSection::Sports, IconKind::Sports, s.nav_sports, 604.0),
            (NavSection::Settings, IconKind::Settings, s.nav_settings, 956.0),
        ];

        // Single thin horizontal divider between Библиотека and Видеоигры (exact match to reference)
        if expanded {
            dl.rounded_rect(24.0, 456.0, rw - 48.0, 1.0, 0.0, DIVIDER, None);
        }

        for (i, &(sec, icon, label, y)) in entries.iter().enumerate() {
            let rail_idx = i + 1;
            let focused = matches!(nav.focus, FocusZone::SidebarRail { index } if index == rail_idx);
            let active = nav.active_section == sec;

            if expanded && focused {
                dl.rounded_rect(20.0, y, rw - 40.0, 54.0, 26.0, BG_CHIP_ACTIVE, None);
            }
            let fg = if expanded && focused {
                TEXT_ON_LIGHT
            } else if active {
                TEXT_PRIMARY
            } else {
                TEXT_MUTED
            };
            dl.icon(icon, icon_cx, y + 27.0, 34.0, fg);
            if expanded {
                dl.text_clipped(104.0, y + 13.0, 29.0, fg, focused || active, label, (rw - 128.0).max(20.0));
            }
        }
    }

    fn draw_search_screen(dl: &mut DrawList, nav: &NavigationState, feed: &FeedPage, query: &str, extra: &FrameExtra<'_>) {
        let left = if nav.rail_expanded { RAIL_EXPANDED_W + 32.0 } else { CONTENT_LEFT + 12.0 };
        draw_top_brand(dl);

        dl.rounded_rect(left, 40.0, 1080.0, 58.0, 29.0, BG_SURFACE, None);
        dl.icon(IconKind::Search, left + 32.0, 69.0, 25.0, TEXT_SECONDARY);
        let disp = if query.is_empty() { "Поиск на YouTube..." } else { query };
        let col = if query.is_empty() { TEXT_SECONDARY } else { TEXT_PRIMARY };
        dl.text(left + 64.0, 55.0, 25.0, col, !query.is_empty(), disp);

        let rows = crate::navigation::search_key_rows(nav.search_layout, nav.search_cyrillic);

        let kx0 = left;
        let ky0 = 148.0;
        let cell = 60.0;
        let gap = 8.0;

        for (r, row) in rows.iter().enumerate() {
            for (c, &lbl) in row.iter().enumerate() {
                let focused = matches!(nav.focus, FocusZone::SearchKeyboard { row: fr, col: fc } if fr == r && fc == c);
                let x = kx0 + (c as f32) * (cell + gap);
                let y = ky0 + (r as f32) * (cell + gap);
                let bg = if focused { BG_CHIP_ACTIVE } else if c == 7 { BG_SURFACE_ELEVATED } else { BG_SURFACE };
                let fg = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                dl.rounded_rect(x, y, cell, cell, 10.0, bg, None);
                if lbl == "BS" {
                    dl.icon(IconKind::Backspace, x + cell * 0.5, y + cell * 0.5, 24.0, fg);
                } else {
                    let tw = measure_text(lbl, 21.0, true);
                    dl.text(x + (cell - tw) * 0.5, y + 19.0, 21.0, fg, true, lbl);
                }
            }
        }

        let actions = ["ПРОБЕЛ", "ОЧИСТИТЬ", "ПОИСК"];
        let aw = 172.0;
        let agap = 10.0;
        let ay = ky0 + 5.0 * (cell + gap) + 6.0;
        for (c, &lbl) in actions.iter().enumerate() {
            let focused = matches!(nav.focus, FocusZone::SearchKeyboard { row: crate::navigation::SEARCH_KB_ACTION_ROW, col: fc } if fc == c);
            let x = kx0 + (c as f32) * (aw + agap);
            let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE_ELEVATED };
            let fg = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
            dl.rounded_rect(x, ay, aw, 54.0, 10.0, bg, None);
            let tw = measure_text(lbl, 19.0, true);
            dl.text(x + (aw - tw) * 0.5, ay + 17.0, 19.0, fg, true, lbl);
        }

        // Search filter chips & live autocomplete suggestions under keyboard
        let kb_w = 8.0 * cell + 7.0 * gap;
        let mut fx = left;
        let fy = ay + 72.0;
        for (fi, f) in SearchFilter::ALL.iter().copied().enumerate() {
            let focused = matches!(nav.focus, FocusZone::SearchFilter { index } if index == fi);
            let active = extra.search_filter == f;
            let bg = if focused || active { BG_CHIP_ACTIVE } else { BG_SURFACE };
            let fg = if focused || active { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
            let stroke = if focused { Some((3.0, FOCUS_RING)) } else { None };
            let label = f.label_ru();
            let bold = focused || active;
            let tw = measure_text(label, 18.0, bold);
            let w = (tw + 28.0).max(84.0);
            dl.rounded_rect(fx, fy, w, 38.0, 19.0, bg, stroke);
            dl.text(fx + (w - tw) * 0.5, fy + 9.0, 18.0, fg, bold, label);
            fx += w + 8.0;
        }
        if !extra.search_suggestions.is_empty() {
            dl.text(left, fy + 56.0, 19.0, TEXT_SECONDARY, true, "Подсказки:");
            for (si, sug) in extra.search_suggestions.iter().take(5).enumerate() {
                let focused = matches!(nav.focus, FocusZone::SearchSuggestion { index } if index == si);
                let sy = fy + 88.0 + si as f32 * 44.0;
                let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
                let fg = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                let stroke = if focused { Some((2.5, FOCUS_RING)) } else { None };
                dl.rounded_rect(left, sy, kb_w, 38.0, 10.0, bg, stroke);
                dl.text_clipped(left + 16.0, sy + 9.0, 19.0, fg, focused, sug, kb_w - 32.0);
            }
        }

        let rx = left + kb_w + 40.0;
        dl.text(rx, 148.0, 26.0, TEXT_PRIMARY, true, "Результаты поиска");
        if let Some(shelf) = feed.shelves.first() {
            let cols = 3usize;
            let focused_row = match nav.focus {
                FocusZone::SearchResult { index } => index / cols,
                _ => 0,
            };
            let scroll_row = focused_row.saturating_sub(1);
            let skip_items = scroll_row * cols;
            let col_gap = 20.0;
            let avail_w = (LOGICAL_WIDTH - 48.0 - rx).max(660.0);
            let sr_w = ((avail_w - col_gap * 2.0) / 3.0).min(380.0);
            let sr_h = (sr_w * 9.0 / 16.0).round();
            let row_step = sr_h + 136.0;
            for (vis_i, item) in shelf.items.iter().skip(skip_items).take(6).enumerate() {
                let abs_i = skip_items + vis_i;
                let col_i = vis_i % cols;
                let row_i = vis_i / cols;
                let cx = rx + (col_i as f32) * (sr_w + col_gap);
                let cy = 196.0 + (row_i as f32) * row_step;
                let focused = matches!(nav.focus, FocusZone::SearchResult { index } if index == abs_i);
                draw_video_card(dl, item, cx, cy, sr_w, sr_h, focused, if focused { 1.0 } else { 0.0 }, "ЭФИР", "Джем");
            }
        }
    }

     fn draw_watch(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, watch: Option<&WatchOverlayState<'_>>, extra: &FrameExtra<'_>) {
        let w = match watch { Some(w) => w, None => return };
        let osd_t = extra.anim.map(|a| a.watch_osd_alpha).unwrap_or(if w.show_osd { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
        let seek_t = extra.anim.map(|a| a.seekbar_focus).unwrap_or(if matches!(nav.focus, FocusZone::PlayerSeekbar) { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
        let up_t = extra.anim.map(|a| a.up_next_lift).unwrap_or(if extra.panel_data.as_ref().map(|p| p.show_up_next).unwrap_or(false) { 1.0 } else { 0.0 }).clamp(0.0, 1.0);

        let mul_a = |c: Rgba, factor: f32| -> Rgba {
            [c[0], c[1], c[2], ((c[3] as f32) * factor).round().clamp(0.0, 255.0) as u8]
        };

        if extra.audio_only {
            dl.rect(0.0, 0.0, LOGICAL_WIDTH, LOGICAL_HEIGHT, [0x0F, 0x0F, 0x0F, 0xFF]);
            let card_w = 820.0;
            let card_h = 248.0;
            let card_x = (LOGICAL_WIDTH - card_w) * 0.5;
            let card_y = 330.0 - osd_t * 70.0;
            dl.rounded_rect(
                card_x,
                card_y,
                card_w,
                card_h,
                20.0,
                [0x1A, 0x1A, 0x1A, 0xFF],
                Some((1.5, [0x33, 0x33, 0x33, 0xFF])),
            );
            let thumb_w = 320.0;
            let thumb_h = 180.0;
            let thumb_x = card_x + 34.0;
            let thumb_y = card_y + (card_h - thumb_h) * 0.5;
            dl.rounded_rect(thumb_x, thumb_y, thumb_w, thumb_h, 12.0, [0x26, 0x26, 0x26, 0xFF], None);
            dl.image(&w.info.video_id, thumb_x, thumb_y, thumb_w, thumb_h, 12.0);
            let tx = thumb_x + thumb_w + 30.0;
            let tw = (card_x + card_w - 30.0) - tx;
            let badge_w = 182.0;
            dl.rounded_rect(tx, thumb_y, badge_w, 34.0, 17.0, [0x2A, 0x2A, 0x2A, 0xFF], None);
            dl.icon(IconKind::Music, tx + 22.0, thumb_y + 17.0, 18.0, YT_RED);
            dl.text(tx + 40.0, thumb_y + 8.0, 17.0, TEXT_PRIMARY, true, "Только аудио");
            let (tl1, tl2) = crate::panels::wrap_two_lines_panel(&w.info.title, 26.0, true, tw);
            dl.text_clipped(tx, thumb_y + 52.0, 26.0, TEXT_PRIMARY, true, &tl1, tw);
            if !tl2.is_empty() {
                dl.text_clipped(tx, thumb_y + 86.0, 26.0, TEXT_PRIMARY, true, &tl2, tw);
            }
            dl.text_clipped(tx, thumb_y + 136.0, 21.0, TEXT_SECONDARY, false, &w.info.channel_name, tw);
        }

        if osd_t > 0.01 {
            dl.gradient_rect(0.0, 0.0, LOGICAL_WIDTH, 280.0, 0.0, mul_a([0, 0, 0, 220], osd_t), [0, 0, 0, 0]);
            dl.gradient_rect(0.0, 560.0, LOGICAL_WIDTH, 520.0, 0.0, [0, 0, 0, 0], mul_a([0, 0, 0, 242], osd_t));
        }

        if let Some(msg) = w.status_message {
            let tw = measure_text(msg, 26.0, true);
            let bw = (tw + 80.0).clamp(340.0, 1240.0);
            let bx = (LOGICAL_WIDTH - bw) * 0.5;
            dl.rounded_rect(bx, 470.0, bw, 72.0, 18.0, BG_TOAST, Some((2.0, BG_SURFACE_ELEVATED)));
            dl.text(bx + 40.0, 494.0, 26.0, TEXT_PRIMARY, true, msg);
        }

        if w.subtitles_enabled && !w.active_subtitle_lines.is_empty() {
            let fs = (40.0 * cfg.subtitles.font_scale).clamp(26.0, 68.0);
            let bg_rgb = cfg.subtitles.bg_rgb();
            let bg_a = (cfg.subtitles.bg_opacity * 255.0).round().clamp(0.0, 255.0) as u8;
            let txt_rgb = cfg.subtitles.text_rgb();
            let txt_a = (cfg.subtitles.text_opacity * 255.0).round().clamp(0.0, 255.0) as u8;
            let txt_col: Rgba = [txt_rgb[0], txt_rgb[1], txt_rgb[2], txt_a];
            let sh_col: Rgba = [0, 0, 0, ((txt_a as f32) * 0.85) as u8];
            let base_y = 972.0 - osd_t * 324.0 + extra.anim.map(|a| a.sub_slide_y).unwrap_or(0.0);
            let mut lines: Vec<String> = Vec::with_capacity(3);
            for raw in w.active_subtitle_lines.iter().copied().take(3) {
                if lines.len() >= 3 { break; }
                if measure_text(raw, fs, false) > 1580.0 {
                    let (l1, l2) = wrap_two_lines(raw, fs, false, 1580.0);
                    if !l1.is_empty() { lines.push(l1); }
                    if !l2.is_empty() && lines.len() < 3 { lines.push(l2); }
                } else if !raw.is_empty() {
                    lines.push(raw.to_string());
                }
            }
            let pad_x = 22.0;
            let pad_y = 8.0;
            let row_h = fs + pad_y * 2.0;
            let row_gap = 6.0;
            let total_h = lines.len() as f32 * row_h + (lines.len().saturating_sub(1)) as f32 * row_gap;
            let start_y = base_y - total_h;
            for (i, line) in lines.iter().enumerate() {
                let tw = measure_text(line, fs, false).min(1620.0);
                let bw = (tw + pad_x * 2.0).min(1680.0);
                let bx = (LOGICAL_WIDTH - bw) * 0.5;
                let by = start_y + i as f32 * (row_h + row_gap);
                if bg_a > 4 {
                    dl.rounded_rect(bx, by, bw, row_h, 8.0, [bg_rgb[0], bg_rgb[1], bg_rgb[2], bg_a], None);
                }
                let tx = bx + pad_x;
                let ty = by + pad_y;
                let max_w = bw - pad_x * 2.0 + fs * 1.5;
                match cfg.subtitles.edge_style {
                    0 => {
                        dl.text_clipped(tx + 2.5, ty + 2.5, fs, sh_col, false, line, max_w);
                    }
                    1 => {
                        dl.text_clipped(tx - 1.5, ty - 1.5, fs, sh_col, false, line, max_w);
                        dl.text_clipped(tx + 1.5, ty + 1.5, fs, sh_col, false, line, max_w);
                    }
                    _ => {}
                }
                dl.text_clipped(tx, ty, fs, txt_col, false, line, max_w);
            }
        }

        if let Some(toast) = w.sponsor_toast {
            let tw = measure_text(toast, 21.0, true);
            let bw = (tw + 84.0).clamp(320.0, 760.0);
            let bx = LOGICAL_WIDTH - bw - 64.0;
            dl.rounded_rect(
                bx,
                48.0,
                bw,
                54.0,
                27.0,
                [0x14, 0x14, 0x18, 0xEA],
                Some((1.5, [0x00, 0xD4, 0x00, 0xB0])),
            );
            dl.icon(IconKind::Shield, bx + 30.0, 75.0, 24.0, [0x00, 0xD4, 0x00, 0xFF]);
            dl.text_clipped(bx + 54.0, 64.0, 21.0, TEXT_PRIMARY, true, toast, bw - 74.0);
        }

        let overlay_blocks_sb = extra.panel_data.as_ref().map(|p| {
            p.show_up_next
                || p.panel != crate::panels::PlayerPanel::None
                || p.autoplay_countdown.is_some()
        }).unwrap_or(false);
        if !overlay_blocks_sb {
            if let Some(prompt) = w.sponsor_prompt {
                let sb_a = extra.anim.map(|a| a.sb_prompt_alpha).unwrap_or(1.0);
                let sb_prog = extra.anim.map(|a| a.sb_prompt_progress).unwrap_or(1.0);
                crate::panels::draw_sponsor_prompt(dl, prompt, sb_a, osd_t, sb_prog);
            }
        }

        if osd_t <= 0.01 { return; }

        let slide_y = (1.0 - osd_t) * 28.0;
        let top_slide = -(1.0 - osd_t) * 20.0;

        let (title_l1, title_l2) = wrap_two_lines(&w.info.title, 44.0, true, 1480.0);
        dl.text_clipped(84.0, 50.0 + top_slide, 44.0, mul_a(TEXT_PRIMARY, osd_t), true, title_l1, 1480.0);
        let meta_y = if !title_l2.is_empty() {
            dl.text_clipped(84.0, 104.0 + top_slide, 44.0, mul_a(TEXT_PRIMARY, osd_t), true, title_l2, 1480.0);
            162.0 + top_slide
        } else {
            108.0 + top_slide
        };
        let mut meta = w.info.channel_name.clone();
        if let Some(vc) = w.info.view_count {
            if vc > 0 {
                if !meta.is_empty() { meta.push_str(" • "); }
                if vc >= 1_000_000 {
                    meta.push_str(&format!("{:.1} млн просмотров", vc as f64 / 1_000_000.0));
                } else if vc >= 1_000 {
                    meta.push_str(&format!("{} тыс. просмотров", vc / 1_000));
                } else {
                    meta.push_str(&format!("{} просмотров", vc));
                }
            }
        }
        dl.text_clipped(84.0, meta_y, 24.0, mul_a([0xDC, 0xDC, 0xDC, 0xFF], osd_t), false, meta, 1440.0);

        let upnext_open = extra.panel_data.as_ref().map(|p| p.show_up_next).unwrap_or(false);
        let bar_x = 84.0;
        let bar_y = 708.0 + slide_y - up_t * 36.0;
        let bar_w = LOGICAL_WIDTH - 168.0;
        let dur = w.info.length_secs.max(1.0);

        let display_secs = w.seek_preview_secs.unwrap_or(w.position_secs);
        let is_scrubbing = w.seek_preview_secs.is_some();
        if !upnext_open && up_t < 0.25 {
        let mut left_lbl = fmt_time(display_secs);
        if let Some(active_ch) = w.info.chapters.iter().rev().find(|c| display_secs >= c.start_secs) {
            if !active_ch.title.is_empty() {
                left_lbl.push_str(" • ");
                left_lbl.push_str(&active_ch.title);
            }
        }
        dl.text_clipped(bar_x, bar_y - 36.0, 22.0, mul_a(TEXT_PRIMARY, osd_t), true, left_lbl, 1180.0);

        if w.info.is_live {
            dl.rounded_rect(bar_x + bar_w - 100.0, bar_y - 40.0, 100.0, 32.0, 6.0, mul_a(YT_LIVE_RED, osd_t), None);
            dl.text(bar_x + bar_w - 82.0, bar_y - 34.0, 20.0, mul_a(TEXT_PRIMARY, osd_t), true, "ЭФИР");
        } else {
            let dur_str = fmt_time(dur);
            let dw = measure_text(&dur_str, 22.0, true);
            dl.text(bar_x + bar_w - dw, bar_y - 36.0, 22.0, mul_a([0xE0, 0xE0, 0xE0, 0xFF], osd_t), true, dur_str);
            let q = if w.quality_label.is_empty() { "1080p" } else { w.quality_label };
            let qw = (measure_text(q, 18.0, true) + 24.0).max(78.0);
            let qx = bar_x + bar_w - dw - qw - 18.0;
            dl.rounded_rect(qx, bar_y - 39.0, qw, 28.0, 8.0, mul_a([0x24, 0x28, 0x32, 190], osd_t), None);
            dl.text(qx + 12.0, bar_y - 34.0, 18.0, mul_a(TEXT_PRIMARY, osd_t), true, q);
        }

        let effective_seek_t = if is_scrubbing { 1.0 } else { seek_t };
        let bar_h = 6.0 + 6.0 * effective_seek_t;
        let bar_top = bar_y - (bar_h - 6.0) * 0.5;
        // 1. Base track & buffered bar
        dl.rounded_rect(bar_x, bar_top, bar_w, bar_h, bar_h * 0.5, mul_a(SEEKBAR_TRACK, osd_t), None);
        dl.rounded_rect(bar_x, bar_top, bar_w * (w.buffered_secs / dur).clamp(0.0, 1.0) as f32, bar_h, bar_h * 0.5, mul_a(SEEKBAR_BUFFERED, osd_t), None);
        // 2. Actual playback fill (slightly translucent if SB markers present so watched SB segments stay visible)
        let play_fill_col = if !w.sponsor_segments.is_empty() { [YT_RED[0], YT_RED[1], YT_RED[2], 228] } else { YT_RED };
        dl.rounded_rect(bar_x, bar_top, bar_w * (w.position_secs / dur).clamp(0.0, 1.0) as f32, bar_h, bar_h * 0.5, mul_a(play_fill_col, osd_t), None);
        // 3. Ghost target fill during active scrub preview
        if let Some(target_s) = w.seek_preview_secs {
            let p0 = (w.position_secs / dur).clamp(0.0, 1.0) as f32;
            let p1 = (target_s / dur).clamp(0.0, 1.0) as f32;
            let gx = bar_x + p0.min(p1) * bar_w;
            let gw = ((p1 - p0).abs() * bar_w).max(2.0);
            dl.rounded_rect(gx, bar_top, gw, bar_h, bar_h * 0.5, mul_a([0xFF, 0xFF, 0xFF, 0x55], osd_t), None);
        }
        // 4. SponsorBlock colored segment overlays directly on the progress bar
        if dur > 1.5 {
            for seg in w.sponsor_segments {
                let s_frac = (seg.start_secs / dur).clamp(0.0, 1.0) as f32;
                let e_frac = (seg.end_secs / dur).clamp(0.0, 1.0) as f32;
                if e_frac <= s_frac {
                    continue;
                }
                let sx = bar_x + s_frac * bar_w;
                let sw = ((e_frac - s_frac) * bar_w).max(4.0).min(bar_x + bar_w - sx);
                if sw > 0.0 {
                    dl.rounded_rect(sx, bar_top, sw, bar_h, 0.0, mul_a(seg.marker_rgba(), osd_t), None);
                }
            }
        }
        // 5. Active chapter highlight when seekbar focused or scrubbing
        if !w.info.chapters.is_empty() && (matches!(nav.focus, FocusZone::PlayerSeekbar) || is_scrubbing) {
            if let Some(cur_idx) = w.info.chapters.iter().rposition(|c| display_secs >= c.start_secs) {
                let start_s = w.info.chapters[cur_idx].start_secs;
                let next_s = w.info.chapters.get(cur_idx + 1).map(|c| c.start_secs).unwrap_or(dur);
                let csx = bar_x + ((start_s / dur).clamp(0.0, 1.0) as f32) * bar_w;
                let cex = bar_x + ((next_s / dur).clamp(0.0, 1.0) as f32) * bar_w;
                let csw = (cex - csx).max(2.0);
                dl.rounded_rect(csx, bar_top - 1.0, csw, bar_h + 2.0, (bar_h + 2.0) * 0.5, mul_a([0xFF, 0xFF, 0xFF, 0x38], osd_t), None);
            }
        }
        // 6. Chapter boundary gaps/ticks (skipping t <= 0.5s so left rounded cap stays intact)
        if w.info.chapters.len() >= 2 {
            for ch in &w.info.chapters {
                if ch.start_secs <= 0.5 {
                    continue;
                }
                let cx = bar_x + ((ch.start_secs / dur).clamp(0.0, 1.0) as f32) * bar_w;
                dl.rounded_rect(cx - 1.0, bar_top - 1.0, 2.0, bar_h + 2.0, 0.0, mul_a([0x0F, 0x0F, 0x12, 0xE8], osd_t), None);
            }
        }
        let knob_x = bar_x + bar_w * (display_secs / dur).clamp(0.0, 1.0) as f32;
        let knob_r = 9.0 + 6.0 * effective_seek_t;
        dl.circle(knob_x, bar_top + bar_h * 0.5, knob_r, mul_a(TEXT_PRIMARY, osd_t));

        // 7. Floating storyboard preview card + timestamp & chapter pill
        if matches!(nav.focus, FocusZone::PlayerSeekbar) || is_scrubbing {
            let mut pill_txt = fmt_time(display_secs);
            if let Some(active_ch) = w.info.chapters.iter().rev().find(|c| display_secs >= c.start_secs) {
                if !active_ch.title.is_empty() {
                    pill_txt.push_str(" • ");
                    pill_txt.push_str(&active_ch.title);
                }
            }
            if !is_scrubbing && !w.info.chapters.is_empty() {
                pill_txt.push_str("  •  OK/▲ Эпизоды");
            }
            let tw = measure_text(&pill_txt, 20.0, true);
            let pw = (tw + 28.0).min(640.0);
            let ph = 36.0;
            let px = (knob_x - pw * 0.5).clamp(bar_x, bar_x + bar_w - pw);
            let py = bar_top - ph - 46.0;
            let sw = 256.0_f32;
            let sh = 144.0_f32;
            let sx = (knob_x - sw * 0.5).clamp(bar_x, bar_x + bar_w - sw);
            let sy = py - sh - 12.0;
            if let Some(sb_key) = extra.storyboard_preview_key {
                dl.rounded_rect(sx - 3.0, sy - 3.0, sw + 6.0, sh + 6.0, 12.0, mul_a([0x10, 0x10, 0x10, 0xF2], osd_t), Some((2.0, mul_a(FOCUS_RING, osd_t))));
                dl.image(sb_key, sx, sy, sw, sh, 10.0);
            } else if is_scrubbing && w.info.storyboard.is_some() {
                dl.rounded_rect(sx - 3.0, sy - 3.0, sw + 6.0, sh + 6.0, 12.0, mul_a([0x14, 0x14, 0x18, 0xEA], osd_t), Some((2.0, mul_a([0xFF, 0xFF, 0xFF, 0x60], osd_t))));
                let lt = fmt_time(display_secs);
                let ltw = measure_text(&lt, 26.0, true);
                dl.text(sx + (sw - ltw) * 0.5, sy + sh * 0.5 - 14.0, 26.0, mul_a(TEXT_SECONDARY, osd_t), true, &lt);
            }
            dl.rounded_rect(px, py, pw, ph, 12.0, mul_a([0x18, 0x18, 0x18, 0xF5], osd_t), Some((1.0, mul_a([0xFF, 0xFF, 0xFF, 0x2A], osd_t))));
            dl.text_clipped(px + 14.0, py + 7.0, 20.0, mul_a(TEXT_PRIMARY, osd_t), true, &pill_txt, pw - 28.0);
        }
        } // end if !upnext_open && up_t < 0.25

        let pd = extra.panel_data.as_ref();
        let is_liked = pd.map(|p| p.is_liked).unwrap_or(false);
        let is_disliked = pd.map(|p| p.is_disliked).unwrap_or(false);
        let is_wl = pd.map(|p| p.is_watch_later).unwrap_or(false);
        let is_subbed = extra.is_channel_subscribed;
        let ctrl_alpha = (osd_t * (1.0 - up_t * 0.92)).clamp(0.0, 1.0);
        let ctrl_cy = 784.0 + slide_y - up_t * 64.0;
        let focus_pop_raw = extra.anim.map(|a| a.focus_pop).unwrap_or(1.0).clamp(0.0, 1.0);
        let btn_pop = crate::animation::ease_out_back(focus_pop_raw);

        if ctrl_alpha > 0.02 {
            let glass_bg = mul_a([0x21, 0x21, 0x21, 188], ctrl_alpha);
            let glass_stroke = Some((1.5, mul_a([0xFF, 0xFF, 0xFF, 44], ctrl_alpha)));

            // Button 0: Channel circular avatar button (official YouTube TV left edge)
            let ch_foc = matches!(nav.focus, FocusZone::PlayerControls { button: 0 });
            let ch_r = 29.0 + if ch_foc { 3.5 * btn_pop } else { 0.0 };
            let ch_cx = 84.0 + 29.0;
            if ch_foc {
                dl.circle(ch_cx, ctrl_cy, ch_r + 3.5, mul_a(FOCUS_RING, ctrl_alpha));
            }
            dl.circle(ch_cx, ctrl_cy, ch_r, mul_a(account_avatar_color(0, &w.info.channel_name), ctrl_alpha));
            let ch_initial: String = w.info.channel_name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
            let init_w = measure_text(&ch_initial, 24.0, true);
            dl.text(ch_cx - init_w * 0.5, ctrl_cy - 13.0, 24.0, mul_a(TEXT_PRIMARY, ctrl_alpha), true, ch_initial);
            if w.info.channel_avatar_url.is_some() {
                if let Some(ref cid) = w.info.channel_id {
                    dl.image(format!("av:{}", cid), ch_cx - ch_r, ctrl_cy - ch_r, ch_r * 2.0, ch_r * 2.0, ch_r);
                }
            }
            if ch_foc {
                let ch_tip = if w.info.channel_name.is_empty() { "Канал" } else { w.info.channel_name.as_str() };
                let tip_w = (measure_text(ch_tip, 19.0, true) + 28.0).min(280.0);
                let tip_x = (ch_cx - tip_w * 0.5).max(60.0);
                let tip_y = ctrl_cy + 38.0 + (1.0 - focus_pop_raw) * 6.0;
                let tip_a = ctrl_alpha * focus_pop_raw;
                dl.rounded_rect(tip_x, tip_y, tip_w, 34.0, 17.0, mul_a(BG_TOAST, tip_a), None);
                dl.text_clipped(tip_x + 14.0, tip_y + 7.0, 19.0, mul_a(TEXT_PRIMARY, tip_a), true, ch_tip, tip_w - 28.0);
            }

            let desc_foc = matches!(nav.focus, FocusZone::PlayerControls { button: 1 });
            let desc_pad = if desc_foc { 3.0 * btn_pop } else { 0.0 };
            let desc_w = 186.0;
            let desc_h = 58.0;
            let desc_x = 84.0 + 58.0 + 14.0;
            dl.rounded_rect(desc_x - desc_pad, ctrl_cy - desc_h * 0.5 - desc_pad * 0.6, desc_w + desc_pad * 2.0, desc_h + desc_pad * 1.2, 29.0,
                if desc_foc { mul_a(BG_CHIP_ACTIVE, ctrl_alpha) } else { glass_bg },
                if desc_foc { Some((3.0, mul_a(FOCUS_RING, ctrl_alpha))) } else { glass_stroke });
            let d_tw = measure_text("Описание", 23.0, true);
            dl.text(desc_x + (desc_w - d_tw) * 0.5, ctrl_cy - 12.0, 23.0, mul_a(if desc_foc { TEXT_ON_LIGHT } else { TEXT_PRIMARY }, ctrl_alpha), true, "Описание");

            let sub_foc = matches!(nav.focus, FocusZone::PlayerControls { button: 2 });
            let sub_pad = if sub_foc { 3.0 * btn_pop } else { 0.0 };
            let sub_lbl = if is_subbed { "Вы подписаны" } else { "Подписаться" };
            let sub_w = (measure_text(sub_lbl, 23.0, true) + 56.0).max(216.0);
            let sub_x = desc_x + desc_w + 14.0;
            dl.rounded_rect(sub_x - sub_pad, ctrl_cy - desc_h * 0.5 - sub_pad * 0.6, sub_w + sub_pad * 2.0, desc_h + sub_pad * 1.2, 29.0,
                if sub_foc { mul_a(BG_CHIP_ACTIVE, ctrl_alpha) } else { glass_bg },
                if sub_foc { Some((3.0, mul_a(FOCUS_RING, ctrl_alpha))) } else { glass_stroke });
            let s_tw = measure_text(sub_lbl, 23.0, true);
            dl.text(sub_x + (sub_w - s_tw) * 0.5, ctrl_cy - 12.0, 23.0, mul_a(if sub_foc { TEXT_ON_LIGHT } else { TEXT_PRIMARY }, ctrl_alpha), true, sub_lbl);

            let prev_foc = matches!(nav.focus, FocusZone::PlayerControls { button: 3 });
            let play_foc = matches!(nav.focus, FocusZone::PlayerControls { button: 4 });
            let next_foc = matches!(nav.focus, FocusZone::PlayerControls { button: 5 });

            let prev_cx = 864.0;
            let prev_r = 30.0 + if prev_foc { 3.5 * btn_pop } else { 0.0 };
            if prev_foc { dl.circle(prev_cx, ctrl_cy, prev_r + 3.5, mul_a(FOCUS_RING, ctrl_alpha)); }
            dl.circle(prev_cx, ctrl_cy, prev_r, if prev_foc { mul_a(BG_CHIP_ACTIVE, ctrl_alpha) } else { glass_bg });
            dl.icon(IconKind::Prev, prev_cx, ctrl_cy, 28.0, mul_a(if prev_foc { TEXT_ON_LIGHT } else { TEXT_PRIMARY }, ctrl_alpha));

            let play_cx = 960.0;
            let play_r = 42.0 + if play_foc { 4.0 * btn_pop } else { 0.0 };
            if play_foc { dl.circle(play_cx, ctrl_cy, play_r + 5.0, mul_a([0xFF, 0xFF, 0xFF, 80], ctrl_alpha)); }
            dl.circle(play_cx, ctrl_cy, play_r, if play_foc { mul_a(BG_CHIP_ACTIVE, ctrl_alpha) } else { glass_bg });
            dl.icon(if w.is_paused { IconKind::Play } else { IconKind::Pause }, play_cx, ctrl_cy, 38.0, mul_a(if play_foc { TEXT_ON_LIGHT } else { TEXT_PRIMARY }, ctrl_alpha));

            let next_cx = 1056.0;
            let next_r = 30.0 + if next_foc { 3.5 * btn_pop } else { 0.0 };
            if next_foc { dl.circle(next_cx, ctrl_cy, next_r + 3.5, mul_a(FOCUS_RING, ctrl_alpha)); }
            dl.circle(next_cx, ctrl_cy, next_r, if next_foc { mul_a(BG_CHIP_ACTIVE, ctrl_alpha) } else { glass_bg });
            dl.icon(IconKind::Next, next_cx, ctrl_cy, 28.0, mul_a(if next_foc { TEXT_ON_LIGHT } else { TEXT_PRIMARY }, ctrl_alpha));

            let cap_w = 486.0;
            let cap_h = 62.0;
            let cap_x = LOGICAL_WIDTH - 84.0 - cap_w;
            dl.rounded_rect(cap_x, ctrl_cy - cap_h * 0.5, cap_w, cap_h, 31.0, glass_bg, glass_stroke);

            let chat_lbl = if w.info.is_live { "Чат эфира" } else { "Комментарии" };
            let dislike_lbl = match extra.ryd_dislikes_text {
                Some(c) if !c.is_empty() && is_disliked => format!("Не нравится ✓ ({})", c),
                Some(c) if !c.is_empty() => format!("Не нравится ({})", c),
                _ if is_disliked => "Не нравится ✓".to_string(),
                _ => "Не нравится".to_string(),
            };
            let right_btns: [(usize, IconKind, &str, Option<Rgba>); 6] = [
                (6, IconKind::ThumbUp, if is_liked { "Нравится ✓" } else { "Нравится" }, if is_liked { Some(YT_RED) } else { None }),
                (7, IconKind::ThumbDown, &dislike_lbl, if is_disliked { Some(YT_RED) } else { None }),
                (8, IconKind::Subscriptions, chat_lbl, None),
                (9, IconKind::Subtitles, "Субтитры", if w.subtitles_enabled { Some(YT_RED) } else { None }),
                (10, IconKind::Playlist, if is_wl { "В списке ✓" } else { "Сохранить" }, if is_wl { Some(YT_RED) } else { None }),
                (11, IconKind::Settings, "Настройки", None),
            ];

            for (idx, &(btn_id, icon, tip, active_ind)) in right_btns.iter().enumerate() {
                let bx = cap_x + 48.0 + (idx as f32) * 78.0;
                let focused = matches!(nav.focus, FocusZone::PlayerControls { button } if button == btn_id);
                if focused {
                    dl.circle(bx, ctrl_cy, 24.0 + 3.5 * btn_pop, mul_a(BG_CHIP_ACTIVE, ctrl_alpha));
                }
                dl.icon(icon, bx, ctrl_cy, 26.0, mul_a(if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY }, ctrl_alpha));
                if let Some(ind) = active_ind {
                    dl.rounded_rect(bx - 10.0, ctrl_cy + 19.0, 20.0, 3.0, 1.5, mul_a(ind, ctrl_alpha), None);
                }
                if focused {
                    let tw = measure_text(tip, 19.0, true);
                    let pw = tw + 28.0;
                    let px = (bx - pw * 0.5).clamp(cap_x - 40.0, LOGICAL_WIDTH - 48.0 - pw);
                    let py = ctrl_cy + 38.0 + (1.0 - focus_pop_raw) * 6.0;
                    let tip_a = ctrl_alpha * focus_pop_raw;
                    dl.rounded_rect(px, py, pw, 34.0, 17.0, mul_a(BG_TOAST, tip_a), None);
                    dl.text(px + 14.0, py + 7.0, 19.0, mul_a(TEXT_PRIMARY, tip_a), true, tip);
                }
            }
        }

        // Unified smoothly-scrolling "Далее и похожие видео" shelf (peeks below OSD, lifts with Home-style animations)
        if !w.info.related_videos.is_empty() && (osd_t > 0.15 || up_t > 0.02) {
            let s = strings(cfg.language);
            let up_idx = pd.map(|p| p.up_next_idx).unwrap_or(0);
            let up_scroll = extra.anim.map(|a| a.up_next_scroll_x).unwrap_or(0.0);
            let up_pop = extra.anim.map(|a| a.up_next_focus_pop).unwrap_or(1.0);
            crate::panels::draw_up_next_shelf(
                dl,
                &w.info.related_videos,
                up_idx,
                osd_t,
                up_t,
                up_scroll,
                up_pop,
                s.badge_live,
                s.badge_mix,
            );
        }

        if let Some(pd) = pd {
            let p_slide = extra.anim.map(|a| a.panel_slide).unwrap_or(if pd.panel != crate::panels::PlayerPanel::None { 1.0 } else { 0.0 });
            let p_pop = extra.anim.map(|a| a.panel_focus_pop).unwrap_or(1.0);
            if pd.panel != crate::panels::PlayerPanel::None || p_slide > 0.02 {
                crate::panels::draw_player_panel(dl, w.info, cfg, pd, p_slide, p_pop);
            }
            if let Some(secs) = pd.autoplay_countdown {
                if let Some(next_v) = pd.autoplay_next_video.or_else(|| w.info.related_videos.first()) {
                    crate::panels::draw_autoplay_countdown(dl, next_v, secs, pd.autoplay_focus_btn, pd.autoplay_progress);
                }
            }
        }
    }

    fn draw_settings_screen(dl: &mut DrawList, nav: &NavigationState, cfg: &AppConfig, extra: &FrameExtra<'_>) {
        let left = if nav.rail_expanded { RAIL_EXPANDED_W + 32.0 } else { CONTENT_LEFT + 32.0 };
        let is_ru = cfg.language.code() == "ru";
        draw_top_brand(dl);
        dl.text(left, 54.0, 42.0, TEXT_PRIMARY, true, "Настройки");

        // 3 YouTube TV pill tabs: Основные | Анимации | SponsorBlock
        let tab_defs: [(&str, f32, f32); 3] = [
            ("Основные", left, 200.0),
            ("Анимации", left + 216.0, 200.0),
            ("SponsorBlock", left + 432.0, 232.0),
        ];
        for (ti, &(label, tx, tw)) in tab_defs.iter().enumerate() {
            let active = nav.settings_tab == ti;
            let bg = if active { BG_CHIP_ACTIVE } else { BG_SURFACE };
            let fg = if active { TEXT_ON_LIGHT } else { TEXT_SECONDARY };
            dl.rounded_rect(tx, 112.0, tw, 44.0, 22.0, bg, None);
            dl.text(tx + 24.0, 122.0, 22.0, fg, true, label);
        }
        dl.text(left + 686.0, 124.0, 18.0, TEXT_MUTED, false, "◄ ► переключение вкладок");

        let qual_desc = if cfg.max_video_height == 0 {
            "Макс. разрешение: Авто (Hardware Starfish H.264/VP9)".to_string()
        } else {
            format!("Макс. разрешение: {}p (Hardware Starfish H.264/VP9)", cfg.max_video_height)
        };
        let sub_desc = format!(
            "{} • {}% • {} / фон {} ({}%)",
            if cfg.subtitles.enabled_by_default { "Включены" } else { "Выключены" },
            (cfg.subtitles.font_scale * 100.0).round() as i32,
            cfg.subtitles.text_color_name(),
            cfg.subtitles.bg_color_name(),
            (cfg.subtitles.bg_opacity * 100.0).round() as i32,
        );
        let lang_desc = format!("{} ({})", if is_ru { "Русский" } else { "English" }, cfg.region_code);
        let about_desc = format!(
            "RustTube v{} • {} • Кэш {} МБ",
            option_env!("RUSTTUBE_APP_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")),
            if extra.backend_name.is_empty() { "Starfish Media APIs (Hardware)" } else { extra.backend_name },
            cfg.texture_cache_mb
        );
        let acc_desc = extra
            .account_name
            .map(|a| format!("Выполнен вход: {} (нажмите OK для смены аккаунта)", a))
            .unwrap_or_else(|| "Нажмите OK для выбора аккаунта или входа через youtube.com/activate".into());
        let autoplay_desc = if cfg.autoplay_next {
            "Включено — переход к следующему видео через 5 сек."
        } else {
            "Выключено (нажмите OK)"
        };

        let focused_idx = match nav.focus {
            FocusZone::SettingsList { index } => index,
            _ => 0,
        };
        let list_focused = matches!(nav.focus, FocusZone::SettingsList { .. });

        let mut detail_icon = IconKind::Settings;
        let mut detail_title = String::new();
        let mut detail_status = String::new();
        let mut detail_body = String::new();

        let qual_badge = if cfg.max_video_height == 0 {
            "Авто".to_string()
        } else {
            format!("{}p", cfg.max_video_height)
        };
        let codec_badge = cfg.preferred_codec.label_ru();
        let fps_badge = format!("{} fps", cfg.max_video_fps);
        let speed_badge = if (cfg.default_playback_speed - 1.0).abs() < 0.01 {
            "1.0x".to_string()
        } else {
            format!("{:.2}x", cfg.default_playback_speed)
        };
        let sub_lang_badge = cfg.subtitles.preferred_language.to_uppercase();
        if nav.settings_tab == 0 {
            let items: [(IconKind, &str, &str, &str); 19] = [
                (IconKind::User, "Аккаунт YouTube", &acc_desc, if extra.account_name.is_some() { "Вход выполнен" } else { "Гость" }),
                (IconKind::Shield, "SponsorBlock", if cfg.sponsorblock.enabled { "Автопропуск спонсоров, интро и аутро (см. вкладку SponsorBlock)" } else { "Выключен (нажмите OK или перейдите во вкладку SponsorBlock)" }, if cfg.sponsorblock.enabled { "Вкл" } else { "Выкл" }),
                (IconKind::Shield, "Блокировка рекламы", "Включена постоянно: рекламные слоты удаляются на уровне InnerTube API", "Всегда вкл"),
                (IconKind::Settings, "Качество видео", &qual_desc, &qual_badge),
                (IconKind::Subtitles, "Субтитры", &sub_desc, if cfg.subtitles.enabled_by_default { "Вкл" } else { "Выкл" }),
                (IconKind::Search, "Язык и регион", &lang_desc, if is_ru { "RU" } else { "EN" }),
                (IconKind::Next, "Автовоспроизведение", autoplay_desc, if cfg.autoplay_next { "Вкл" } else { "Выкл" }),
                (IconKind::Library, "История и кэш", "Нажмите OK для очистки локальной истории просмотра на этом ТВ", "Очистить"),
                (IconKind::YoutubeBadge, "О приложении / Выход", &about_desc, option_env!("RUSTTUBE_APP_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))),
                (IconKind::Settings, "Продление DevMode", if cfg.devmode_renew_url.is_empty() { "Автоматическое продление сессии LG Developer Mode (нажмите OK для QR)" } else { "Активно — автопродление сессии LG DevMode настроено" }, if cfg.devmode_renew_url.is_empty() { "Настроить" } else { "Активно" }),
                (IconKind::Play, "Связь по ТВ-коду", if cfg.lounge_screen_id.is_empty() { "Нажмите OK для привязки телефона (YouTube Cast)" } else { "Готово (нажмите OK, чтобы показать ТВ-код)" }, if cfg.lounge_screen_id.is_empty() { "ТВ-код" } else { "Готово" }),
                (IconKind::Search, "Веб-пульт и логи", if cfg.web_remote_enabled { "Веб-пульт на порту 8765 + просмотр и скачивание логов (/logs)" } else { "Выключен (нажмите OK для запуска веб-пульта)" }, if cfg.web_remote_enabled { "Порт 8765" } else { "Выкл" }),
                (IconKind::Settings, "Адаптивное качество (ABR)", if cfg.abr_enabled { "Включено — автоматическое понижение разрешения при слабой сети" } else { "Выключено (нажмите OK)" }, if cfg.abr_enabled { "Вкл" } else { "Выкл" }),
                (IconKind::ThumbDown, "Return YouTube Dislike", if cfg.ryd_enabled { "Включено — отображение счётчика дизлайков в плеере и описании" } else { "Выключено (нажмите OK)" }, if cfg.ryd_enabled { "Вкл" } else { "Выкл" }),
                (IconKind::Play, "DeArrow (без кликбейта)", if cfg.dearrow_enabled { "Включено — замена кликбейтных заголовков на точные от сообщества" } else { "Выключено (нажмите OK)" }, if cfg.dearrow_enabled { "Вкл" } else { "Выкл" }),
                (IconKind::Settings, "Кодек видео", "Предпочитаемый видеокодек для аппаратного декодера Starfish (Авто / H.264 / VP9)", codec_badge),
                (IconKind::Play, "Макс. частота кадров", "Ограничение FPS потока (30 fps снижает нагрузку на Mali-450 / webOS 3.5)", &fps_badge),
                (IconKind::Next, "Скорость по умолчанию", "Сохранённая скорость воспроизведения, применяемая при открытии новых видео", &speed_badge),
                (IconKind::Subtitles, "Язык субтитров", "Предпочитаемый язык дорожки субтитров (RU / EN / UK / DE / ES / FR / JA)", &sub_lang_badge),
            ];

            if let Some(&(ic, ti, de, st)) = items.get(focused_idx) {
                detail_icon = ic;
                detail_title = ti.to_string();
                detail_status = st.to_string();
                detail_body = de.to_string();
            }

            let scroll_off = focused_idx.saturating_sub(6);
            for (vis_i, &(icon, title, desc, badge)) in items.iter().skip(scroll_off).take(7).enumerate() {
                let i = scroll_off + vis_i;
                let focused = focused_idx == i && list_focused;
                let y = 176.0 + (vis_i as f32) * 108.0;
                let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
                let fg1 = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                let fg2 = if focused { [0x33, 0x33, 0x33, 0xFF] } else { TEXT_SECONDARY };
                dl.rounded_rect(left, y, 1080.0, 88.0, 16.0, bg, None);
                dl.icon(icon, left + 38.0, y + 44.0, 26.0, fg1);
                dl.text(left + 72.0, y + 18.0, 26.0, fg1, true, title);
                dl.text_clipped(left + 72.0, y + 51.0, 20.0, fg2, false, desc, 820.0);
                let bw = measure_text(badge, 20.0, true) + 28.0;
                let bx = left + 1080.0 - 24.0 - bw;
                let badge_bg = if focused { [0xEA, 0xEA, 0xEA, 0xFF] } else { [0xFF, 0xFF, 0xFF, 0x16] };
                dl.rounded_rect(bx, y + 25.0, bw, 38.0, 19.0, badge_bg, None);
                dl.text(bx + 14.0, y + 34.0, 20.0, fg1, true, badge);
            }
        } else if nav.settings_tab == 1 {
            let anim_items: [(&str, &str, bool); 5] = [
                ("Все анимации интерфейса", "Главный переключатель плавности всех элементов интерфейса", cfg.anim_ui),
                ("Появление интерфейса плеера (OSD)", "Плавное появление и скрытие панели плеера и ленты рекомендаций", cfg.anim_player_osd),
                ("Анимация субтитров", "Плавный переход строк субтитров при смене реплик", cfg.anim_subtitles),
                ("Анимация боковых панелей", "Плавный выезд боковых панелей настроек, описания и «Далее»", cfg.anim_panels),
                ("Плавная прокрутка и фокус", "Плавная прокрутка лент, карточек видео и левого меню", cfg.anim_focus),
            ];
            if let Some(&(ti, de, on)) = anim_items.get(focused_idx) {
                detail_icon = IconKind::Play;
                detail_title = ti.to_string();
                detail_status = if on { "Включено".into() } else { "Выключено".into() };
                detail_body = de.to_string();
            }
            for (i, &(title, desc, on)) in anim_items.iter().enumerate() {
                let y = 176.0 + (i as f32) * 108.0;
                let focused = focused_idx == i && list_focused;
                let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
                let fg1 = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                let fg2 = if focused { [0x33, 0x33, 0x33, 0xFF] } else { TEXT_SECONDARY };
                dl.rounded_rect(left, y, 1080.0, 88.0, 16.0, bg, None);
                dl.text(left + 28.0, y + 18.0, 27.0, fg1, true, title);
                dl.text_clipped(left + 28.0, y + 50.0, 21.0, fg2, false, desc, 840.0);
                draw_settings_toggle(dl, left + 1080.0 - 28.0 - 64.0, y, on, focused, fg2);
            }
        } else {
            let total_rows = 3 + crate::panels::SB_CATS.len();
            let scroll_off = focused_idx.saturating_sub(6);

            detail_icon = IconKind::Shield;
            if focused_idx == 0 {
                detail_title = "SponsorBlock".into();
                detail_status = if cfg.sponsorblock.enabled { "Включён".into() } else { "Выключен".into() };
                detail_body = "Краудсорсинговый пропуск спонсорских интеграций, саморекламы, интро, аутро и других сегментов YouTube.".into();
            } else if focused_idx == 1 {
                detail_title = "Маркеры на таймлайне".into();
                detail_status = if cfg.sponsorblock.show_seekbar_markers { "Включены".into() } else { "Выключены".into() };
                detail_body = "Отображает цветные полосы сегментов SponsorBlock прямо на шкале прогресса плеера.".into();
            } else if focused_idx == 2 {
                detail_title = "Уведомления о пропуске".into();
                detail_status = if cfg.sponsorblock.show_skip_toast { "Включены".into() } else { "Выключены".into() };
                detail_body = "Показывает краткое уведомление в верхней части экрана при автоматическом пропуске сегмента.".into();
            } else if let Some(&(cat, label, _)) = crate::panels::SB_CATS.get(focused_idx - 3) {
                let act = cfg.sponsorblock.categories.get(cat).copied().unwrap_or(rusttube_core::config::SponsorAction::Off);
                detail_title = label.to_string();
                detail_status = act.label_ru().to_string();
                detail_body = format!(
                    "Категория «{}». Нажмите OK, чтобы переключить действие: Автопропуск → Кнопка пропуска → Без звука → Выкл.",
                    cat
                );
            }

            for vis_i in 0..7 {
                let idx = scroll_off + vis_i;
                if idx >= total_rows { break; }
                let y = 176.0 + (vis_i as f32) * 108.0;
                let focused = focused_idx == idx && list_focused;
                let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
                let fg1 = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                let fg2 = if focused { [0x33, 0x33, 0x33, 0xFF] } else { TEXT_SECONDARY };
                dl.rounded_rect(left, y, 1080.0, 88.0, 16.0, bg, None);
                if idx == 0 {
                    dl.icon(IconKind::Shield, left + 38.0, y + 44.0, 26.0, fg1);
                    dl.text(left + 72.0, y + 18.0, 26.0, fg1, true, "Включить SponsorBlock");
                    dl.text(left + 72.0, y + 51.0, 20.0, fg2, false, "Главный переключатель пропуска сегментов");
                    draw_settings_toggle(dl, left + 1080.0 - 28.0 - 64.0, y, cfg.sponsorblock.enabled, focused, fg2);
                } else if idx == 1 {
                    dl.text(left + 28.0, y + 18.0, 26.0, fg1, true, "Маркеры на таймлайне");
                    dl.text(left + 28.0, y + 51.0, 20.0, fg2, false, "Показывать цветные отрезки сегментов на полосе прокрутки");
                    draw_settings_toggle(dl, left + 1080.0 - 28.0 - 64.0, y, cfg.sponsorblock.show_seekbar_markers, focused, fg2);
                } else if idx == 2 {
                    dl.text(left + 28.0, y + 18.0, 26.0, fg1, true, "Уведомления о пропуске");
                    dl.text(left + 28.0, y + 51.0, 20.0, fg2, false, "Показывать всплывающее уведомление после пропуска");
                    draw_settings_toggle(dl, left + 1080.0 - 28.0 - 64.0, y, cfg.sponsorblock.show_skip_toast, focused, fg2);
                } else {
                    let (cat, title, dot_col) = crate::panels::SB_CATS[idx - 3];
                    let act = cfg.sponsorblock.categories.get(cat).copied().unwrap_or(rusttube_core::config::SponsorAction::Off);
                    dl.circle(left + 36.0, y + 44.0, 9.0, dot_col);
                    dl.text(left + 60.0, y + 18.0, 26.0, fg1, true, title);
                    dl.text(left + 60.0, y + 51.0, 20.0, fg2, false, format!("Категория: {} • нажмите OK для смены режима", cat));
                    let lbl = act.label_ru();
                    let bw = measure_text(lbl, 20.0, true) + 28.0;
                    let bx = left + 1080.0 - 24.0 - bw;
                    let badge_bg = if focused { [0xEA, 0xEA, 0xEA, 0xFF] } else { [0xFF, 0xFF, 0xFF, 0x16] };
                    dl.rounded_rect(bx, y + 25.0, bw, 38.0, 19.0, badge_bg, None);
                    dl.text(bx + 14.0, y + 34.0, 20.0, fg1, true, lbl);
                }
            }
        }

        // Right-hand YouTube TV Master-Detail Preview Card
        if !nav.rail_expanded {
            let dx = left + 1112.0;
            let dw = LOGICAL_WIDTH - dx - 44.0;
            if dw >= 380.0 {
                let dy = 176.0;
                let dh = 736.0;
                dl.rounded_rect(dx, dy, dw, dh, 20.0, [0x16, 0x16, 0x16, 0xFF], Some((1.5, DIVIDER)));
                dl.circle(dx + 56.0, dy + 60.0, 30.0, [0x26, 0x26, 0x26, 0xFF]);
                dl.icon(detail_icon, dx + 56.0, dy + 60.0, 28.0, TEXT_PRIMARY);
                dl.text_clipped(dx + 28.0, dy + 112.0, 30.0, TEXT_PRIMARY, true, &detail_title, dw - 56.0);
                if !detail_status.is_empty() {
                    let sw = measure_text(&detail_status, 20.0, true) + 28.0;
                    dl.rounded_rect(dx + 28.0, dy + 158.0, sw, 36.0, 18.0, [0x2A, 0x2A, 0x2A, 0xFF], None);
                    dl.text(dx + 42.0, dy + 166.0, 20.0, TEXT_PRIMARY, true, &detail_status);
                }
                let mut words = detail_body.split_whitespace();
                let mut lines: Vec<String> = Vec::new();
                let mut cur = String::new();
                for w in &mut words {
                    if cur.chars().count() + w.chars().count() + 1 > 34 && !cur.is_empty() {
                        lines.push(std::mem::take(&mut cur));
                        if lines.len() >= 8 { break; }
                    }
                    if !cur.is_empty() { cur.push(' '); }
                    cur.push_str(w);
                }
                if !cur.is_empty() && lines.len() < 8 { lines.push(cur); }
                for (li, line) in lines.iter().enumerate() {
                    dl.text(dx + 28.0, dy + 220.0 + li as f32 * 30.0, 21.0, TEXT_SECONDARY, false, line);
                }

                let ly = dy + dh - 170.0;
                dl.rounded_rect(dx + 28.0, ly - 16.0, dw - 56.0, 1.5, 0.0, DIVIDER, None);
                if nav.settings_tab == 2 {
                    dl.text(dx + 28.0, ly, 19.0, TEXT_PRIMARY, true, "Режимы обработки:");
                    dl.text(dx + 28.0, ly + 32.0, 17.0, TEXT_SECONDARY, false, "• Автопропуск — мгновенный переход");
                    dl.text(dx + 28.0, ly + 58.0, 17.0, TEXT_SECONDARY, false, "• Кнопка пропуска — запрос OK на экране");
                    dl.text(dx + 28.0, ly + 84.0, 17.0, TEXT_SECONDARY, false, "• Без звука — отключение звука сегмента");
                    dl.text(dx + 28.0, ly + 110.0, 17.0, TEXT_SECONDARY, false, "• Выкл. — сегмент не обрабатывается");
                } else {
                    dl.text(dx + 28.0, ly + 10.0, 19.0, TEXT_PRIMARY, true, "Управление");
                    dl.text(dx + 28.0, ly + 44.0, 18.0, TEXT_SECONDARY, false, "▲ ▼ — выбор параметра");
                    dl.text(dx + 28.0, ly + 74.0, 18.0, TEXT_SECONDARY, false, "OK — изменить или открыть");
                    dl.text(dx + 28.0, ly + 104.0, 18.0, TEXT_SECONDARY, false, "◄ ► — переключение вкладок");
                }
            }
        }

        if let Some(dc) = extra.device_code {
            draw_device_code_modal(dl, dc, is_ru);
        }
        if let Some(dm) = extra.devmode_modal {
            draw_devmode_modal(dl, dm);
        }
        if let Some(lm) = extra.lounge_modal {
            draw_lounge_modal(dl, lm);
        }
    }

    fn draw_settings_toggle(dl: &mut DrawList, sw_x: f32, y: f32, on: bool, focused: bool, fg2: [u8; 4]) {
        let state_str = if on { "Вкл" } else { "Выкл" };
        let st_w = measure_text(state_str, 22.0, true);
        let sw_y = y + 27.0;
        let sw_bg = if on {
            if focused { [0x0F, 0x0F, 0x0F, 0xFF] } else { BG_CHIP_ACTIVE }
        } else {
            if focused { [0xAA, 0xAA, 0xAA, 0xFF] } else { [0x44, 0x44, 0x44, 0xFF] }
        };
        let knob_col = if on {
            if focused { BG_CHIP_ACTIVE } else { TEXT_ON_LIGHT }
        } else {
            if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY }
        };
        let knob_cx = if on { sw_x + 64.0 - 17.0 } else { sw_x + 17.0 };
        dl.text(sw_x - 16.0 - st_w, y + 32.0, 22.0, fg2, true, state_str);
        dl.rounded_rect(sw_x, sw_y, 64.0, 34.0, 17.0, sw_bg, None);
        dl.circle(knob_cx, sw_y + 17.0, 13.0, knob_col);
    }

    fn fmt_time(secs: f64) -> String {
        let s = secs.max(0.0) as u64;
        let h = s / 3600;
        let m = (s % 3600) / 60;
        let sec = s % 60;
        if h > 0 { format!("{}:{:02}:{:02}", h, m, sec) } else { format!("{}:{:02}", m, sec) }
    }

    fn account_avatar_color(idx: usize, name: &str) -> Rgba {
        let palette: [Rgba; 6] = [
            [0x7E, 0x3A, 0xF2, 0xFF], // Official YouTube TV purple
            [0x15, 0x65, 0xC0, 0xFF],
            [0xC6, 0x28, 0x28, 0xFF],
            [0x2E, 0x7D, 0x32, 0xFF],
            [0xEF, 0x6C, 0x00, 0xFF],
            [0x00, 0x83, 0x8F, 0xFF],
        ];
        if idx == 0 {
            return palette[0];
        }
        let hash: usize = name.bytes().fold(idx, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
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
        assert_eq!(nav.focus, navigation::FocusZone::SidebarRail { index: 2 }); // Home is index 2 (0=Account, 1=Search, 2=Home)
        // Navigate up to Account (index 0) and open AccountPicker
        nav.handle_key(navigation::RemoteKey::Up, 3, &[4], 5);
        nav.handle_key(navigation::RemoteKey::Up, 3, &[4], 5);
        assert_eq!(nav.focus, navigation::FocusZone::SidebarRail { index: 0 });
        nav.handle_key(navigation::RemoteKey::Select, 3, &[4], 5);
        assert_eq!(nav.screen, navigation::ActiveScreen::AccountPicker);
    }

    #[test]
    fn test_sidebar_tab_switching() {
        let mut nav = navigation::NavigationState::default();
        nav.rail_expanded = true;
        nav.focus = navigation::FocusZone::SidebarRail { index: 6 }; // Gaming
        nav.handle_key(navigation::RemoteKey::Select, 0, &[], 9);
        assert_eq!(nav.screen, navigation::ActiveScreen::Browse(NavSection::Gaming));
        assert_eq!(nav.active_section, NavSection::Gaming);
        assert!(!nav.rail_expanded);
    }

    #[test]
    fn test_search_filter_suggestion_and_channel_up_guard() {
        let mut nav = navigation::NavigationState::default();
        nav.screen = navigation::ActiveScreen::Browse(NavSection::Search);
        nav.focus = navigation::FocusZone::SearchKeyboard { row: navigation::SEARCH_KB_ACTION_ROW, col: 1 };
        nav.handle_key(navigation::RemoteKey::Down, 3, &[4], 9);
        assert_eq!(nav.focus, navigation::FocusZone::SearchFilter { index: 1 });
        nav.handle_key(navigation::RemoteKey::Right, 3, &[4], 9);
        assert_eq!(nav.focus, navigation::FocusZone::SearchFilter { index: 2 });
        nav.handle_key(navigation::RemoteKey::Down, 3, &[4], 9);
        assert_eq!(nav.focus, navigation::FocusZone::SearchSuggestion { index: 0 });
        nav.handle_key(navigation::RemoteKey::Down, 3, &[4], 9);
        assert_eq!(nav.focus, navigation::FocusZone::SearchSuggestion { index: 1 });
        nav.handle_key(navigation::RemoteKey::Up, 3, &[4], 9);
        nav.handle_key(navigation::RemoteKey::Up, 3, &[4], 9);
        assert_eq!(nav.focus, navigation::FocusZone::SearchFilter { index: 0 });

        // Channel screen: Up from CategoryChips must stay on CategoryChips (no SearchBar)
        nav.screen = navigation::ActiveScreen::Channel;
        nav.focus = navigation::FocusZone::CategoryChips { index: 0 };
        nav.handle_key(navigation::RemoteKey::Up, 3, &[4], 9);
        assert_eq!(nav.focus, navigation::FocusZone::CategoryChips { index: 0 });
    }

    #[test]
    fn test_search_ru_keyboard_has_all_33_letters_and_123_switches() {
        let ru = navigation::search_key_rows(0, true);
        let flat_ru: Vec<&str> = ru.iter().flat_map(|r| r.iter().copied()).collect();
        for ch in [
            "А","Б","В","Г","Д","Е","Ё","Ж","З","И","Й","К","Л","М","Н","О","П",
            "Р","С","Т","У","Ф","Х","Ц","Ч","Ш","Щ","Ъ","Ы","Ь","Э","Ю","Я",
        ] {
            assert!(flat_ru.contains(&ch), "missing RU letter: {}", ch);
        }
        let num = navigation::search_key_rows(2, true);
        let flat_num: Vec<&str> = num.iter().flat_map(|r| r.iter().copied()).collect();
        assert!(flat_num.contains(&"EN"));
        assert!(flat_num.contains(&"RU"));
    }

    #[test]
    fn test_parse_description_timestamp() {
        assert_eq!(panels::parse_description_timestamp("00:00 Вступление"), Some(0.0));
        assert_eq!(panels::parse_description_timestamp("См. (12:34) — разбор"), Some(754.0));
        assert_eq!(panels::parse_description_timestamp("foo:bar 1:02:03 Финал"), Some(3723.0));
        assert_eq!(panels::parse_description_timestamp("Без таймкодов 12:99"), None);
    }

    #[test]
    fn test_qr_encode() {
        let (size, modules) = qr::encode(b"https://www.google.com/device").expect("QR encode");
        assert_eq!(size, 25);
        assert_eq!(modules.len(), 25 * 25);
    }

    #[test]
    fn test_independent_shelf_scroll_and_visual_slot_alignment() {
        use crate::navigation::{ActiveScreen, FocusZone, NavigationState, RemoteKey};
        let mut nav = NavigationState::default();
        let counts = [6usize, 6, 6];
        // Scroll right 4 times on shelf 0 -> card=4, scroll_x[0]=2 (visual slot 2)
        for _ in 0..4 {
            nav.handle_key(RemoteKey::Right, 0, &counts, 0);
        }
        assert_eq!(nav.focus, FocusZone::ShelfCard { shelf: 0, card: 4 });
        assert_eq!(nav.shelf_scroll_x(0), 2);

        // Move Down to shelf 1 (which has scroll_x[1]=0): visual slot 2 -> card=2, while shelf 0 keeps scroll_x[0]=2!
        nav.handle_key(RemoteKey::Down, 0, &counts, 0);
        assert_eq!(nav.focus, FocusZone::ShelfCard { shelf: 1, card: 2 });
        assert_eq!(nav.shelf_scroll_x(0), 2);
        assert_eq!(nav.shelf_scroll_x(1), 0);

        // Move Up back to shelf 0: visual slot 2 on shelf 0 (scroll_x[0]=2) -> restores card=4!
        nav.handle_key(RemoteKey::Up, 0, &counts, 0);
        assert_eq!(nav.focus, FocusZone::ShelfCard { shelf: 0, card: 4 });
        assert_eq!(nav.shelf_scroll_x(0), 2);

        // Open sidebar via Back and close via Right -> restores exact shelf 0, card 4!
        nav.handle_key(RemoteKey::Back, 0, &counts, 0);
        assert!(nav.rail_expanded);
        nav.handle_key(RemoteKey::Right, 0, &counts, 0);
        assert!(!nav.rail_expanded);
        assert_eq!(nav.focus, FocusZone::ShelfCard { shelf: 0, card: 4 });

        // Open Watch screen and pop back -> restores exact shelf 0, card 4!
        nav.push_screen(ActiveScreen::Watch);
        assert!(nav.pop_screen());
        assert_eq!(nav.focus, FocusZone::ShelfCard { shelf: 0, card: 4 });
    }
}

#[cfg(test)]
mod p1b_ui_tests {
    use super::*;
    use crate::font_atlas::measure_text;

    #[test]
    fn test_wrap_two_lines_panel_appends_ellipsis_on_overflow() {
        let long_title = "Очень длинное название плейлиста для вечернего прослушивания любимой музыки на телевизоре LG webOS 3.5";
        let max_w = 420.0;
        let (l1, l2) = panels::wrap_two_lines_panel(long_title, 32.0, true, max_w);
        assert!(!l1.is_empty(), "first line must not be empty");
        assert!(l2.ends_with('…'), "second line must end with ellipsis on overflow, got: {:?}", l2);
        assert!(
            measure_text(&l2, 32.0, true) <= max_w + 0.5,
            "second line width {} exceeds max_w {}",
            measure_text(&l2, 32.0, true),
            max_w
        );
    }
}

#[cfg(test)]
mod p2_ui_tests {
    use super::*;
    use crate::navigation::{FocusZone, NavigationState, RemoteKey};
    use crate::renderer::{DrawCmd, DrawList};
    use rusttube_core::models::{FeedPage, NavSection, Shelf, SubscribedChannel, VideoItem};

    #[test]
    fn test_home_has_no_searchbar_and_up_stays_on_chips_or_shelf0() {
        let mut nav = NavigationState::default();
        // With chips: Up from shelf 0 goes to CategoryChips, second Up stays on CategoryChips
        nav.handle_key(RemoteKey::Up, 3, &[4, 4], 0);
        assert_eq!(nav.focus, FocusZone::CategoryChips { index: 0 });
        nav.handle_key(RemoteKey::Up, 3, &[4, 4], 0);
        assert_eq!(nav.focus, FocusZone::CategoryChips { index: 0 });

        // Without chips: Up from shelf 0 stays on shelf 0 (never enters SearchBar)
        let mut nav2 = NavigationState::default();
        nav2.handle_key(RemoteKey::Up, 0, &[4, 4], 0);
        assert_eq!(nav2.focus, FocusZone::ShelfCard { shelf: 0, card: 0 });
    }

    #[test]
    fn test_cobalt_home_grid_fits_two_full_shelves_and_avatars() {
        assert_eq!(theme::CARD_W, 544.0);
        assert_eq!(theme::CARD_H, 306.0);
        assert_eq!(theme::CARD_GAP, 32.0);
        assert_eq!(theme::SHELF_STEP_Y, 500.0);
        // 3 full large cards fit on 1920x1080 without overflowing right edge
        let right_edge_3rd = theme::CONTENT_LEFT + 3.0 * theme::CARD_W + 2.0 * theme::CARD_GAP;
        assert!(right_edge_3rd <= theme::LOGICAL_WIDTH, "3rd card right edge {} exceeds 1920", right_edge_3rd);
        // 2nd shelf header & thumbnail start cleanly inside 1080p viewport
        let shelf2_bottom = 116.0 + theme::SHELF_STEP_Y + 44.0 + theme::CARD_H;
        assert!(shelf2_bottom <= theme::LOGICAL_HEIGHT);

        let mut dl = DrawList::default();
        let nav = NavigationState::default();
        let cfg = AppConfig::default();
        let mk = |id: &str, cid: &str| VideoItem {
            video_id: id.into(),
            title: "Длинное название видео для проверки переноса в две строки на ТВ".into(),
            channel_name: "Канал Тест".into(),
            channel_id: Some(cid.into()),
            channel_avatar_url: Some("https://yt3.ggpht.com/av.jpg".into()),
            thumbnail_url: "https://i.ytimg.com/vi/x/hqdefault.jpg".into(),
            duration_text: Some("10:00".into()),
            duration_secs: Some(600),
            views_text: Some("100 тыс. просмотров".into()),
            published_text: Some("1 день назад".into()),
            is_live: false,
            is_short: false,
            is_mix: false,
            playlist_id: None,
            watched_progress: 0.0,
            badges: Vec::new(),
            feedback_token: None,
        };
        let feed = FeedPage {
            chips: vec![rusttube_core::models::CategoryChip { title: "Все".into(), browse_params: None, selected: true }],
            shelves: vec![
                Shelf { id: "s1".into(), title: "Полка 1".into(), subtitle: None, items: vec![mk("v1", "UC1"), mk("v2", "UC2"), mk("v3", "UC3"), mk("v4", "UC4")], continuation_token: None },
                Shelf { id: "s2".into(), title: "Полка 2".into(), subtitle: None, items: vec![mk("v5", "UC5"), mk("v6", "UC6")], continuation_token: None },
            ],
            subscribed_channels: vec![],
            continuation_token: None,
        };
        screens::build_frame(&mut dl, &nav, &cfg, &feed, "", None, &screens::FrameExtra::default());
        let has_av = dl.commands.iter().any(|c| matches!(c, DrawCmd::Image { key, .. } if key == "av:UC1"));
        assert!(has_av, "Home video card must draw circular channel avatar av:<cid>");
        let has_search_pill = dl.commands.iter().any(|c| matches!(c, DrawCmd::Text { text, .. } if text == "Поиск на YouTube"));
        assert!(!has_search_pill, "Home screen must not draw top SearchBar pill");
    }

    #[test]
    fn test_subscriptions_channel_strip_and_shorts_five_buttons() {
        let mut dl = DrawList::default();
        let nav = NavigationState {
            active_section: NavSection::Subscriptions,
            screen: navigation::ActiveScreen::Browse(NavSection::Subscriptions),
            ..NavigationState::default()
        };
        let cfg = AppConfig::default();
        let feed = FeedPage {
            chips: vec![],
            shelves: vec![],
            subscribed_channels: vec![
                SubscribedChannel { channel_id: "UC_A".into(), name: "Канал Альфа".into(), avatar_url: Some("https://yt3.ggpht.com/a.jpg".into()) },
                SubscribedChannel { channel_id: "UC_B".into(), name: "Канал Бета".into(), avatar_url: None },
            ],
            continuation_token: None,
        };
        screens::build_frame(&mut dl, &nav, &cfg, &feed, "", None, &screens::FrameExtra::default());
        assert!(dl.commands.iter().any(|c| matches!(c, DrawCmd::Image { key, .. } if key == "av:UC_A")));

        // Shorts 5-button stack + progress bar
        let mut dl_s = DrawList::default();
        let item = VideoItem {
            video_id: "sh1".into(),
            title: "Короткое видео Shorts".into(),
            channel_name: "Автор".into(),
            channel_id: Some("UC_S".into()),
            channel_avatar_url: Some("https://yt3.ggpht.com/s.jpg".into()),
            thumbnail_url: String::new(),
            duration_text: None,
            duration_secs: Some(60),
            views_text: Some("120 тыс. просмотров".into()),
            published_text: None,
            is_live: false,
            is_short: true,
            is_mix: false,
            playlist_id: None,
            watched_progress: 0.0,
            badges: Vec::new(),
            feedback_token: None,
        };
        panels::draw_shorts_overlay(&mut dl_s, &item, 0, 5, true, false, false, false, 15.0, 60.0, Some(2));
        for lbl in ["Нравится", "Не нравится", "Комментарии", "Субтитры", "Канал"] {
            assert!(
                dl_s.commands.iter().any(|c| matches!(c, DrawCmd::Text { text, .. } if text == lbl)),
                "Shorts overlay missing button label: {}",
                lbl
            );
        }
    }

    #[test]
    fn test_format_video_stats_never_emits_double_or_trailing_bullets() {
        assert_eq!(format_video_stats(Some("120 тыс. просмотров"), Some("2 дня назад")), "120 тыс. просмотров • 2 дня назад");
        assert_eq!(format_video_stats(Some("120 тыс. просмотров"), None), "120 тыс. просмотров");
        assert_eq!(format_video_stats(Some("120 тыс. просмотров"), Some("")), "120 тыс. просмотров");
        assert_eq!(format_video_stats(Some("120 тыс. просмотров"), Some(" • ")), "120 тыс. просмотров");
        assert_eq!(format_video_stats(Some("120 тыс. просмотров • "), Some("• 2 дня назад")), "120 тыс. просмотров • 2 дня назад");
        assert_eq!(format_video_stats(Some("  •  "), Some("   ")), "");
        assert_eq!(format_video_stats(None, Some("3 часа назад")), "3 часа назад");
    }
}
