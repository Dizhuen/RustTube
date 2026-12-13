//! RustTube — Native, ultra-fast, ad-free YouTube for TV client for LG webOS 3.5.

use rusttube_core::config::AppConfig;
use rusttube_core::http::{CurlHttpClient, HttpClient, HttpRequest, MockHttpClient};
use rusttube_core::jpeg::{decode_jpeg_rgba, RgbaImage};
use rusttube_core::models::{CategoryChip, FeedPage, NavSection, PlaybackInfo, Shelf, VideoItem};
use rusttube_innertube::InnerTubeClient;
use rusttube_player::{HeadlessMediaBackend, PlayerController};
use rusttube_ui::navigation::{ActiveScreen, FocusZone, NavigationState, RemoteKey};
use rusttube_ui::renderer::DrawList;
use rusttube_ui::screens::{build_frame, WatchOverlayState};
use rusttube_ui::software::render_to_png;
use rusttube_ui::theme::{BG_CANVAS, BG_SPLASH};
use rusttube_webos::{is_webos_runtime, Gles2Renderer, PlatformEvent, WebOsWindow};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[cfg(feature = "sponsorblock")]
use rusttube_sponsorblock::{SkipDirective, SponsorBlockEngine, SponsorSegment};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cfg = AppConfig::load_or_default(&PathBuf::from("rusttube_config.json"));
    if args.iter().any(|a| a == "--self-test") {
        run_self_test(&cfg);
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--render-screens") {
        let out_dir = args.get(pos + 1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("artifacts_check/screens"));
        render_verification_screens(&cfg, &out_dir);
        return;
    }

    let http: Arc<dyn HttpClient> = match CurlHttpClient::try_load() {
        Ok(c) => Arc::new(c),
        Err(_) => Arc::new(MockHttpClient::new()),
    };
    let innertube = Arc::new(InnerTubeClient::new(http.clone(), cfg.language, &cfg.region_code));

    let mut window = match WebOsWindow::open("RustTube", 1920, 1080, is_webos_runtime()) {
        Ok(w) => w,
        Err(e) => { eprintln!("[RustTube] SDL2 unavailable ({}). Use --self-test or --render-screens.", e); return; }
    };
    let mut gles = Gles2Renderer::try_init().ok();

    // Start immediately on authentic YouTube TV Splash Screen while loading feed in background
    let mut nav = NavigationState::with_splash();
    let splash_start = Instant::now();
    let (feed_tx, feed_rx) = mpsc::channel::<FeedPage>();
    {
        let it = innertube.clone();
        std::thread::spawn(move || {
            if let Ok(page) = it.browse_section(NavSection::Home, None) {
                let _ = feed_tx.send(page);
            }
        });
    }

    // Background JPEG thumbnail downloader
    let (thumb_tx, thumb_rx) = mpsc::channel::<(String, RgbaImage)>();
    let mut queued_thumbs: HashSet<String> = HashSet::new();

    let mut feed = rich_fallback_feed(&cfg);
    let mut feed_loaded = false;
    let mut search_query = String::new();
    let mut active_watch: Option<PlaybackInfo> = None;
    let mut player = PlayerController::new(Box::new(HeadlessMediaBackend::new()));
    let mut dl = DrawList::default();
    #[cfg(feature = "sponsorblock")]
    let mut sb_engine = SponsorBlockEngine::default();
    #[cfg(feature = "sponsorblock")]
    let mut sb_segments: Vec<SponsorSegment> = Vec::new();
    let mut sb_toast: Option<String> = None;

    'main_loop: loop {
        // Poll async feed result
        if let Ok(loaded) = feed_rx.try_recv() {
            if !loaded.shelves.is_empty() {
                feed = loaded;
                feed_loaded = true;
                enqueue_thumbnails(&feed, &mut queued_thumbs, &http, &thumb_tx);
            }
        }
        // Upload decoded thumbnails to GLES2 textures
        while let Ok((vid, img)) = thumb_rx.try_recv() {
            if let Some(ref mut gl) = gles {
                gl.upload_image(&vid, &img);
            }
        }

        // Advance YouTube TV Splash animation (~2.2s)
        if nav.screen == ActiveScreen::Splash {
            let elapsed = splash_start.elapsed().as_secs_f32();
            nav.splash_progress = (elapsed / 2.2).clamp(0.0, 1.0);
            if elapsed >= 2.2 || (elapsed >= 1.5 && feed_loaded) {
                nav.screen = ActiveScreen::Browse(NavSection::Home);
                enqueue_thumbnails(&feed, &mut queued_thumbs, &http, &thumb_tx);
            }
        }

        while let Some(ev) = window.poll_event() {
            match ev {
                PlatformEvent::Quit => break 'main_loop,
                PlatformEvent::Key(key) => {
                    // Handle Select on video card -> open Watch screen
                    if key == RemoteKey::Select {
                        if let FocusZone::ShelfCard { shelf, card } = nav.focus {
                            if let Some(item) = feed.shelves.get(shelf).and_then(|s| s.items.get(card)) {
                                let info = innertube.fetch_playback(&item.video_id).unwrap_or_else(|_| PlaybackInfo {
                                    video_id: item.video_id.clone(),
                                    title: item.title.clone(),
                                    channel_name: item.channel_name.clone(),
                                    channel_id: item.channel_id.clone(),
                                    description: String::new(),
                                    length_secs: item.duration_secs.unwrap_or(600) as f64,
                                    view_count: None,
                                    is_live: item.is_live,
                                    live_info: None,
                                    video_streams: vec![], audio_streams: vec![],
                                    captions: vec![], chapters: vec![], related_videos: vec![],
                                    mix_playlist_id: item.playlist_id.clone(),
                                });
                                active_watch = Some(info);
                                #[cfg(feature = "sponsorblock")]
                                {
                                    sb_segments.clear();
                                    sb_toast = None;
                                }
                                nav.push_screen(ActiveScreen::Watch);
                                continue;
                            }
                        } else if let FocusZone::SearchKeyboard { row, col } = nav.focus {
                            handle_keyboard_select(&mut nav, &mut search_query, row, col, &innertube, &mut feed, &mut queued_thumbs, &http, &thumb_tx);
                            continue;
                        }
                    }

                    let counts: Vec<usize> = feed.shelves.iter().map(|s| s.items.len()).collect();
                    let prev = nav.active_section;
                    nav.handle_key(key, feed.chips.len(), &counts, 7);
                    if nav.active_section != prev && nav.active_section != NavSection::Search && nav.active_section != NavSection::Settings {
                        if let Ok(next) = innertube.browse_section(nav.active_section, None) {
                            if !next.shelves.is_empty() {
                                feed = next;
                                enqueue_thumbnails(&feed, &mut queued_thumbs, &http, &thumb_tx);
                            }
                        }
                    }
                }
            }
        }

        #[cfg(feature = "sponsorblock")]
        if nav.screen == ActiveScreen::Watch {
            if let SkipDirective::AutoSkip { target_secs, .. } = sb_engine.evaluate(player.position_secs(), &cfg.sponsorblock) {
                let _ = player.seek_absolute(target_secs);
                sb_toast = Some("SponsorBlock: пропущен спонсор".into());
            }
        }

        let watch_state = active_watch.as_ref().map(|info| WatchOverlayState {
            info,
            position_secs: player.position_secs(),
            buffered_secs: (player.position_secs() + 45.0).min(info.length_secs.max(1.0)),
            is_paused: false,
            speed: 1.0,
            subtitles_enabled: false,
            active_subtitle_lines: &[],
            #[cfg(feature = "sponsorblock")]
            sponsor_segments: &sb_segments,
            #[cfg(not(feature = "sponsorblock"))]
            sponsor_segments: &[],
            sponsor_toast: sb_toast.as_deref(),
            show_osd: true,
        });

        build_frame(&mut dl, &nav, &cfg, &feed, &search_query, watch_state.as_ref());
        let bg = if nav.screen == ActiveScreen::Splash { BG_SPLASH } else { BG_CANVAS };
        if let Some(ref gl) = gles {
            gl.render(&dl, bg, 1920, 1080);
        }
        window.swap_buffers();
        std::thread::sleep(Duration::from_millis(16));
    }
}

