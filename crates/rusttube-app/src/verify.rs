use crate::*;

/// Deterministic fixture strictly for offline CI `--self-test` and `--render-screens` visual parity audit.
pub(crate) fn ci_verification_fixture(cfg: &AppConfig) -> FeedPage {
    let s = rusttube_core::i18n::strings(cfg.language);
    FeedPage {
        chips: vec![
            CategoryChip { title: s.chip_all.into(), browse_params: None, selected: true },
            CategoryChip { title: s.nav_music.into(), browse_params: None, selected: false },
            CategoryChip { title: "Игры".into(), browse_params: None, selected: false },
            CategoryChip { title: s.chip_live.into(), browse_params: None, selected: false },
            CategoryChip { title: s.chip_mixes.into(), browse_params: None, selected: false },
        ],
        shelves: vec![Shelf {
            id: "recommended".into(),
            title: "Рекомендуемые".into(),
            subtitle: None,
            continuation_token: None,
            items: vec![
                VideoItem {
                    video_id: "vid1".into(),
                    title: "Как устроен космос: путешествие к краю Вселенной в 4K".into(),
                    channel_name: "Космос Просто".into(),
                    channel_id: None,
                    channel_avatar_url: None,
                    thumbnail_url: String::new(),
                    duration_text: Some("24:18".into()),
                    duration_secs: Some(1458),
                    views_text: Some("1,4 млн просмотров".into()),
                    published_text: Some("2 дня назад".into()),
                    is_live: false,
                    is_short: false,
                    is_mix: false,
                    playlist_id: None,
                    watched_progress: 0.35,
                    badges: vec![],
                },
                VideoItem {
                    video_id: "vid2".into(),
                    title: "Lofi Hip Hop Radio — Музыка для отдыха и учёбы 24/7".into(),
                    channel_name: "Lofi Girl".into(),
                    channel_id: None,
                    channel_avatar_url: None,
                    thumbnail_url: String::new(),
                    duration_text: None,
                    duration_secs: None,
                    views_text: Some("34 тыс. зрителей".into()),
                    published_text: None,
                    is_live: true,
                    is_short: false,
                    is_mix: false,
                    playlist_id: None,
                    watched_progress: 0.0,
                    badges: vec![],
                },
                VideoItem {
                    video_id: "vid3".into(),
                    title: "Джем — Лучшие треки для вечера (Без рекламы)".into(),
                    channel_name: "YouTube Music".into(),
                    channel_id: None,
                    channel_avatar_url: None,
                    thumbnail_url: String::new(),
                    duration_text: None,
                    duration_secs: None,
                    views_text: Some("50+ видео".into()),
                    published_text: Some("Обновлено сегодня".into()),
                    is_live: false,
                    is_short: false,
                    is_mix: true,
                    playlist_id: Some("RDvid3".into()),
                    watched_progress: 0.0,
                    badges: vec![],
                },
            ],
        }],
        continuation_token: None,
    }
}

pub(crate) fn render_verification_screens(cfg: &AppConfig, out_dir: &PathBuf) {
    let _ = std::fs::create_dir_all(out_dir);
    let feed = ci_verification_fixture(cfg);
    let images: HashMap<String, RgbaImage> = HashMap::new();
    let extra = FrameExtra {
        backend_name: "NDL DirectMedia v1 (HW H.264/AAC)",
        ..FrameExtra::default()
    };
    let mut dl = DrawList::default();

    let mut nav = NavigationState::with_splash();
    nav.splash_progress = 0.85;
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_SPLASH, &images, &out_dir.join("01_splash.png")).unwrap();

    let mut nav = NavigationState::default();
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("02_home.png")).unwrap();

    nav.rail_expanded = true;
    nav.focus = FocusZone::SidebarRail { index: 1 };
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("03_sidebar_expanded.png")).unwrap();

    let mut nav_s = NavigationState::default();
    nav_s.active_section = NavSection::Search;
    nav_s.screen = ActiveScreen::Browse(NavSection::Search);
    nav_s.focus = FocusZone::SearchKeyboard { row: 0, col: 0 };
    build_frame(&mut dl, &nav_s, cfg, &feed, "космос 4k", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("04_search.png")).unwrap();

    let mut nav_w = NavigationState::default();
    nav_w.push_screen(ActiveScreen::Watch);
    let info = PlaybackInfo {
        video_id: "vid1".into(),
        title: "Как устроен космос: путешествие к краю Вселенной в 4K".into(),
        channel_name: "Космос Просто".into(),
        channel_id: None,
        description: String::new(),
        length_secs: 1458.0,
        view_count: None,
        is_live: false,
        live_info: None,
        video_streams: vec![],
        audio_streams: vec![],
        captions: vec![],
        chapters: vec![],
        related_videos: vec![],
        mix_playlist_id: Some("RDvid1".into()),
        comments_continuation: None,
    };
    #[cfg(feature = "sponsorblock")]
    let segs = vec![
        SponsorSegment { uuid: "1".into(), category: "sponsor".into(), start_secs: 180.0, end_secs: 310.0, action_type: "skip".into() },
        SponsorSegment { uuid: "2".into(), category: "intro".into(), start_secs: 0.0, end_secs: 45.0, action_type: "skip".into() },
    ];
    #[cfg(not(feature = "sponsorblock"))]
    let segs = Vec::new();
    let watch = WatchOverlayState {
        info: &info,
        position_secs: 412.0,
        buffered_secs: 690.0,
        is_paused: false,
        speed: 1.0,
        subtitles_enabled: true,
        sponsorblock_enabled: true,
        quality_label: "1080p",
        status_message: None,
        active_subtitle_lines: &["Свет от этой галактики шёл до Земли более 13 миллиардов лет."],
        sponsor_segments: &segs,
        sponsor_toast: Some("SponsorBlock: пропущен спонсор"),
        sponsor_prompt: None,
        show_osd: true,
    };
    build_frame(&mut dl, &nav_w, cfg, &feed, "", Some(&watch), &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("05_watch_osd.png")).unwrap();

    let mut nav_set = NavigationState::default();
    nav_set.active_section = NavSection::Settings;
    nav_set.screen = ActiveScreen::Browse(NavSection::Settings);
    nav_set.focus = FocusZone::SettingsList { index: 1 };
    build_frame(&mut dl, &nav_set, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("06_settings.png")).unwrap();

    println!("Rendered 6 verification screens to {}", out_dir.display());
}

pub(crate) fn run_self_test(cfg: &AppConfig) {
    let feed = ci_verification_fixture(cfg);
    let extra = FrameExtra::default();
    let mut nav = NavigationState::with_splash();
    let mut dl = DrawList::default();
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    assert!(!dl.commands.is_empty());
    nav.handle_key(RemoteKey::Select, 5, &[3], 7);
    assert_eq!(nav.screen, ActiveScreen::Browse(NavSection::Home));
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    assert!(dl.commands.len() > 20);
    println!("RustTube self-test PASSED ({} draw cmds)", dl.commands.len());
}

#[cfg(all(target_os = "linux", target_arch = "arm"))]
#[no_mangle]
pub unsafe extern "C" fn getauxval(_type: std::os::raw::c_ulong) -> std::os::raw::c_ulong {
    0
}
