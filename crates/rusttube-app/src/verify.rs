use crate::*;

/// Deterministic fixture strictly for offline CI `--self-test` and `--render-screens` visual parity audit.
pub(crate) fn ci_verification_fixture(_cfg: &AppConfig) -> FeedPage {
    FeedPage {
        chips: vec![
            rusttube_core::models::CategoryChip { title: "Все".into(), browse_params: None, selected: true },
            rusttube_core::models::CategoryChip { title: "Игры".into(), browse_params: None, selected: false },
            rusttube_core::models::CategoryChip { title: "Музыка".into(), browse_params: None, selected: false },
            rusttube_core::models::CategoryChip { title: "Космос".into(), browse_params: None, selected: false },
        ],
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
                        badges: vec![], feedback_token: None,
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
                        badges: vec![], feedback_token: None,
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
                        badges: vec!["4K".into()], feedback_token: None,
                    },
                    VideoItem {
                        video_id: "vid3b".into(),
                        title: "Rust на телевизоре LG webOS — нативный клиент 60 FPS".into(),
                        channel_name: "RustTube Dev".into(),
                        channel_id: Some("UC_rtdev".into()),
                        channel_avatar_url: None,
                        thumbnail_url: String::new(),
                        duration_text: Some("14:22".into()),
                        duration_secs: Some(862),
                        views_text: Some("52 тыс. просмотров".into()),
                        published_text: Some("3 часа назад".into()),
                        is_live: false,
                        is_short: false,
                        is_mix: false,
                        playlist_id: None,
                        watched_progress: 0.0,
                        badges: vec![], feedback_token: None,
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
                        badges: vec![], feedback_token: None,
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
                        badges: vec![], feedback_token: None,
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
                        badges: vec![], feedback_token: None,
                    },
                ],
            },
        ],
        subscribed_channels: vec![
            rusttube_core::models::SubscribedChannel { channel_id: "UC_cosmos".into(), name: "Космос Просто".into(), avatar_url: None },
            rusttube_core::models::SubscribedChannel { channel_id: "UC_corridor".into(), name: "Corridor Crew".into(), avatar_url: None },
            rusttube_core::models::SubscribedChannel { channel_id: "UC_lofi".into(), name: "Lofi Girl".into(), avatar_url: None },
            rusttube_core::models::SubscribedChannel { channel_id: "UC_banana".into(), name: "Banana".into(), avatar_url: None },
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
        backend_name: "Starfish HW (H.264/AAC)",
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
        stream_user_agent: String::new(),
        stream_profile: "ANDROID_VR".into(),
        video_id: "vid1".into(),
        title: "Как устроен космос: путешествие к краю Вселенной в 4K".into(),
        channel_name: "Космос Просто".into(),
        channel_id: Some("UCcosmos".into()),
        channel_avatar_url: None,
        description: "00:00 Вступление — как мы видим далёкие галактики\n04:15 Красное смещение и расширение Вселенной\n12:40 Телескоп Джеймс Уэбб: новые открытия 2025 года\n\nПодробный разбор наблюдений глубокого космоса и современных космологических моделей.".into(),
        length_secs: 1458.0,
        view_count: Some(1_250_000),
        like_count_text: Some("42 тыс.".into()),
        publish_date: Some("18 дек. 2025 г.".into()),
        is_live: false,
        live_info: None,
        video_streams: vec![],
        audio_streams: vec![],
        captions: vec![],
        chapters: vec![],
        related_videos: vec![],
        mix_playlist_id: Some("RDvid1".into()),
        comments_continuation: None,
        playback_url: None,
        watchtime_url: None,
        tracking_cpn: String::new(), storyboard: None,
            is_liked: None,
            is_disliked: None,
            is_subscribed: None,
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
        seek_preview_secs: None,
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

    // 8. Account Picker with Device Code QR modal
    let dc = DeviceCodePrompt {
        device_code: "dev_code".into(),
        user_code: "ABCD-EFGH".into(),
        verification_url: "https://www.google.com/device".into(),
        expires_in_secs: 1800,
        interval_secs: 5,
    };
    let extra_qr = FrameExtra {
        account_name: Some("Гай Юлий Цезарь"),
        accounts: &sample_accounts,
        device_code: Some(&dc),
        backend_name: "Starfish HW (H.264/AAC)",
        ..FrameExtra::default()
    };
    build_frame(&mut dl, &nav_acc, cfg, &feed, "", None, &extra_qr);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("07_device_code_qr.png")).unwrap();

    // 9. Watch screen with Settings panel open
    let panel_settings = PanelData {
        panel: PlayerPanel::Settings,
        selected_idx: 0,
        speed: 1.0,
        loop_mode: LoopMode::Off,
        active_caption_idx: Some(0),
        active_quality_height: 1080,
        active_audio_idx: 0,
        subtitles_enabled: true,
        audio_quality_idx: 0, audio_only: false, ryd_dislikes_text: None, autoplay_next_video: None, autoplay_focus_btn: 0, autoplay_progress: 0.0, abr_kbps: 12500,
        comments: &[],
        live_chat: &[],
        show_up_next: false,
        up_next_idx: 0,
        autoplay_countdown: None,
        backend_name: "Starfish HW (H.264/AAC)",
        buffered_secs: 690.0,
        is_liked: false,
        is_disliked: false,
        is_watch_later: false,
       position_secs: 215.0,
        is_subscribed: false,
    };
    let extra_panel = FrameExtra {
        account_name: Some("Гай Юлий Цезарь"),
        accounts: &sample_accounts,
        backend_name: "Starfish HW (H.264/AAC)",
        panel_data: Some(panel_settings),
        ..FrameExtra::default()
    };
    build_frame(&mut dl, &nav_w, cfg, &feed, "", Some(&watch), &extra_panel);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("08_watch_settings_panel.png")).unwrap();

    // 9b. Watch screen with Description panel open (720p text & full date audit)
    let panel_desc = PanelData {
        panel: PlayerPanel::Description,
        selected_idx: 0,
        speed: 1.0,
        loop_mode: LoopMode::Off,
        active_caption_idx: Some(0),
        active_quality_height: 1080,
        active_audio_idx: 0,
        subtitles_enabled: true,
        audio_quality_idx: 0, audio_only: false, ryd_dislikes_text: None, autoplay_next_video: None, autoplay_focus_btn: 0, autoplay_progress: 0.0, abr_kbps: 12500,
        comments: &[],
        live_chat: &[],
        show_up_next: false,
        up_next_idx: 0,
        autoplay_countdown: None,
        backend_name: "Starfish HW (H.264/AAC)",
        buffered_secs: 690.0,
        is_liked: false,
        is_disliked: false,
        is_watch_later: false,
        position_secs: 215.0,
        is_subscribed: false,
    };
    let extra_desc = FrameExtra {
        account_name: Some("Гай Юлий Цезарь"),
        accounts: &sample_accounts,
        backend_name: "Starfish HW (H.264/AAC)",
        panel_data: Some(panel_desc),
        ..FrameExtra::default()
    };
    let watch_desc = WatchOverlayState {
        sponsor_toast: None,
        ..watch
    };
    build_frame(&mut dl, &nav_w, cfg, &feed, "", Some(&watch_desc), &extra_desc);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("12_watch_description.png")).unwrap();

    // 10. Settings screen — Animations tab
    let mut nav_set_anim = NavigationState::default();
    nav_set_anim.active_section = NavSection::Settings;
    nav_set_anim.screen = ActiveScreen::Browse(NavSection::Settings);
    nav_set_anim.settings_tab = 1;
    nav_set_anim.focus = FocusZone::SettingsList { index: 0 };
    build_frame(&mut dl, &nav_set_anim, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("09_settings_animations.png")).unwrap();

    // 11. Channel screen (1:1 YouTube TV Cobalt)
    let mut nav_ch = NavigationState::default();
    nav_ch.push_screen(ActiveScreen::Channel);
    nav_ch.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
    let mut ch_shelves = feed.shelves.clone();
    if let Some(sh0) = ch_shelves.first_mut() {
        sh0.title = "Видео".into();
        if let Some(it2) = sh0.items.get_mut(2) {
            it2.playlist_id = Some("PL_cosmos_series".into());
            it2.duration_text = Some("14 видео".into());
        }
    }
    let sample_channel = ChannelPage {
        channel_id: "UC_cosmos_prosto".into(),
        title: "Космос Просто".into(),
        handle: Some("@cosmosprosto".into()),
        subscriber_count: Some("1,24 млн подписчиков • 312 видео".into()),
        description: "Популярная астрономия и астрофизика понятным языком — разборы телескопа Джеймс Уэбб и новых открытий.".into(),
        avatar_url: None,
        banner_url: None,
        is_subscribed: Some(false),
        shelves: ch_shelves,
        tabs: vec![
            ("Главная".into(), "home".into()),
            ("Видео".into(), "videos".into()),
            ("Shorts".into(), "shorts".into()),
            ("Плейлисты".into(), "playlists".into()),
        ],
        is_grid: false,
        continuation_token: None,
    };
    let extra_ch = FrameExtra {
        account_name: Some("Гай Юлий Цезарь"),
        accounts: &sample_accounts,
        backend_name: "Starfish HW (H.264/AAC)",
        channel: Some(&sample_channel),
        channel_tab: 0,
        is_channel_subscribed: false,
        ..FrameExtra::default()
    };
    build_frame(&mut dl, &nav_ch, cfg, &feed, "", None, &extra_ch);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("10_channel.png")).unwrap();

    // 11b. Playlist screen (1:1 YouTube TV Cobalt 2-column layout)
    let mut nav_pl = NavigationState::default();
    nav_pl.push_screen(ActiveScreen::PlaylistMix);
    let mut pl_items = feed.shelves[0].items.clone();
    pl_items.extend(feed.shelves[1].items.clone());
    if let Some(live_it) = pl_items.get_mut(4) {
        live_it.is_live = true;
        live_it.duration_text = None;
    }
    let sample_playlist = Playlist {
        playlist_id: "PL_cosmos_full_course".into(),
        title: "Большой курс астрофизики 4K — от квазаров до тёмной энергии".into(),
        author: Some("Космос Просто".into()),
        video_count_text: Some("6 видео".into()),
        is_mix: false,
        items: pl_items,
        current_index: 0,
        continuation_token: None,
    };
    let extra_pl = FrameExtra {
        account_name: Some("Гай Юлий Цезарь"),
        accounts: &sample_accounts,
        backend_name: "Starfish HW (H.264/AAC)",
        playlist: Some(&sample_playlist),
        playlist_idx: 0,
        playlist_action_focus: Some(0),
        ..FrameExtra::default()
    };
    build_frame(&mut dl, &nav_pl, cfg, &feed, "", None, &extra_pl);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("12_playlist.png")).unwrap();

    // 12. Shorts player screen
    let mut nav_sh = NavigationState::default();
    nav_sh.push_screen(ActiveScreen::ShortsPlayer);
    let sample_shorts = vec![VideoItem {
        video_id: "short1".into(),
        title: "Почему звёзды мерцают, а планеты — нет? #космос #shorts".into(),
        channel_name: "Космос Просто".into(),
        channel_id: Some("UC_cosmos_prosto".into()),
        channel_avatar_url: None,
        thumbnail_url: String::new(),
        duration_text: Some("0:58".into()),
        duration_secs: Some(58),
        views_text: Some("420 тыс. просмотров".into()),
        published_text: Some("1 день назад".into()),
        is_live: false,
        is_short: true,
        is_mix: false,
        playlist_id: None,
        watched_progress: 0.0,
        badges: vec![], feedback_token: None,
    }];
    nav_sh.focus = FocusZone::ShortsRail { index: 2 };
    let extra_sh = FrameExtra {
        account_name: Some("Гай Юлий Цезарь"),
        accounts: &sample_accounts,
        backend_name: "Starfish HW (H.264/AAC)",
        shorts_items: &sample_shorts,
        shorts_idx: 0,
        shorts_liked: true,
        shorts_pos_secs: 24.0,
        shorts_len_secs: 58.0,
        ..FrameExtra::default()
    };
    build_frame(&mut dl, &nav_sh, cfg, &feed, "", None, &extra_sh);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("11_shorts.png")).unwrap();

    // 13. Subscriptions screen with top horizontal channel strip
    let nav_subs = NavigationState {
        active_section: NavSection::Subscriptions,
        screen: ActiveScreen::Browse(NavSection::Subscriptions),
        focus: FocusZone::CategoryChips { index: 0 },
        ..NavigationState::default()
    };
    build_frame(&mut dl, &nav_subs, cfg, &feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("13_subscriptions.png")).unwrap();

    // 14. Shorts 5-column 9:16 browse grid screen
    let shorts_grid_items: Vec<VideoItem> = (1..=10)
        .map(|i| VideoItem {
            video_id: format!("short_g_{:03}", i),
            title: format!("Космический факт #{} за 30 секунд #shorts", i),
            channel_name: "Космос Просто".into(),
            channel_id: Some("UC_cosmos_prosto".into()),
            channel_avatar_url: None,
            thumbnail_url: String::new(),
            duration_text: Some("SHORTS".into()),
            duration_secs: Some(45),
            views_text: Some(format!("{} тыс. просмотров", 120 + i * 35)),
            published_text: Some("1 день назад".into()),
            is_live: false,
            is_short: true,
            is_mix: false,
            playlist_id: None,
            watched_progress: 0.0,
            badges: vec![],
            feedback_token: None,
        })
        .collect();
    let shorts_grid_feed = FeedPage {
        chips: Vec::new(),
        shelves: vec![Shelf {
            id: "shorts_feed".into(),
            title: "Shorts".into(),
            subtitle: None,
            items: shorts_grid_items,
            continuation_token: None,
        }],
        subscribed_channels: Vec::new(),
        continuation_token: None,
    };
    let nav_shorts_grid = NavigationState {
        active_section: NavSection::Shorts,
        screen: ActiveScreen::Browse(NavSection::Shorts),
        focus: FocusZone::ShelfCard { shelf: 0, card: 0 },
        ..NavigationState::default()
    };
    build_frame(&mut dl, &nav_shorts_grid, cfg, &shorts_grid_feed, "", None, &extra);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("14_shorts_grid.png")).unwrap();

    println!("Rendered 15 verification screens to {}", out_dir.display());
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
pub unsafe extern "C" fn getauxval(t: std::os::raw::c_ulong) -> std::os::raw::c_ulong {
    use std::ffi::c_void;
    use std::os::raw::{c_char, c_ulong};
    use std::sync::atomic::{AtomicUsize, Ordering};
    extern "C" {
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    static REAL_GETAUXVAL: AtomicUsize = AtomicUsize::new(0);
    let mut cached = REAL_GETAUXVAL.load(Ordering::Acquire);
    if cached == 0 {
        let rtld_next = (-1isize) as *mut c_void;
        let p = dlsym(rtld_next, b"getauxval\0".as_ptr() as *const c_char);
        cached = if p.is_null() { 1 } else { p as usize };
        REAL_GETAUXVAL.store(cached, Ordering::Release);
    }
    if cached <= 1 {
        return 0;
    }
    let f: unsafe extern "C" fn(c_ulong) -> c_ulong = std::mem::transmute(cached);
    f(t)
}