fn handle_keyboard_select(
    nav: &mut NavigationState,
    query: &mut String,
    row: usize,
    col: usize,
    innertube: &Arc<InnerTubeClient>,
    feed: &mut FeedPage,
    queued: &mut HashSet<String>,
    http: &Arc<dyn HttpClient>,
    tx: &mpsc::Sender<(String, RgbaImage)>,
) {
    if row == 4 {
        match col {
            0 => query.push(' '),
            1 => query.clear(),
            2 => {
                if !query.trim().is_empty() {
                    if let Ok(res) = innertube.search(query.trim()) {
                        if !res.shelves.is_empty() {
                            *feed = res;
                            enqueue_thumbnails(feed, queued, http, tx);
                        }
                    }
                }
            }
            _ => {}
        }
        return;
    }
    let rows_en: [&[&str]; 4] = [
        &["A", "B", "C", "D", "E", "F", "G", "BS"],
        &["H", "I", "J", "K", "L", "M", "N", "123"],
        &["O", "P", "Q", "R", "S", "T", "U", "RU"],
        &["V", "W", "X", "Y", "Z", "-", "'", "OK"],
    ];
    let rows_ru: [&[&str]; 4] = [
        &["А", "Б", "В", "Г", "Д", "Е", "Ж", "BS"],
        &["З", "И", "Й", "К", "Л", "М", "Н", "О"],
        &["П", "Р", "С", "Т", "У", "Ф", "Х", "EN"],
        &["Ц", "Ч", "Ш", "Щ", "Ы", "Э", "Ю", "Я"],
    ];
    let key = if nav.search_cyrillic { rows_ru[row][col] } else { rows_en[row][col] };
    match key {
        "BS" => { query.pop(); }
        "RU" => nav.search_cyrillic = true,
        "EN" => nav.search_cyrillic = false,
        "123" | "OK" => {}
        ch => query.push_str(&ch.to_lowercase()),
    }
}

