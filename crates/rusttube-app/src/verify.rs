use crate::*;

/// Deterministic fixture strictly for offline CI `--self-test` and `--render-screens` visual parity audit.
pub(crate) fn ci_verification_fixture(_cfg: &AppConfig) -> FeedPage {
    FeedPage {
        chips: vec![],
        shelves: vec![
            Shelf {
                id: "recommended".into(),
                title: "Рекомендованные".into(),
                subtitle: None,
                continuation_token: None,
                items: vec![
                    VideoItem {
                        video_id: "vid1".into(),
                        title: "15 Best New Hive Combos For EACH Hive Colour GUIDE! Testing Best Hive Combos...".into(),
                        channel_name: "Banana".into(),
                        channel_id: None,
                        channel_avatar_url: None,
                        thumbnail_url: String::new(),
                        duration_text: Some("12:16".into()),
                        duration_secs: Some(736),
                        views_text: Some("3,2 тыс. просмотров".into()),
                        published_text: Some("34 минуты назад".into()),
                        is_live: false,
                        is_short: false,
                        is_mix: false,
                        playlist_id: None,
                        watched_progress: 0.0,
                        badges: vec![],
                    },
                    VideoItem {
                        video_id: "vid2".into(),
                        title: "ПЯТЁРКА ХОЧЕТ СОЗДАТЬ СВОЮ ПРЕМИЮ ДЛЯ СТРИМЕРОВ | Реакция на...".into(),
                        channel_name: "Лига Кубиками - Нарезки".into(),
                        channel_id: None,
                        channel_avatar_url: None,
                        thumbnail_url: String::new(),
                        duration_text: Some("54:42".into()),
                        duration_secs: Some(3282),
                        views_text: Some("102 тыс. просмотров".into()),
                        published_text: Some("9 часов назад".into()),
                        is_live: false,
                        is_short: false,
                        is_mix: false,
                        playlist_id: None,
                        watched_progress: 0.0,
                        badges: vec![],
                    },
                    VideoItem {
                        video_id: "vid3".into(),
                        title: "Portal December Update Leaked — Full Breakdown in 4K".into(),
                        channel_name: "Beau Productions".into(),
                        channel_id: None,
                        channel_avatar_url: None,
                        thumbnail_url: String::new(),
                        duration_text: Some("18:05".into()),
                        duration_secs: Some(1085),
                        views_text: Some("3,9 тыс. просмотров".into()),
                        published_text: Some("1 час назад".into()),
                        is_live: false,
                        is_short: false,
                        is_mix: false,
                        playlist_id: None,
                        watched_progress: 0.35,
                        badges: vec!["4K".into()],
                    },
                ],
            },
            Shelf {
                id: "recent".into(),
                title: "Недавно опубликованные".into(),
                subtitle: None,
                continuation_token: None,
                items: vec![
                    VideoItem {
                        video_id: "vid4".into(),
                        title: "VFX ARTISTS REACT to Bad & Great CGI — How He Made The Backrooms".into(),
                        channel_name: "Corridor Crew".into(),
                        channel_id: None,
                        channel_avatar_url: None,
                        thumbnail_url: String::new(),
                        duration_text: Some("19:44".into()),
                        duration_secs: Some(1184),
                        views_text: Some("840 тыс. просмотров".into()),
                        published_text: Some("5 часов назад".into()),
                        is_live: false,
                        is_short: false,
                        is_mix: false,
                        playlist_id: None,
                        watched_progress: 0.0,
                        badges: vec![],
                    },
                    VideoItem {
                        video_id: "vid5".into(),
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
                        video_id: "vid6".into(),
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
                        watched_progress: 0.0,
                        badges: vec![],
                    },
                ],
            },
        ],
        continuation_token: None,
    }
}

