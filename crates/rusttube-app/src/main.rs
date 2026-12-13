//! RustTube — Native, ultra-fast, ad-free YouTube for TV client for LG webOS 3.5.

use rusttube_core::config::AppConfig;
use rusttube_core::http::{CurlHttpClient, HttpClient, MockHttpClient};
use rusttube_core::models::{CategoryChip, FeedPage, NavSection, PlaybackInfo, Shelf, VideoItem};
use rusttube_innertube::InnerTubeClient;
use rusttube_player::{HeadlessMediaBackend, PlayerController};
use rusttube_ui::navigation::{ActiveScreen, NavigationState};
use rusttube_ui::renderer::DrawList;
use rusttube_ui::screens::{build_frame, WatchOverlayState};
use rusttube_ui::theme::BG_CANVAS;
use rusttube_webos::{is_webos_runtime, Gles2Renderer, PlatformEvent, WebOsWindow};
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(feature = "sponsorblock")]
use rusttube_sponsorblock::{SkipDirective, SponsorBlockEngine, SponsorSegment};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cfg = AppConfig::load_or_default(&PathBuf::from("rusttube_config.json"));
    if args.iter().any(|a| a == "--self-test") {
        run_self_test(&cfg);
        return;
    }

    let http: Arc<dyn HttpClient> = match CurlHttpClient::try_load() {
        Ok(c) => Arc::new(c),
        Err(_) => Arc::new(MockHttpClient::new()),
    };
    let innertube = InnerTubeClient::new(http, cfg.language, &cfg.region_code);
    let mut feed = innertube.browse_section(NavSection::Home, None).unwrap_or_else(|_| demo_feed(&cfg));
    let mut nav = NavigationState::default();
    let mut player = PlayerController::new(Box::new(HeadlessMediaBackend::new()));
    let mut dl = DrawList::default();
    #[cfg(feature = "sponsorblock")]
    let mut sb_engine = SponsorBlockEngine::default();

    let mut window = match WebOsWindow::open("RustTube", 1920, 1080, is_webos_runtime()) {
        Ok(w) => w,
        Err(e) => { eprintln!("[RustTube] SDL2 unavailable ({}). Use --self-test.", e); return; }
    };
    let gles = Gles2Renderer::try_init().ok();

    'main_loop: loop {
        while let Some(ev) = window.poll_event() {
            match ev {
                PlatformEvent::Quit => break 'main_loop,
                PlatformEvent::Key(key) => {
                    let counts: Vec<usize> = feed.shelves.iter().map(|s| s.items.len()).collect();
                    let prev = nav.active_section;
                    nav.handle_key(key, feed.chips.len(), &counts, 7);
                    if nav.active_section != prev {
                        if let Ok(next) = innertube.browse_section(nav.active_section, None) { feed = next; }
                    }
                }
            }
        }
        #[cfg(feature = "sponsorblock")]
        if nav.screen == ActiveScreen::Watch {
            if let SkipDirective::AutoSkip { target_secs, .. } = sb_engine.evaluate(player.position_secs(), &cfg.sponsorblock) {
                let _ = player.seek_absolute(target_secs);
            }
        }
        build_frame(&mut dl, &nav, &cfg, &feed, "", None);
        if let Some(ref gl) = gles {
            gl.render(&dl, BG_CANVAS, 1920, 1080);
        }
        window.swap_buffers();
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}

fn demo_feed(cfg: &AppConfig) -> FeedPage {
    let s = rusttube_core::i18n::strings(cfg.language);
    FeedPage {
        chips: vec![
            CategoryChip { title: s.chip_all.into(), browse_params: None, selected: true },
            CategoryChip { title: s.chip_mixes.into(), browse_params: None, selected: false },
            CategoryChip { title: s.chip_live.into(), browse_params: None, selected: false },
        ],
        shelves: vec![Shelf {
            id: "home".into(), title: "Рекомендации".into(), subtitle: None, continuation_token: None,
            items: vec![VideoItem {
                video_id: "dQw4w9WgXcQ".into(), title: "RustTube — YouTube TV для LG webOS 3.5".into(),
                channel_name: "RustTube".into(), channel_id: None, channel_avatar_url: None,
                thumbnail_url: String::new(), duration_text: Some("12:34".into()), duration_secs: Some(754),
                views_text: None, published_text: None, is_live: false, is_short: false, is_mix: false,
                playlist_id: None, watched_progress: 0.4, badges: vec![],
            }],
        }],
        continuation_token: None,
    }
}

fn run_self_test(cfg: &AppConfig) {
    let feed = demo_feed(cfg);
    let mut nav = NavigationState::default();
    let mut dl = DrawList::default();
    build_frame(&mut dl, &nav, cfg, &feed, "", None);
    assert!(!dl.commands.is_empty());
    nav.push_screen(ActiveScreen::Watch);
    let info = PlaybackInfo {
        video_id: "dQw4w9WgXcQ".into(), title: "Test".into(), channel_name: "RustTube".into(),
        channel_id: None, description: String::new(), length_secs: 600.0, view_count: None,
        is_live: false, live_info: None, video_streams: vec![], audio_streams: vec![],
        captions: vec![], chapters: vec![], related_videos: vec![], mix_playlist_id: None,
    };
    #[cfg(feature = "sponsorblock")]
    let segs = vec![SponsorSegment { uuid: "1".into(), category: "sponsor".into(), start_secs: 60.0, end_secs: 120.0, action_type: "skip".into() }];
    #[cfg(not(feature = "sponsorblock"))]
    let segs = Vec::new();
    let watch = WatchOverlayState {
        info: &info, position_secs: 150.0, buffered_secs: 200.0, is_paused: false, speed: 1.0,
        subtitles_enabled: true, active_subtitle_lines: &["Субтитры работают!"],
        sponsor_segments: &segs, sponsor_toast: Some("SponsorBlock: пропущен сегмент"), show_osd: true,
    };
    build_frame(&mut dl, &nav, cfg, &feed, "", Some(&watch));
    assert!(dl.commands.len() > 8);
    println!("RustTube self-test PASSED ({} draw cmds)", dl.commands.len());
}

#[cfg(all(target_os = "linux", target_arch = "arm"))]
#[no_mangle]
pub unsafe extern "C" fn getauxval(_type: std::os::raw::c_ulong) -> std::os::raw::c_ulong {
    0
}