fn enqueue_thumbnails(
    feed: &FeedPage,
    queued: &mut HashSet<String>,
    http: &Arc<dyn HttpClient>,
    tx: &mpsc::Sender<(String, RgbaImage)>,
) {
    let mut to_fetch = Vec::new();
    for shelf in feed.shelves.iter().take(3) {
        for item in shelf.items.iter().take(6) {
            if !item.thumbnail_url.is_empty() && queued.insert(item.video_id.clone()) {
                to_fetch.push((item.video_id.clone(), item.thumbnail_url.clone()));
            }
        }
    }
    if to_fetch.is_empty() { return; }
    let http = http.clone();
    let tx = tx.clone();
    std::thread::spawn(move || {
        for (vid, url) in to_fetch {
            if let Ok(resp) = http.execute(&HttpRequest::get(&url)) {
                if resp.status == 200 {
                    if let Some(img) = decode_jpeg_rgba(&resp.body) {
                        let _ = tx.send((vid, img));
                    }
                }
            }
        }
    });
}

fn rich_fallback_feed(cfg: &AppConfig) -> FeedPage {
    let s = rusttube_core::i18n::strings(cfg.language);
    FeedPage {
        chips: vec![
            CategoryChip { title: s.chip_all.into(), browse_params: None, selected: true },
            CategoryChip { title: s.nav_music.into(), browse_params: None, selected: false },
            CategoryChip { title: "Игры".into(), browse_params: None, selected: false },
            CategoryChip { title: s.chip_live.into(), browse_params: None, selected: false },
            CategoryChip { title: s.chip_mixes.into(), browse_params: None, selected: false },
            CategoryChip { title: "Новости".into(), browse_params: None, selected: false },
            CategoryChip { title: "Спорт".into(), browse_params: None, selected: false },
        ],
        shelves: vec![
            Shelf {
                id: "recommended".into(),
                title: "Рекомендуемые".into(),
                subtitle: None,
                continuation_token: None,
                items: vec![
                    VideoItem {
                        video_id: "vid1".into(), title: "Как устроен космос: путешествие к краю Вселенной в 4K".into(),
                        channel_name: "Космос Просто".into(), channel_id: None, channel_avatar_url: None,
                        thumbnail_url: String::new(), duration_text: Some("24:18".into()), duration_secs: Some(1458),
                        views_text: Some("1,4 млн просмотров".into()), published_text: Some("2 дня назад".into()),
                        is_live: false, is_short: false, is_mix: false, playlist_id: None, watched_progress: 0.35, badges: vec![],
                    },
                    VideoItem {
                        video_id: "vid2".into(), title: "Lofi Hip Hop Radio — Музыка для отдыха и учёбы 24/7".into(),
                        channel_name: "Lofi Girl".into(), channel_id: None, channel_avatar_url: None,
                        thumbnail_url: String::new(), duration_text: None, duration_secs: None,
                        views_text: Some("34 тыс. зрителей".into()), published_text: None,
                        is_live: true, is_short: false, is_mix: false, playlist_id: None, watched_progress: 0.0, badges: vec![],
                    },
                    VideoItem {
                        video_id: "vid3".into(), title: "Джем — Лучшие треки для вечера (Без рекламы)".into(),
                        channel_name: "YouTube Music".into(), channel_id: None, channel_avatar_url: None,
                        thumbnail_url: String::new(), duration_text: None, duration_secs: None,
                        views_text: Some("50+ видео".into()), published_text: Some("Обновлено сегодня".into()),
                        is_live: false, is_short: false, is_mix: true, playlist_id: Some("RDvid3".into()), watched_progress: 0.0, badges: vec![],
                    },
                    VideoItem {
                        video_id: "vid4".into(), title: "Полный разбор архитектуры LG webOS и OpenGL ES 2.0".into(),
                        channel_name: "Tech Deep Dive".into(), channel_id: None, channel_avatar_url: None,
                        thumbnail_url: String::new(), duration_text: Some("18:05".into()), duration_secs: Some(1085),
                        views_text: Some("420 тыс. просмотров".into()), published_text: Some("1 неделю назад".into()),
                        is_live: false, is_short: false, is_mix: false, playlist_id: None, watched_progress: 0.0, badges: vec![],
                    },
                ],
            },
            Shelf {
                id: "recent".into(),
                title: "Недавно загруженные".into(),
                subtitle: None,
                continuation_token: None,
                items: vec![
                    VideoItem {
                        video_id: "vid5".into(), title: "Ночной Токио под дождём — Прогулка по Сибуе 60fps".into(),
                        channel_name: "Japan Walks".into(), channel_id: None, channel_avatar_url: None,
                        thumbnail_url: String::new(), duration_text: Some("42:10".into()), duration_secs: Some(2530),
                        views_text: Some("890 тыс. просмотров".into()), published_text: Some("5 часов назад".into()),
                        is_live: false, is_short: false, is_mix: false, playlist_id: None, watched_progress: 0.65, badges: vec![],
                    },
                    VideoItem {
                        video_id: "vid6".into(), title: "Создаём идеальный звук для домашнего кинотеатра".into(),
                        channel_name: "АудиоМания".into(), channel_id: None, channel_avatar_url: None,
                        thumbnail_url: String::new(), duration_text: Some("15:42".into()), duration_secs: Some(942),
                        views_text: Some("128 тыс. просмотров".into()), published_text: Some("1 день назад".into()),
                        is_live: false, is_short: false, is_mix: false, playlist_id: None, watched_progress: 0.0, badges: vec![],
                    },
                    VideoItem {
                        video_id: "vid7".into(), title: "История развития Rust: почему он быстрее C++ в вебе и ТВ".into(),
                        channel_name: "Rust Russia".into(), channel_id: None, channel_avatar_url: None,
                        thumbnail_url: String::new(), duration_text: Some("31:15".into()), duration_secs: Some(1875),
                        views_text: Some("210 тыс. просмотров".into()), published_text: Some("3 дня назад".into()),
                        is_live: false, is_short: false, is_mix: false, playlist_id: None, watched_progress: 0.0, badges: vec![],
                    },
                ],
            },
        ],
        continuation_token: None,
    }
}