pub(crate) fn render_verification_screens(cfg: &AppConfig, out_dir: &PathBuf) {
    let _ = std::fs::create_dir_all(out_dir);
    let feed = ci_verification_fixture(cfg);
    let images: HashMap<String, RgbaImage> = HashMap::new();
    let sample_accounts = vec![
        AuthTokens {
            access_token: String::new(),
            refresh_token: None,
            expires_at_unix: 0,
            account_name: Some("Александр Добро...".into()),
            account_avatar_url: None,
            account_handle: Some("@АлександрДоброволь...".into()),
        },
        AuthTokens {
            access_token: String::new(),
            refresh_token: None,
            expires_at_unix: 0,
            account_name: Some("Гай Юлий Цезарь".into()),
            account_avatar_url: None,
            account_handle: None,
        },
    ];
    let extra = FrameExtra {
        account_name: Some("Гай Юлий Цезарь"),
        accounts: &sample_accounts,
        backend_name: "NDL DirectMedia v1 (HW H.264/AAC)",
        ..FrameExtra::default()
    };
    let mut dl = DrawList::default();

    // 1. Splash screen
    let mut nav = NavigationState::with_splash();
    nav.splash_progress = 0.85;
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_SPLASH, &images, &out_dir.join("01_splash.png")).unwrap();

    // 2. Account Picker (1:1 parity with official YouTube TV)
    let mut nav_acc = NavigationState::default();
    nav_acc.open_account_picker(sample_accounts.len());
    build_frame(&mut dl, &nav_acc, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("02_account_picker.png")).unwrap();

    // 3. Home — Collapsed Sidebar (1:1 parity with official YouTube TV)
    let mut nav = NavigationState::default();
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("02_home.png")).unwrap();
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("03_home_collapsed.png")).unwrap();

    // 4. Home — Expanded Sidebar (1:1 parity with official YouTube TV, focused on Главная index 2)
    nav.rail_expanded = true;
    nav.focus = FocusZone::SidebarRail { index: 2 };
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("03_sidebar_expanded.png")).unwrap();
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("04_home_expanded.png")).unwrap();

    // 5. Search screen
    let mut nav_s = NavigationState::default();
    nav_s.active_section = NavSection::Search;
    nav_s.screen = ActiveScreen::Browse(NavSection::Search);
    nav_s.focus = FocusZone::SearchKeyboard { row: 0, col: 0 };
    build_frame(&mut dl, &nav_s, cfg, &feed, "космос 4k", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("04_search.png")).unwrap();

    // 6. Watch OSD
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

    // 7. Settings screen
    let mut nav_set = NavigationState::default();
    nav_set.active_section = NavSection::Settings;
    nav_set.screen = ActiveScreen::Browse(NavSection::Settings);
    nav_set.focus = FocusZone::SettingsList { index: 1 };
    build_frame(&mut dl, &nav_set, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("06_settings.png")).unwrap();

    println!("Rendered 7 verification screens to {}", out_dir.display());
}

pub(crate) fn run_self_test(cfg: &AppConfig) {
    let feed = ci_verification_fixture(cfg);
    let extra = FrameExtra::default();
    let mut nav = NavigationState::with_splash();
    let mut dl = DrawList::default();
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    assert!(!dl.commands.is_empty());
    nav.handle_key(RemoteKey::Select, 0, &[3, 3], 9);
    assert_eq!(nav.screen, ActiveScreen::Browse(NavSection::Home));
    // Test AccountPicker rendering
    nav.open_account_picker(0);
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    assert!(dl.commands.len() > 10);
    // Test Home + Sidebar tab switch
    nav.screen = ActiveScreen::Browse(NavSection::Home);
    nav.rail_expanded = true;
    nav.focus = FocusZone::SidebarRail { index: 6 }; // Gaming
    nav.handle_key(RemoteKey::Select, 0, &[3, 3], 9);
    assert_eq!(nav.active_section, NavSection::Gaming);
    build_frame(&mut dl, &nav, cfg, &feed, "", None, &extra);
    assert!(dl.commands.len() > 20);
    println!("RustTube self-test PASSED ({} draw cmds)", dl.commands.len());
}

#[cfg(all(target_os = "linux", target_arch = "arm"))]
#[no_mangle]
pub unsafe extern "C" fn getauxval(_type: std::os::raw::c_ulong) -> std::os::raw::c_ulong {
    0
}
