//! RustTube v0.6.1 — Native, ultra-fast, ad-free YouTube for TV client for LG webOS 3.5.
//! Full 1:1 YouTube TV parity: LG webOS SDL_WEBOS_BROKEN_ABI remote control, LRU VRAM
//! texture cache, live InnerTube API (Home, Subscriptions, Music, Shorts, Library, Search,
//! Channel pages, Playlists/Mixes, Watch Next, Chapters, Comments, Live Chat, Continuations),
//! Starfish Media APIs hardware H.264/AAC playback with audio track switching & Shorts 9:16
//! pillarbox, 4-mode SponsorBlock, TimedText ASR subtitles, and persistent config/UserStore.

use rusttube_core::config::{AppConfig, SponsorAction};
use rusttube_core::http::{CurlHttpClient, HttpClient, HttpRequest, MockHttpClient};
use rusttube_core::i18n::Language;
use rusttube_core::jpeg::{decode_image_rgba, RgbaImage};
use rusttube_core::models::{
    AuthTokens, ChannelPage, CommentItem, DeviceCodePrompt, FeedPage,
    LiveChatMessage, LoopMode, NavSection, PlaybackInfo, Playlist, SearchFilter, Shelf, VideoItem,
};
use rusttube_core::storage::UserStore;
use rusttube_innertube::InnerTubeClient;
use rusttube_player::{PlaybackState, PlayerController};
use rusttube_subtitles::{timedtext_json3_url, SubtitleTrackData};
use rusttube_ui::navigation::{ActiveScreen, FocusZone, NavigationState, RemoteKey};
use rusttube_ui::panels::{ContextMenuAction, ContextMenuMode, ContextMenuState, PanelData, PlayerPanel, QUALITIES, SB_CATS, SPEEDS};
use rusttube_ui::renderer::DrawList;
use rusttube_ui::animation::UiAnimState;
use rusttube_ui::screens::{build_frame, FrameExtra, WatchOverlayState};
use rusttube_ui::{DevModeModalInfo, LoungeModalInfo};
use rusttube_innertube::lounge::{self, LoungeCommand, LoungeListener, LoungePairingInfo};
use rusttube_player::{AbrController, AbrDecision};
use rusttube_ui::software::render_to_png;
use rusttube_ui::theme::{BG_CANVAS, BG_SPLASH, BG_TRANSPARENT};
use rusttube_webos::starfish::StarfishMediaBackend;
use rusttube_webos::{is_webos_runtime, Gles2Renderer, PlatformEvent, WebOsWindow};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[cfg(feature = "sponsorblock")]
use rusttube_sponsorblock::{SkipDirective, SponsorBlockClient, SponsorBlockEngine, SponsorSegment};

mod handlers;
use handlers::*;
mod verify;
use verify::*;
mod devmode;

// OAuth2 TV credentials (client_id + client_secret) are dynamically extracted from youtube.com/tv base.js at runtime.

mod state;
use state::*;
mod async_events;
mod input;