fn render_verification_screens(cfg: &AppConfig, out_dir: &PathBuf) {
    let _ = std::fs::create_dir_all(out_dir);
    let feed = rich_fallback_feed(cfg);
    let images: HashMap<String, RgbaImage> = HashMap::new();
    let mut dl = DrawList::default();

    // 1. Splash screen (full logo visible at 0.85)
    let mut nav = NavigationState::with_splash();
    nav.splash_progress = 0.85;
    build_frame(&mut dl, &nav, cfg, &feed, "", None);
    render_to_png(&dl, BG_SPLASH, &images, &out_dir.join("01_splash.png")).unwrap();

    // 2. Home screen (collapsed sidebar, focused card 0)
    let mut nav = NavigationState::default();
    build_frame(&mut dl, &nav, cfg, &feed, "", None);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("02_home.png")).unwrap();

    // 3. Home screen with expanded sidebar focused on Home
    nav.rail_expanded = true;
    nav.focus = FocusZone::SidebarRail { index: 1 };
    build_frame(&mut dl, &nav, cfg, &feed, "", None);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("03_sidebar_expanded.png")).unwrap();

    // 4. Search keyboard screen (Russian Cyrillic)
    let mut nav_s = NavigationState::default();
    nav_s.active_section = NavSection::Search;
    nav_s.screen = ActiveScreen::Browse(NavSection::Search);
    nav_s.focus = FocusZone::SearchKeyboard { row: 0, col: 0 };
    build_frame(&mut dl, &nav_s, cfg, &feed, "космос 4k", None);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("04_search.png")).unwrap();

    // 5. Watch Player OSD with SponsorBlock + Subtitles
    let mut nav_w = NavigationState::default();
    nav_w.push_screen(ActiveScreen::Watch);
    let info = PlaybackInfo {
        video_id: "vid1".into(), title: "Как устроен космос: путешествие к краю Вселенной в 4K".into(),
        channel_name: "Космос Просто".into(), channel_id: None, description: String::new(),
        length_secs: 1458.0, view_count: None, is_live: false, live_info: None,
        video_streams: vec![], audio_streams: vec![], captions: vec![], chapters: vec![],
        related_videos: vec![], mix_playlist_id: Some("RDvid1".into()),
    };
    #[cfg(feature = "sponsorblock")]
    let segs = vec![
        SponsorSegment { uuid: "1".into(), category: "sponsor".into(), start_secs: 180.0, end_secs: 310.0, action_type: "skip".into() },
        SponsorSegment { uuid: "2".into(), category: "intro".into(), start_secs: 0.0, end_secs: 45.0, action_type: "skip".into() },
        SponsorSegment { uuid: "3".into(), category: "outro".into(), start_secs: 1360.0, end_secs: 1458.0, action_type: "skip".into() },
    ];
    #[cfg(not(feature = "sponsorblock"))]
    let segs = Vec::new();
    let watch = WatchOverlayState {
        info: &info, position_secs: 412.0, buffered_secs: 690.0, is_paused: false, speed: 1.0,
        subtitles_enabled: true, active_subtitle_lines: &["Свет от этой галактики шёл до Земли более 13 миллиардов лет."],
        sponsor_segments: &segs, sponsor_toast: Some("SponsorBlock: пропущен спонсор"), show_osd: true,
    };
    build_frame(&mut dl, &nav_w, cfg, &feed, "", Some(&watch));
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("05_watch_osd.png")).unwrap();

    // 6. Settings screen
    let mut nav_set = NavigationState::default();
    nav_set.active_section = NavSection::Settings;
    nav_set.screen = ActiveScreen::Browse(NavSection::Settings);
    nav_set.focus = FocusZone::SettingsList { index: 1 };
    build_frame(&mut dl, &nav_set, cfg, &feed, "", None);
    render_to_png(&dl, BG_CANVAS, &images, &out_dir.join("06_settings.png")).unwrap();

    println!("Rendered 6 verification screens to {}", out_dir.display());
}

fn run_self_test(cfg: &AppConfig) {
    let feed = rich_fallback_feed(cfg);
    let mut nav = NavigationState::with_splash();
    let mut dl = DrawList::default();
    build_frame(&mut dl, &nav, cfg, &feed, "", None);
    assert!(!dl.commands.is_empty());
    nav.handle_key(RemoteKey::Select, 7, &[4, 3], 7);
    assert_eq!(nav.screen, ActiveScreen::Browse(NavSection::Home));
    build_frame(&mut dl, &nav, cfg, &feed, "", None);
    assert!(dl.commands.len() > 20);
    println!("RustTube self-test PASSED ({} draw cmds)", dl.commands.len());
}

#[cfg(all(target_os = "linux", target_arch = "arm"))]
#[no_mangle]
pub unsafe extern "C" fn getauxval(_type: std::os::raw::c_ulong) -> std::os::raw::c_ulong {
    0
}
