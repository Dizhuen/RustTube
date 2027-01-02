//! Localization matching official YouTube for TV strings in Russian and English.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language { Ru, En }

impl Language {
    pub fn code(self) -> &'static str {
        match self { Language::Ru => "ru", Language::En => "en" }
    }
    pub fn from_code(code: &str) -> Self {
        if code.to_lowercase().starts_with("en") { Language::En } else { Language::Ru }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Strings {
    pub nav_search: &'static str, pub nav_home: &'static str, pub nav_shorts: &'static str,
    pub nav_subscriptions: &'static str, pub nav_library: &'static str,
    pub nav_gaming: &'static str, pub nav_music: &'static str, pub nav_sports: &'static str,
    pub nav_settings: &'static str, pub chip_all: &'static str, pub chip_music: &'static str,
    pub chip_gaming: &'static str, pub chip_live: &'static str, pub chip_mixes: &'static str,
    pub chip_recent: &'static str, pub badge_live: &'static str, pub badge_mix: &'static str,
    pub search_placeholder: &'static str, pub player_subtitles: &'static str,
    pub player_quality: &'static str, pub player_speed: &'static str, pub player_chapters: &'static str,
    pub player_save_playlist: &'static str, pub player_subscribe: &'static str,
    pub player_up_next: &'static str, pub settings_title: &'static str,
    pub settings_account: &'static str, pub settings_sign_in: &'static str,
    pub settings_language: &'static str, pub settings_quality: &'static str,
    pub settings_sponsorblock: &'static str, pub settings_subtitles: &'static str,
    pub settings_hw_accel: &'static str, pub settings_about: &'static str,
}

pub const RU: Strings = Strings {
    nav_search: "Поиск", nav_home: "Главная", nav_shorts: "Shorts",
    nav_subscriptions: "Подписки", nav_library: "Библиотека",
    nav_gaming: "Видеоигры", nav_music: "Музыка", nav_sports: "Спорт",
    nav_settings: "Настройки", chip_all: "Все", chip_music: "Музыка",
    chip_gaming: "Видеоигры", chip_live: "Сейчас в эфире", chip_mixes: "Джемы",
    chip_recent: "Недавно опубликованные", badge_live: "В ЭФИРЕ", badge_mix: "Джем",
    search_placeholder: "Поиск", player_subtitles: "Субтитры",
    player_quality: "Качество", player_speed: "Скорость", player_chapters: "Эпизоды",
    player_save_playlist: "Сохранить", player_subscribe: "Подписаться",
    player_up_next: "Далее", settings_title: "Настройки",
    settings_account: "Аккаунт", settings_sign_in: "Войти через youtube.com/activate",
    settings_language: "Язык интерфейса", settings_quality: "Качество видео по умолчанию",
    settings_sponsorblock: "SponsorBlock (пропуск интеграций)", settings_subtitles: "Субтитры",
    settings_hw_accel: "Аппаратный декодер webOS (Starfish HW)", settings_about: "О приложении RustTube",
};

pub const EN: Strings = Strings {
    nav_search: "Search", nav_home: "Home", nav_shorts: "Shorts",
    nav_subscriptions: "Subscriptions", nav_library: "Library",
    nav_gaming: "Gaming", nav_music: "Music", nav_sports: "Sports",
    nav_settings: "Settings", chip_all: "All", chip_music: "Music",
    chip_gaming: "Gaming", chip_live: "Live", chip_mixes: "Mixes",
    chip_recent: "Recently uploaded", badge_live: "LIVE", badge_mix: "Mix",
    search_placeholder: "Search", player_subtitles: "Captions",
    player_quality: "Quality", player_speed: "Playback speed", player_chapters: "Chapters",
    player_save_playlist: "Save", player_subscribe: "Subscribe",
    player_up_next: "Up next", settings_title: "Settings",
    settings_account: "Account", settings_sign_in: "Sign in via youtube.com/activate",
    settings_language: "Language", settings_quality: "Default video quality",
    settings_sponsorblock: "SponsorBlock", settings_subtitles: "Captions",
    settings_hw_accel: "webOS Hardware Decoder (Starfish HW)", settings_about: "About RustTube",
};

pub fn strings(lang: Language) -> &'static Strings {
    match lang { Language::Ru => &RU, Language::En => &EN }
}