fn main() {
    std::panic::set_hook(Box::new(|info| {
        let _ = std::fs::write("/tmp/rusttube_crash.log", format!("{}\n", info));
        eprintln!("[RustTube PANIC] {}", info);
    }));
    let args: Vec<String> = std::env::args().collect();
    let data_dir = AppConfig::persistent_dir();
    let _ = rusttube_core::logger::init(&data_dir);
    rusttube_core::rt_info!(
        "app",
        "RustTube v{} starting (data_dir={})",
        option_env!("RUSTTUBE_APP_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")),
        data_dir.display()
    );
    let cfg_path = data_dir.join("rusttube_config.json");
    let cfg = AppConfig::load_or_default(&cfg_path);
    if args.iter().any(|a| a == "--self-test") {
        run_self_test(&cfg);
        return;
    }
    if let Some(pos) = args.iter().position(|a| a == "--render-screens") {
        let out_dir = args
            .get(pos + 1)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("artifacts_check/screens"));
        render_verification_screens(&cfg, &out_dir);
        return;
    }

    let store = UserStore::load(&data_dir);
    let http: Arc<dyn HttpClient> = match CurlHttpClient::try_load() {
        Ok(c) => Arc::new(c),
        Err(_) => Arc::new(MockHttpClient::new()),
    };
    let innertube = Arc::new(InnerTubeClient::new(http.clone(), cfg.language, &cfg.region_code));
    innertube.set_decipher_cache_dir(data_dir.clone());
    {
        let it_warm = innertube.clone();
        std::thread::spawn(move || {
            it_warm.warmup_decipherer();
        });
    }
    let mut startup_refresh_token: Option<(String, Option<String>, Option<String>, Option<String>)> = None;
    if let Some(ref tok) = store.auth_tokens {
        innertube.set_access_token(Some(tok.access_token.clone()));
        innertube.set_refresh_token(tok.refresh_token.clone());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if tok.expires_at_unix > 0 && now + 120 >= tok.expires_at_unix {
            if let Some(ref rt) = tok.refresh_token {
                startup_refresh_token = Some((
                    rt.clone(),
                    tok.account_name.clone(),
                    tok.account_handle.clone(),
                    tok.account_avatar_url.clone(),
                ));
            }
        }
    }
    #[cfg(feature = "sponsorblock")]
    let sb_client = Arc::new(SponsorBlockClient::new(
        http.clone(),
        cfg.sponsorblock.api_base_url.clone(),
    ));

    let is_webos = is_webos_runtime();
    let (win_w, win_h): (i32, i32) = if is_webos { (1280, 720) } else { (1920, 1080) };
    let mut window = match WebOsWindow::open("RustTube", win_w, win_h, is_webos) {
        Ok(w) => w,
        Err(e) => {
            eprintln!(
                "[RustTube] SDL2 unavailable ({}). Use --self-test or --render-screens.",
                e
            );
            return;
        }
    };
    let mut gles = Gles2Renderer::try_init().ok();
    if let Some(ref mut gl) = gles {
        gl.set_vram_limit_mb(cfg.texture_cache_mb);
    }

    let nav = NavigationState::with_splash();
    let splash_start = Instant::now();
    let (msg_tx, msg_rx) = mpsc::channel::<AsyncMsg>();
    let (thumb_tx, thumb_rx) = mpsc::channel::<(String, RgbaImage, bool)>();
    let mut queued_thumbs: HashSet<String> = HashSet::new();
    let thumb_loader = ThumbnailLoader::new(http.clone(), thumb_tx.clone(), data_dir.join("thumb_cache"));
    let bg_pool = BgTaskPool::new();

    for (i, acc) in store.accounts.iter().enumerate() {
        if let Some(ref url) = acc.account_avatar_url {
            thumb_loader.enqueue_image_url(format!("acc:{}", i), url.clone(), 220, 220, &mut queued_thumbs);
        }
    }
    if startup_refresh_token.is_none() && store.auth_tokens.is_some() {
        spawn_account_sync(&innertube, &msg_tx);
    }
    if let Some((rt, prev_name, prev_handle, prev_av)) = startup_refresh_token {
        let it = innertube.clone();
        let tx = msg_tx.clone();
        std::thread::spawn(move || {
            if let Ok(mut refreshed) = it.refresh_access_token_auto(&rt) {
                it.set_access_token(Some(refreshed.access_token.clone()));
                let (n, h, av) = it.fetch_account_info();
                refreshed.account_name = n.or(prev_name);
                refreshed.account_handle = h.or(prev_handle);
                refreshed.account_avatar_url = av.or(prev_av);
                let _ = tx.send(AsyncMsg::AuthCompleted(refreshed));
            }
        });
    }
    spawn_browse_section(&innertube, NavSection::Home, None, &msg_tx);

    if !cfg.devmode_renew_url.is_empty() {
        let http_dm = http.clone();
        let url_dm = cfg.devmode_renew_url.clone();
        let tx_dm = msg_tx.clone();
        std::thread::spawn(move || {
            let res = devmode::renew_session(&http_dm, &url_dm);
            let _ = tx_dm.send(AsyncMsg::DevModeRenewed(res));
        });
    }
    let feed = FeedPage {
        chips: Vec::new(),
        shelves: Vec::new(),
        subscribed_channels: Vec::new(),
        continuation_token: None,
    };
    let feed_loading = true;
    let feed_error: Option<String> = None;
    let continuation_inflight = false;
    let shelf_continuation_inflight: HashSet<usize> = HashSet::new();

    let search_query = String::new();
    let search_suggestions: Vec<String> = store.search_history.clone();
    let search_filter = SearchFilter::All;

    let active_watch: Option<PlaybackInfo> = None;
    let active_video_item: Option<VideoItem> = None;
    let active_video_id = String::new();
    let watch_queue: Vec<VideoItem> = Vec::new();
    let watch_queue_idx: usize = 0;
    let mut player = PlayerController::new(Box::new(StarfishMediaBackend::new(http.clone())));
    player.set_playback_profile(cfg.playback_profile());
    let _ = player.set_speed(cfg.default_playback_speed);
    let mut ui_anim = UiAnimState::default();
    let mut last_frame_time = Instant::now();
    let needs_redraw = true;
    let mut pending_event: Option<PlatformEvent> = None;
    let mut last_rendered_pos_q: u64 = u64::MAX;
    let mut last_rendered_buf_q: u64 = u64::MAX;
    let mut last_rendered_sub_hash: u64 = 0;
    let mut last_rendered_osd: bool = false;
    let mut last_rendered_pstate: PlaybackState = PlaybackState::Idle;
    let mut last_rendered_toast: bool = false;
    let mut last_rendered_prompt: bool = false;
    let mut last_animating: bool = false;
    let mut dl = DrawList::default();

    let active_panel = PlayerPanel::None;
    let panel_idx: usize = 0;
    let last_settings_idx: usize = 0;
    let loop_mode = LoopMode::Off;
    let active_caption_idx: Option<usize> = None;
    let active_audio_idx: usize = 0;
    let audio_quality_idx: usize = 0;
    let comments: Vec<CommentItem> = Vec::new();
    let comments_next_token: Option<String> = None;
    let comments_inflight = false;
    let live_chat: Vec<LiveChatMessage> = Vec::new();
    let live_chat_token: Option<String> = None;
    let last_chat_poll = Instant::now();
    let show_up_next = false;
    let up_next_idx: usize = 0;
    let autoplay_started: Option<Instant> = None;
    let autoplay_next_item: Option<VideoItem> = None;
    let autoplay_dismissed_for_vid: Option<String> = None;
    let autoplay_focus_btn: usize = 0;

    let active_channel: Option<ChannelPage> = None;
    let channel_tab: usize = 0;
    let channel_cont_inflight = false;
    let active_playlist: Option<Playlist> = None;
    let playlist_idx: usize = 0;
    let playlist_action_focus: Option<usize> = None;
    let playlist_cont_inflight = false;
    let channel_req_gen: u32 = 0;
    let pending_lounge_start: Option<(String, f64)> = None;
    let last_seek_at = Instant::now() - Duration::from_secs(10);
    let shorts_items: Vec<VideoItem> = Vec::new();
    let shorts_idx: usize = 0;

    #[cfg(feature = "sponsorblock")]
    let sb_engine = SponsorBlockEngine::default();
    #[cfg(feature = "sponsorblock")]
    let sb_segments: Vec<SponsorSegment> = Vec::new();
    #[cfg(feature = "sponsorblock")]
    let last_sb_skip_from: Option<f64> = None;
    #[cfg(feature = "sponsorblock")]
    let sb_prompt_seg: Option<SponsorSegment> = None;
    #[cfg(feature = "sponsorblock")]
    let sb_prompt_shown_at: Option<Instant> = None;
    #[cfg(feature = "sponsorblock")]
    let sb_prompt_dismissed_uuid: Option<String> = None;
    #[cfg(feature = "sponsorblock")]
    let sb_muted_active = false;

    let sb_toast: Option<(String, Instant)> = None;
    let subtitles_data: Option<SubtitleTrackData> = None;
    let subtitles_enabled = cfg.subtitles.enabled_by_default;
    let last_osd_activity = Instant::now();
    let osd_force_hidden = false;
    let last_progress_save = Instant::now();
    let device_code_prompt: Option<DeviceCodePrompt> = None;
    let device_code_cancel: Option<Arc<AtomicBool>> = None;
    let device_code_inflight = false;
    let mut screensaver_disabled = false;
    let current_cpn = String::new();
    let playback_started_at = Instant::now();
    let first_watchtime_sent = false;
    let last_watchtime_pos: f64 = 0.0;
    let last_watchtime_sent = Instant::now();
    let is_disliked = false;
    let stream_403_retries: u8 = 0;
    let failed_403_profiles: Vec<String> = Vec::new();
    let stream_403_resume_secs: Option<f64> = None;
    let stream_403_refresh_inflight = false;
    let stream_playing_since: Option<Instant> = None;
    let last_tracked_vid = String::new();

    let mut web_remote_server: Option<devmode::LocalPairingServer> = None;
    if cfg.web_remote_enabled {
        let tx_rem = msg_tx.clone();
        if let Ok(srv) = devmode::LocalPairingServer::start_with_remote(move |cmd| {
            let _ = tx_rem.send(AsyncMsg::RemoteCmd(cmd));
        }) {
            web_remote_server = Some(srv);
        }
    }
    let devmode_modal_info: Option<DevModeModalInfo> = None;
    let last_devmode_renew = Instant::now();
    let lounge_modal_info: Option<LoungeModalInfo> = None;
    let mut _lounge_listener: Option<LoungeListener> = None;
    if !cfg.lounge_screen_id.is_empty() {
        let http_lg = http.clone();
        let sid_lg = cfg.lounge_screen_id.clone();
        let tx_lg = msg_tx.clone();
        std::thread::spawn(move || {
            if let Ok(tok) = lounge::get_lounge_token(&http_lg, &sid_lg) {
                let _ = tx_lg.send(AsyncMsg::LoungePairingReady(Ok(LoungePairingInfo {
                    screen_id: sid_lg,
                    lounge_token: tok,
                    raw_code: String::new(),
                    formatted_code: String::new(),
                })));
            }
        });
    }
    let abr_ctrl = AbrController::new(cfg.max_video_height);
    let mut last_abr_tick = Instant::now();
    let storyboard_sheets: HashMap<String, rusttube_core::jpeg::RgbaImage> = HashMap::new();
    let storyboard_inflight: HashSet<String> = HashSet::new();
    let storyboard_failed: HashMap<String, Instant> = HashMap::new();
    let last_storyboard_key: Option<(String, u32, u32)> = None;
    let storyboard_preview_ready = false;
    let seek_preview_secs: Option<f64> = None;
    let seek_preview_last_input: Option<Instant> = None;
    let preloaded_watch: Option<PreloadedWatch> = None;
    let preload_gen = Arc::new(AtomicU32::new(0));
    let preload_inflight_vid: Option<String> = None;
    let context_menu: Option<ContextMenuState> = None;

    let ryd_dislikes_text: Option<String> = None;
    let mut last_decipher_gc_check = Instant::now();
    let audio_only = false;

    let mut app = AppState {
        cfg_path,
        cfg,
        store,
        http,
        innertube,
        #[cfg(feature = "sponsorblock")]
        sb_client,
        gles,
        nav,
        msg_tx,
        queued_thumbs,
        thumb_loader,
        bg_pool,
        feed,
        feed_loading,
        feed_error,
        continuation_inflight,
        shelf_continuation_inflight,
        search_query,
        search_suggestions,
        search_filter,
        active_watch,
        active_video_item,
        active_video_id,
        watch_queue,
        watch_queue_idx,
        player,
        needs_redraw,
        active_panel,
        panel_idx,
        last_settings_idx,
        loop_mode,
        active_caption_idx,
        active_audio_idx,
        audio_quality_idx,
        comments,
        comments_next_token,
        comments_inflight,
        live_chat,
        live_chat_token,
        last_chat_poll,
        show_up_next,
        up_next_idx,
        autoplay_started,
        autoplay_next_item,
        autoplay_dismissed_for_vid,
        autoplay_focus_btn,
        active_channel,
        channel_tab,
        channel_cont_inflight,
        active_playlist,
        playlist_idx,
        playlist_action_focus,
        playlist_cont_inflight,
        channel_req_gen,
        pending_lounge_start,
        last_seek_at,
        shorts_items,
        shorts_idx,
        shorts_continuation: None,
        shorts_cont_inflight: false,
        #[cfg(feature = "sponsorblock")]
        sb_engine,
        #[cfg(feature = "sponsorblock")]
        sb_segments,
        #[cfg(feature = "sponsorblock")]
        last_sb_skip_from,
        #[cfg(feature = "sponsorblock")]
        sb_prompt_seg,
        #[cfg(feature = "sponsorblock")]
        sb_prompt_shown_at,
        #[cfg(feature = "sponsorblock")]
        sb_prompt_dismissed_uuid,
        #[cfg(feature = "sponsorblock")]
        sb_muted_active,
        sb_toast,
        subtitles_data,
        subtitles_enabled,
        last_osd_activity,
        osd_force_hidden,
        last_progress_save,
        device_code_prompt,
        device_code_cancel,
        device_code_inflight,
        current_cpn,
        playback_started_at,
        first_watchtime_sent,
        last_watchtime_pos,
        last_watchtime_sent,
        is_disliked,
        stream_403_retries,
        failed_403_profiles,
        stream_403_resume_secs,
        stream_403_refresh_inflight,
        stream_playing_since,
        last_tracked_vid,
        web_remote_server,
        devmode_modal_info,
        last_devmode_renew,
        lounge_modal_info,
        _lounge_listener,
        abr_ctrl,
        storyboard_sheets,
        storyboard_inflight,
        storyboard_failed,
        last_storyboard_key,
        storyboard_preview_ready,
        seek_preview_secs,
        seek_preview_last_input,
        preloaded_watch,
        preload_gen,
        preload_inflight_vid,
        context_menu,
        ryd_dislikes_text,
        audio_only,
    };

    'main_loop: loop {
        let frame_start = Instant::now();
        while let Ok(msg) = msg_rx.try_recv() {
            async_events::process_async_msg(&mut app, msg);
        }

        let mut uploaded_this_frame = 0usize;
        let max_uploads = if last_animating { 1 } else { 2 };
        while uploaded_this_frame < max_uploads {
            match thumb_rx.try_recv() {
                Ok((vid, img, prerounded)) => {
                    if let Some(ref mut gl) = app.gles {
                        for evicted_key in gl.upload_image_with_flags(&vid, &img, prerounded) {
                            app.queued_thumbs.remove(&evicted_key);
                        }
                    }
                    uploaded_this_frame += 1;
                    app.needs_redraw = true;
                }
                Err(_) => break,
            }
        }

        if app.nav.screen == ActiveScreen::Splash {
            let elapsed = splash_start.elapsed().as_secs_f32();
            app.nav.splash_progress = (elapsed / 1.8).clamp(0.0, 1.0);
            if elapsed >= 1.8 || (elapsed >= 1.2 && !app.feed_loading) {
                app.nav.open_account_picker(app.store.accounts.len());
            }
        }

        if let Some((_, t0)) = &app.sb_toast {
            if t0.elapsed() > Duration::from_millis(4500) {
                app.sb_toast = None;
                app.needs_redraw = true;
            }
        }

        if app.nav.screen == ActiveScreen::Watch
            && app.active_panel == PlayerPanel::LiveChat
            && app.last_chat_poll.elapsed() > Duration::from_secs(4)
        {
            if let Some(tok) = app.live_chat_token.clone() {
                app.last_chat_poll = Instant::now();
                let it = app.innertube.clone();
                let tx = app.msg_tx.clone();
                let vid = app.active_video_id.clone();
                app.bg_pool.submit_coalesced("live_chat_poll", move || {
                    if let Ok((msgs, next_tok)) = it.fetch_live_chat(&tok) {
                        let _ = tx.send(AsyncMsg::LiveChatLoaded(vid, msgs, next_tok));
                    }
                });
            }
        }

        if !app.cfg.devmode_renew_url.is_empty()
            && app.last_devmode_renew.elapsed() >= Duration::from_secs(12 * 3600)
        {
            app.last_devmode_renew = Instant::now();
            let http_dm = app.http.clone();
            let url_dm = app.cfg.devmode_renew_url.clone();
            let tx_dm = app.msg_tx.clone();
            std::thread::spawn(move || {
                let res = devmode::renew_session(&http_dm, &url_dm);
                let _ = tx_dm.send(AsyncMsg::DevModeRenewed(res));
            });
        }


        while let Some(ev) = pending_event.take().or_else(|| window.poll_event()) {
            if !input::handle_platform_event(&mut app, ev) {
                break 'main_loop;
            }
        }



        // Auto-commit storyboard scrub preview after 850ms of inactivity
        if let (Some(target), Some(last_in)) = (app.seek_preview_secs, app.seek_preview_last_input) {
            if last_in.elapsed() >= Duration::from_millis(850) {
                app.seek_preview_secs = None;
                app.seek_preview_last_input = None;
                let _ = app.player.seek_absolute(target); app.last_seek_at = Instant::now();
                app.needs_redraw = true;
            }
        }

        // Live SponsorBlock evaluation (AutoSkip, PromptSkip, MuteAudio + unmute restore)
        #[cfg(feature = "sponsorblock")]
        if app.nav.screen == ActiveScreen::Watch && app.player.state() == PlaybackState::Playing {
            let cur_pos = app.player.position_secs();
            const SB_PROMPT_AUTO_HIDE_SECS: f32 = 6.0;
            match app.sb_engine.evaluate(cur_pos, &app.cfg.sponsorblock) {
                SkipDirective::AutoSkip { target_secs, segment, .. } => {
                    if app.sb_muted_active {
                        let _ = app.player.set_muted(false);
                        app.sb_muted_active = false;
                    }
                    app.last_sb_skip_from = Some(cur_pos);
                    app.sb_prompt_dismissed_uuid = Some(segment.uuid.clone());
                    app.sb_prompt_seg = None;
                    app.sb_prompt_shown_at = None;
                    let _ = app.player.seek_absolute(target_secs); app.last_seek_at = Instant::now();
                    let lbl = rusttube_ui::panels::sponsor_category_label_ru(&segment.category);
                    app.sb_toast = Some((
                        format!("Пропущено: {} (Зелёная — отмена)", lbl),
                        Instant::now(),
                    ));
                }
                SkipDirective::PromptSkip(seg) => {
                    if app.sb_muted_active {
                        let _ = app.player.set_muted(false);
                        app.sb_muted_active = false;
                    }
                    if app.sb_prompt_dismissed_uuid.as_deref() == Some(seg.uuid.as_str()) {
                        app.sb_prompt_seg = None;
                        app.sb_prompt_shown_at = None;
                    } else {
                        let is_new = app.sb_prompt_seg.as_ref().map(|s| s.uuid.as_str()) != Some(seg.uuid.as_str());
                        if is_new {
                            app.sb_prompt_seg = Some(seg);
                            app.sb_prompt_shown_at = Some(Instant::now());
                        } else if let Some(shown) = app.sb_prompt_shown_at {
                            if shown.elapsed().as_secs_f32() >= SB_PROMPT_AUTO_HIDE_SECS {
                                app.sb_prompt_dismissed_uuid = Some(seg.uuid);
                                app.sb_prompt_seg = None;
                                app.sb_prompt_shown_at = None;
                            }
                        }
                    }
                }
                SkipDirective::MuteAudio(m) => {
                    if m != app.sb_muted_active {
                        let _ = app.player.set_muted(m);
                        app.sb_muted_active = m;
                    }
                }
                SkipDirective::None => {
                    app.sb_prompt_seg = None;
                    app.sb_prompt_shown_at = None;
                    if app.sb_muted_active {
                        let _ = app.player.set_muted(false);
                        app.sb_muted_active = false;
                    }
                }
            }
        }

        // Prevent LG webOS screensaver during active video playback
        let is_actively_playing = matches!(app.nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer)
            && app.player.state() == PlaybackState::Playing;
        if is_actively_playing && !screensaver_disabled {
            window.set_screensaver_enabled(false);
            screensaver_disabled = true;
        } else if !is_actively_playing && screensaver_disabled {
            window.set_screensaver_enabled(true);
            screensaver_disabled = false;
        }

        // End-of-video Loop, Shorts auto-loop & Autoplay Next countdown
        let pos_secs = app.player.position_secs();
        let pstate = app.player.state();
        if matches!(app.nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer)
            && pstate == PlaybackState::Playing
            && pos_secs > 5.0
            && !last_animating
            && app.last_progress_save.elapsed() >= Duration::from_secs(45)
        {
            save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
            app.last_progress_save = Instant::now();
        }
        if matches!(app.nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer)
            && pstate == PlaybackState::Playing
        {
            if pos_secs + 1.0 < app.last_watchtime_pos || pos_secs > app.last_watchtime_pos + 45.0 {
                app.last_watchtime_pos = pos_secs;
                app.last_watchtime_sent = Instant::now();
            }
            let interval = if !app.first_watchtime_sent {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(30)
            };
            if app.store.auth_tokens.is_some() && app.last_watchtime_sent.elapsed() >= interval && pos_secs > app.last_watchtime_pos + 1.0 {
                if let Some(ref w) = app.active_watch {
                    if let Some(ref url) = w.watchtime_url {
                        let it = app.innertube.clone();
                        let url = url.clone();
                        let vid_id = w.video_id.clone();
                        let cpn = app.current_cpn.clone();
                        let st = app.last_watchtime_pos;
                        let len = w.length_secs;
                        let rt = app.playback_started_at.elapsed().as_secs_f64();
                        app.bg_pool.submit_coalesced("watchtime", move || {
                            let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "playing", false);
                        });
                    }
                }
                app.last_watchtime_pos = pos_secs;
                app.last_watchtime_sent = Instant::now();
                app.first_watchtime_sent = true;
            }
        }
        if app.nav.screen == ActiveScreen::ShortsPlayer {
            if let Some(ref info) = app.active_watch {
                let near_end = !info.is_live && info.length_secs > 2.0 && pos_secs >= info.length_secs - 0.4;
                if pstate == PlaybackState::Ended || near_end {
                    let _ = app.player.seek_absolute(0.0);
                    let _ = app.player.play();
                }
            }
        } else if app.nav.screen == ActiveScreen::Watch {
            if let Some(ref info) = app.active_watch {
                // Ultra-optimized background Up-Next pre-resolve (~20s before video end, zero media bytes)
                if app.cfg.autoplay_next
                    && app.loop_mode != LoopMode::SingleVideo
                    && pstate == PlaybackState::Playing
                    && !info.is_live
                    && info.length_secs > 30.0
                    && (info.length_secs - pos_secs) <= 22.0
                    && (info.length_secs - pos_secs) > 1.0
                {
                    if let Some(next_v) = resolve_next_video(
                        &app.active_video_id,
                        &app.watch_queue,
                        app.watch_queue_idx,
                        app.loop_mode,
                        app.active_watch.as_ref(),
                    ) {
                        let already_ready = app.preloaded_watch
                            .as_ref()
                            .map(|p| p.is_fresh_for(&next_v.video_id))
                            .unwrap_or(false);
                        let already_inflight = app.preload_inflight_vid.as_deref() == Some(next_v.video_id.as_str());
                        if !already_ready && !already_inflight {
                            let my_gen = app.preload_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                            app.preload_inflight_vid = Some(next_v.video_id.clone());
                            app.thumb_loader.enqueue_video_items(std::slice::from_ref(&next_v), &mut app.queued_thumbs);
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            let vid = next_v.video_id.clone();
                            let gen_arc = app.preload_gen.clone();
                            std::thread::spawn(move || {
                                let res = it
                                    .fetch_playback_cancellable(&vid, &gen_arc, my_gen)
                                    .map_err(|e| e.to_string());
                                let _ = tx.send(AsyncMsg::PreloadReady(my_gen, vid, res));
                            });
                        }
                    }
                }
                let near_end = !info.is_live && info.length_secs > 10.0 && pos_secs >= info.length_secs - 0.5;
                if pstate == PlaybackState::Ended || near_end {
                    if pos_secs > 2.0 && pos_secs > app.last_watchtime_pos {
                        save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                        if app.store.auth_tokens.is_some() {
                        if let Some(ref url) = info.watchtime_url {
                            let it = app.innertube.clone();
                            let url = url.clone();
                            let vid_id = info.video_id.clone();
                            let cpn = app.current_cpn.clone();
                            let st = app.last_watchtime_pos;
                            let len = info.length_secs;
                            let rt = app.playback_started_at.elapsed().as_secs_f64();
                            app.bg_pool.submit_coalesced("watchtime", move || {
                                let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", true);
                            });
                        }
                        }
                        app.last_watchtime_pos = pos_secs;
                        app.last_watchtime_sent = Instant::now();
                    }
                    if app.loop_mode == LoopMode::SingleVideo {
                        let _ = app.player.seek_absolute(0.0);
                        let _ = app.player.play();
                    } else if app.cfg.autoplay_next && app.autoplay_dismissed_for_vid.as_deref() != Some(app.active_video_id.as_str()) {
                        if app.autoplay_started.is_none() {
                            // Resolve single canonical next video (displayed in UI AND played on OK/timer)
                            let candidate: Option<VideoItem> = {
                                let q_next = if app.watch_queue_idx + 1 < app.watch_queue.len() {
                                    app.watch_queue.get(app.watch_queue_idx + 1).cloned()
                                } else if app.loop_mode == LoopMode::Playlist && !app.watch_queue.is_empty() {
                                    app.watch_queue.first().cloned()
                                } else {
                                    None
                                };
                                q_next
                                    .filter(|v| v.video_id != app.active_video_id)
                                    .or_else(|| {
                                        app.active_watch
                                            .as_ref()
                                            .and_then(|w| w.related_videos.iter().find(|v| v.video_id != app.active_video_id).cloned())
                                    })
                            };
                            if let Some(next_v) = candidate {
                                rusttube_core::rt_info!("autoplay", "countdown started for next video_id={} title={}", next_v.video_id, next_v.title);
                                app.thumb_loader.enqueue_video_items(std::slice::from_ref(&next_v), &mut app.queued_thumbs);
                                app.autoplay_next_item = Some(next_v);
                                app.autoplay_focus_btn = 0;
                                app.autoplay_started = Some(Instant::now());
                            }
                        }
                        if let Some(started) = app.autoplay_started {
                            if started.elapsed() >= Duration::from_secs(5) {
                                app.autoplay_started = None;
                                app.autoplay_dismissed_for_vid = None;
                                app.autoplay_focus_btn = 0;
                                if let Some(next_item) = app.autoplay_next_item.take() {
                                    rusttube_core::rt_info!("autoplay", "timer expired — playing video_id={}", next_item.video_id);
                                    if let Some(pos) = app.watch_queue.iter().position(|v| v.video_id == next_item.video_id) {
                                        app.watch_queue_idx = pos;
                                    }
                                    save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                                    start_video_watch(
                                        &next_item, true, &mut app.nav, &mut app.active_video_id,
                                        &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                                        &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                                        &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                                    &mut app.preloaded_watch, &app.preload_gen,
                                        #[cfg(feature = "sponsorblock")] &app.sb_client,
                                        #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                                        #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        // Track active video changes & SmartTube-style HTTP 403/410 client rotation
        if app.active_video_id != app.last_tracked_vid {
            app.last_tracked_vid = app.active_video_id.clone();
            app.stream_403_retries = 0;
            app.failed_403_profiles.clear();
            app.stream_403_resume_secs = None;
            app.stream_403_refresh_inflight = false;
            app.stream_playing_since = None;
            app.autoplay_started = None;
            app.autoplay_next_item = None;
            app.autoplay_dismissed_for_vid = None;
            app.autoplay_focus_btn = 0;
        }
        let on_video_screen = matches!(app.nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer);
        if on_video_screen && pstate == PlaybackState::Playing {
            let since = app.stream_playing_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(15) {
                app.stream_403_retries = 0;
                app.failed_403_profiles.clear();
            }
        } else {
            app.stream_playing_since = None;
        }
        if on_video_screen
            && pstate == PlaybackState::Error
            && !app.stream_403_refresh_inflight
            && !app.active_video_id.is_empty()
            && app.stream_403_retries < 2
        {
            if let Some(err_str) = app.player.last_error() {
                if err_str.contains("403") || err_str.contains("410") {
                    if let Some(prof) = app.active_watch.as_ref().map(|w| w.stream_profile.clone()) {
                        if !prof.is_empty() && !app.failed_403_profiles.contains(&prof) {
                            app.failed_403_profiles.push(prof);
                        }
                    }
                    app.stream_403_retries += 1;
                    app.stream_403_refresh_inflight = true;
                    app.stream_403_resume_secs = Some(pos_secs);
                    let _ = app.player.stop();
                    let next_prof = app.innertube.switch_next_playback_profile();
                    app.innertube.clear_visitor_data();
                    rusttube_core::rt_warn!(
                        "playback",
                        "HTTP 403/410 retry #{} for video_id={} (excluded={:?}, rotating -> {})",
                        app.stream_403_retries,
                        app.active_video_id,
                        app.failed_403_profiles,
                        next_prof.profile_key()
                    );
                    app.sb_toast = Some((
                        format!("Переключение клиента YouTube ({})...", next_prof.profile_key()),
                        Instant::now(),
                    ));
                    let vid = app.active_video_id.clone();
                    let excl = app.failed_403_profiles.clone();
                    let it = app.innertube.clone();
                    let tx = app.msg_tx.clone();
                    std::thread::spawn(move || {
                        let excl_refs: Vec<&str> = excl.iter().map(|s| s.as_str()).collect();
                        let res = it.fetch_playback_excluding(&vid, &excl_refs).map_err(|e| e.to_string());
                        let _ = tx.send(AsyncMsg::PlaybackReady(vid, res));
                    });
                    app.needs_redraw = true;
                }
            }
        }

        const SUBTITLE_LEAD_MS: u64 = 80;
        let sub_pos_ms = {
            let raw_ms = (pos_secs.max(0.0) * 1000.0) as u64;
            if pstate == PlaybackState::Playing {
                raw_ms.saturating_add(SUBTITLE_LEAD_MS)
            } else {
                raw_ms
            }
        };
        let active_sub_lines: Vec<&str> = if app.subtitles_enabled {
            app.subtitles_data
                .as_ref()
                .map(|d| d.active_lines(sub_pos_ms))
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let show_osd = !app.osd_force_hidden
            && (app.active_panel != PlayerPanel::None
                || app.show_up_next
                || app.autoplay_started.is_some()
                || pstate != PlaybackState::Playing
                || app.last_osd_activity.elapsed() < Duration::from_secs(5));
        let watch_show_osd = app.active_watch.is_some() && show_osd;
        let has_panel = app.active_panel != PlayerPanel::None;
        let sub_hash: u64 = if active_sub_lines.is_empty() {
            0
        } else {
            let mut h: u64 = 14695981039346656037u64;
            for line in &active_sub_lines {
                for b in line.as_bytes() {
                    h ^= *b as u64;
                    h = h.wrapping_mul(1099511628211u64);
                }
                h ^= 0xFF;
                h = h.wrapping_mul(1099511628211u64);
            }
            h
        };
        if app.cfg.anim_ui && app.cfg.anim_subtitles {
            ui_anim.notify_subtitle_hash(sub_hash);
        } else {
            ui_anim.sub_slide_y = 0.0;
        }
        let up_next_len = app.active_watch
            .as_ref()
            .map(|w| w.related_videos.len())
            .unwrap_or(0);
        #[cfg(feature = "sponsorblock")]
        let (sb_prompt_visible, sb_prompt_prog) = if !has_panel && !app.show_up_next && app.autoplay_started.is_none() {
            if app.sb_prompt_seg.is_some() {
                let elapsed = app.sb_prompt_shown_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                (true, (1.0 - elapsed / 6.0).clamp(0.0, 1.0))
            } else {
                (false, 0.0)
            }
        } else {
            (false, 0.0)
        };
        #[cfg(not(feature = "sponsorblock"))]
        let (sb_prompt_visible, sb_prompt_prog) = (false, 0.0);
        ui_anim.notify_watch_ui(app.show_up_next, app.up_next_idx, up_next_len, app.panel_idx, sb_prompt_visible, sb_prompt_prog);
        let animating = !ui_anim.is_settled(&app.nav, watch_show_osd, app.show_up_next, has_panel);
        last_animating = animating;
        let splash_active = app.nav.screen == ActiveScreen::Splash;
        let buffered_secs = app.player.buffered_secs().max(pos_secs);
        let pos_q = (pos_secs * 4.0) as u64;
        let buf_q = (buffered_secs * 2.0) as u64;
        let has_toast = app.sb_toast.is_some();
        #[cfg(feature = "sponsorblock")]
        let has_prompt = app.sb_prompt_seg.is_some();
        #[cfg(not(feature = "sponsorblock"))]
        let has_prompt = false;
        let watch_dirty = on_video_screen
            && (watch_show_osd != last_rendered_osd
                || pstate != last_rendered_pstate
                || sub_hash != last_rendered_sub_hash
                || has_toast != last_rendered_toast
                || has_prompt != last_rendered_prompt
                || ((watch_show_osd || has_panel || app.autoplay_started.is_some())
                    && (pos_q != last_rendered_pos_q || buf_q != last_rendered_buf_q)));

        let fading_textures = app.gles.as_ref().map(|gl| gl.has_fading_textures()).unwrap_or(false);
        let is_playing = on_video_screen && pstate == PlaybackState::Playing;
        let has_active_work = animating
            || splash_active
            || fading_textures
            || app.feed_loading
            || has_toast
            || has_prompt
            || app.seek_preview_secs.is_some()
            || (is_playing && (watch_show_osd || has_panel || app.autoplay_started.is_some()));
        // Fast idle exit BEFORE allocating strings or building FrameExtra/PanelData
        if !app.needs_redraw && !watch_dirty && !animating && !splash_active && !fading_textures && app.seek_preview_secs.is_none() {
            let wait_ms = if has_active_work {
                16
            } else if is_playing && app.subtitles_enabled {
                app.subtitles_data
                    .as_ref()
                    .and_then(|d| d.ms_until_next_change(sub_pos_ms))
                    .map(|d| d.clamp(4, 25) as i32)
                    .unwrap_or(25)
            } else if on_video_screen {
                100
            } else {
                250
            };
            pending_event = window.wait_event_timeout(wait_ms);
            if pending_event.is_some() {
                app.needs_redraw = true;
            }
            continue;
        }

        let now_frame = Instant::now();
        let frame_dt = now_frame.saturating_duration_since(last_frame_time).as_secs_f32().clamp(0.001, 0.10);
        last_frame_time = now_frame;
        app.needs_redraw = animating || splash_active || fading_textures;
        last_rendered_pos_q = pos_q;
        last_rendered_buf_q = buf_q;
        last_rendered_sub_hash = sub_hash;
        last_rendered_osd = watch_show_osd;
        last_rendered_pstate = pstate;
        last_rendered_toast = has_toast;
        last_rendered_prompt = has_prompt;
        ui_anim.step_with_config(frame_dt, &app.nav, watch_show_osd, app.show_up_next, has_panel, &app.cfg);

        let status_msg: Option<String> = match pstate {
            PlaybackState::Error => Some(
                app.player
                    .last_error()
                    .unwrap_or_else(|| "Ошибка воспроизведения потока".into()),
            ),
            _ => None,
        };
        let q_label = if app.cfg.max_video_height == 0 {
            "Авто".to_string()
        } else {
            format!("{}p", app.cfg.max_video_height)
        };
        #[cfg(feature = "sponsorblock")]
        let sb_prompt_txt = app.sb_prompt_seg.as_ref().map(|s| s.category.clone());
        #[cfg(not(feature = "sponsorblock"))]
        let sb_prompt_txt: Option<String> = None;

        if last_decipher_gc_check.elapsed() >= Duration::from_secs(30) {
            last_decipher_gc_check = Instant::now();
            let _ = app.innertube.evict_idle_decipherer();
        }

        // 2. ABR evaluation (once per second during active Watch playback)
        if app.nav.screen == ActiveScreen::Watch
            && app.cfg.abr_enabled
            && !app.audio_only
            && pstate == PlaybackState::Playing
            && app.playback_started_at.elapsed() >= Duration::from_secs(5)
            && app.last_seek_at.elapsed() >= Duration::from_secs(5)
            && app.player.since_last_seek() >= Duration::from_secs(5)
            && last_abr_tick.elapsed() >= Duration::from_secs(1)
        {
            let dt_abr = last_abr_tick.elapsed().as_secs_f64();
            last_abr_tick = Instant::now();
            if let Some(ref info) = app.active_watch {
                if !info.is_live {
                    let (stalls, kbps) = app.player.abr_metrics();
                    let cur_br_kbps = info
                        .video_streams
                        .iter()
                        .filter(|vs| vs.height <= app.abr_ctrl.current_height)
                        .max_by_key(|vs| vs.height)
                        .map(|vs| (vs.bitrate / 1000) as u32)
                        .unwrap_or(0);
                    let elapsed_play = app.playback_started_at.elapsed().as_secs_f64();
                    match app.abr_ctrl.evaluate(elapsed_play, dt_abr, stalls, kbps, cur_br_kbps) {
                        AbrDecision::StepDown(new_h) => {
                            let pos = app.player.position_secs();
                            let start = if pos > 1.0 { pos } else { 0.0 };
                            let _ = app.player.open_playback_at(info.clone(), new_h, Some(app.active_audio_idx), start);
                            app.last_seek_at = Instant::now();
                            app.sb_toast = Some((format!("Автокачество: понижено до {}p (слабая сеть)", new_h), Instant::now()));
                        }
                        AbrDecision::StepUp(new_h) => {
                            let pos = app.player.position_secs();
                            let start = if pos > 1.0 { pos } else { 0.0 };
                            let _ = app.player.open_playback_at(info.clone(), new_h, Some(app.active_audio_idx), start);
                            app.last_seek_at = Instant::now();
                            app.sb_toast = Some((format!("Автокачество: повышено до {}p", new_h), Instant::now()));
                        }
                        AbrDecision::Hold => {}
                    }
                }
            }
        }

        // 3. Rewritten Storyboard seek preview: scrub target, trimmed sheet crop, replace_image, backoff & adjacent prefetch
        if app.nav.screen == ActiveScreen::Watch && (app.seek_preview_secs.is_some() || matches!(app.nav.focus, FocusZone::PlayerSeekbar)) {
            if let Some(ref info) = app.active_watch {
                if !info.is_live {
                    if let Some(ref sb_spec) = info.storyboard {
                        let target_secs = app.seek_preview_secs.unwrap_or(pos_secs);
                        if let Some(frame) = sb_spec.frame_at(target_secs, info.length_secs) {
                            let key_tuple = (frame.sheet_url.clone(), frame.col, frame.row);
                            if let Some(sheet) = app.storyboard_sheets.get(&frame.sheet_url) {
                                if app.last_storyboard_key.as_ref() != Some(&key_tuple) {
                                    let fw = frame.frame_width.max(1);
                                    let fh = frame.frame_height.max(1);
                                    let sx = frame.col.saturating_mul(fw);
                                    let sy = frame.row.saturating_mul(fh);
                                    let cw = fw.min(sheet.width.saturating_sub(sx));
                                    let ch = fh.min(sheet.height.saturating_sub(sy));
                                    if cw > 0 && ch > 0 {
                                        if let Some(cropped) = rusttube_core::jpeg::crop_rgba(sheet, sx, sy, cw, ch) {
                                            if let Some(ref mut gl) = app.gles {
                                                let _ = gl.replace_image("__storyboard_preview", &cropped);
                                            }
                                            app.last_storyboard_key = Some(key_tuple);
                                            app.storyboard_preview_ready = true;
                                            app.needs_redraw = true;
                                        }
                                    }
                                }
                                // Prefetch adjacent sheets (+1, -1) for seamless continuous scrubbing
                                for delta in [1i32, -1i32] {
                                    if let Some(adj_url) = sb_spec.adjacent_sheet_url(frame.sheet_idx, delta) {
                                        let in_backoff = app.storyboard_failed
                                            .get(&adj_url)
                                            .map(|t| t.elapsed() < Duration::from_secs(30))
                                            .unwrap_or(false);
                                        if !app.storyboard_sheets.contains_key(&adj_url)
                                            && !app.storyboard_inflight.contains(&adj_url)
                                            && !in_backoff
                                        {
                                            app.storyboard_inflight.insert(adj_url.clone());
                                            let http_sb = app.http.clone();
                                            let tx_sb = app.msg_tx.clone();
                                            let sb_key = format!("sb:{}", adj_url);
                                            app.bg_pool.submit_coalesced(&sb_key, move || {
                                                let req = rusttube_core::http::HttpRequest::get(&adj_url).with_timeout_ms(5_000);
                                                let ok_img = http_sb
                                                    .execute(&req)
                                                    .ok()
                                                    .filter(|r| r.status == 200)
                                                    .and_then(|r| rusttube_core::jpeg::decode_jpeg_rgba(&r.body));
                                                if let Some(img) = ok_img {
                                                    let _ = tx_sb.send(AsyncMsg::StoryboardSheetReady(adj_url, img));
                                                } else {
                                                    let _ = tx_sb.send(AsyncMsg::StoryboardSheetFailed(adj_url));
                                                }
                                            });
                                        }
                                    }
                                }
                            } else {
                                let in_backoff = app.storyboard_failed
                                    .get(&frame.sheet_url)
                                    .map(|t| t.elapsed() < Duration::from_secs(30))
                                    .unwrap_or(false);
                                if !app.storyboard_inflight.contains(&frame.sheet_url) && !in_backoff {
                                    app.storyboard_inflight.insert(frame.sheet_url.clone());
                                    let http_sb = app.http.clone();
                                    let url_sb = frame.sheet_url.clone();
                                    let tx_sb = app.msg_tx.clone();
                                    let sb_key = format!("sb:{}", url_sb);
                                    app.bg_pool.submit_coalesced(&sb_key, move || {
                                        let req = rusttube_core::http::HttpRequest::get(&url_sb).with_timeout_ms(5_000);
                                        let ok_img = http_sb
                                            .execute(&req)
                                            .ok()
                                            .filter(|r| r.status == 200)
                                            .and_then(|r| rusttube_core::jpeg::decode_jpeg_rgba(&r.body));
                                        if let Some(img) = ok_img {
                                            let _ = tx_sb.send(AsyncMsg::StoryboardSheetReady(url_sb, img));
                                        } else {
                                            let _ = tx_sb.send(AsyncMsg::StoryboardSheetFailed(url_sb));
                                        }
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        let watch_state = app.active_watch.as_ref().map(|info| WatchOverlayState {
            info,
            position_secs: pos_secs,
            buffered_secs,
            is_paused: pstate == PlaybackState::Paused,
            speed: app.player.speed,
            subtitles_enabled: app.subtitles_enabled,
            sponsorblock_enabled: app.cfg.sponsorblock.enabled,
            quality_label: &q_label,
            status_message: status_msg.as_deref(),
            active_subtitle_lines: &active_sub_lines,
            #[cfg(feature = "sponsorblock")]
            sponsor_segments: if app.cfg.sponsorblock.enabled && app.cfg.sponsorblock.show_seekbar_markers { &app.sb_segments } else { &[] },
            #[cfg(not(feature = "sponsorblock"))]
            sponsor_segments: &[],
            sponsor_toast: app.sb_toast.as_ref().map(|(s, _)| s.as_str()),
            sponsor_prompt: sb_prompt_txt.as_deref(),
            show_osd,
            seek_preview_secs: app.seek_preview_secs,
        });

        let autoplay_cd = app.autoplay_started.map(|t| 5u8.saturating_sub(t.elapsed().as_secs() as u8));
        let autoplay_prog = app.autoplay_started
            .map(|t| (t.elapsed().as_secs_f32() / 5.0).clamp(0.0, 1.0))
            .unwrap_or(0.0);
        let is_liked = app.store.is_liked(&app.active_video_id);
        let is_wl = app.store.is_watch_later(&app.active_video_id);
        let is_sub = app.active_watch
            .as_ref()
            .and_then(|w| w.channel_id.as_deref())
            .map(|cid| app.store.is_subscribed(cid))
            .unwrap_or(false);
        let is_ch_sub = app.active_channel
            .as_ref()
            .map(|c| c.is_subscribed.unwrap_or(false) || app.store.is_subscribed(&c.channel_id))
            .unwrap_or(false);
        let shorts_liked = app.shorts_items
            .get(app.shorts_idx)
            .map(|s| app.store.is_liked(&s.video_id))
            .unwrap_or(false);


        let panel_data = PanelData {
            panel: app.active_panel,
            selected_idx: app.panel_idx,
            speed: app.player.speed,
            loop_mode: app.loop_mode,
            active_caption_idx: app.active_caption_idx,
            active_quality_height: app.cfg.max_video_height,
            active_audio_idx: app.active_audio_idx,
            subtitles_enabled: app.subtitles_enabled,
            audio_quality_idx: app.audio_quality_idx,
            comments: &app.comments,
            live_chat: &app.live_chat,
            show_up_next: app.show_up_next,
            up_next_idx: app.up_next_idx,
            autoplay_countdown: autoplay_cd,
            backend_name: app.player.backend_name(),
            buffered_secs,
            is_liked,
            is_disliked: app.is_disliked,
            is_watch_later: is_wl,
            is_subscribed: is_sub,
            position_secs: pos_secs,
            audio_only: app.audio_only,
            ryd_dislikes_text: app.ryd_dislikes_text.as_deref(),
            autoplay_next_video: app.autoplay_next_item.as_ref(),
            autoplay_focus_btn: app.autoplay_focus_btn,
            autoplay_progress: autoplay_prog,
            abr_kbps: app.player.abr_metrics().1,
        };

        let extra = FrameExtra {
            feed_loading: app.feed_loading,
            feed_error: app.feed_error.as_deref(),
            device_code: app.device_code_prompt.as_ref(),
            account_name: app.store
                .auth_tokens
                .as_ref()
                .and_then(|t| t.account_name.as_deref())
                .or_else(|| app.store.auth_tokens.as_ref().map(|_| "Аккаунт Google")),
            active_account_idx: app.store.active_account_idx,
            accounts: &app.store.accounts,
            toast_message: app.sb_toast.as_ref().map(|(s, _)| s.as_str()),
            backend_name: app.player.backend_name(),
            panel_data: Some(panel_data),
            channel: app.active_channel.as_ref(),
            channel_tab: app.channel_tab,
            is_channel_subscribed: if app.nav.screen == ActiveScreen::Watch { is_sub } else { is_ch_sub },
            playlist: app.active_playlist.as_ref(),
            playlist_idx: app.playlist_idx,
            playlist_action_focus: app.playlist_action_focus,
            shorts_items: &app.shorts_items,
            shorts_idx: app.shorts_idx,
            shorts_liked,
            shorts_disliked: app.is_disliked,
            shorts_subtitles_on: app.subtitles_enabled,
            shorts_pos_secs: pos_secs,
            shorts_len_secs: app.active_watch.as_ref().map(|w| w.length_secs).unwrap_or(60.0),
            search_suggestions: &app.search_suggestions,
            search_filter: app.search_filter,
            anim: Some(&ui_anim),
            devmode_modal: app.devmode_modal_info.as_ref(),
            lounge_modal: app.lounge_modal_info.as_ref(),
            storyboard_preview_key: if app.storyboard_preview_ready { Some("__storyboard_preview") } else { None },
            ryd_dislikes_text: app.ryd_dislikes_text.as_deref(),
            audio_only: app.audio_only,
            context_menu: app.context_menu.as_ref(),
        };

        build_frame(&mut dl, &app.nav, &app.cfg, &app.feed, &app.search_query, watch_state.as_ref(), &extra);
        let bg = match app.nav.screen {
            ActiveScreen::Splash => BG_SPLASH,
            ActiveScreen::Watch | ActiveScreen::ShortsPlayer => BG_TRANSPARENT,
            _ => BG_CANVAS,
        };
        if let Some(ref mut gl) = app.gles {
            gl.render(&dl, bg, win_w, win_h);
        }
        window.swap_buffers();
        let elapsed = frame_start.elapsed();
        if !is_webos && elapsed < Duration::from_millis(4) {
            let rem = Duration::from_millis(16).saturating_sub(elapsed);
            if !rem.is_zero() {
                std::thread::sleep(rem);
            }
        }
    }
    rusttube_core::storage::flush_async_writes_sync();
}
