//! RustTube v0.6.1 — Native, ultra-fast, ad-free YouTube for TV client for LG webOS 3.5.
//! Full 1:1 YouTube TV parity: LG webOS SDL_WEBOS_BROKEN_ABI remote control, LRU VRAM
//! texture cache, live InnerTube API (Home, Subscriptions, Music, Shorts, Library, Search,
//! Channel pages, Playlists/Mixes, Watch Next, Chapters, Comments, Live Chat, Continuations),
//! NDL DirectMedia v1 hardware H.264/AAC playback with audio track switching & Shorts 9:16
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

pub(crate) enum AsyncMsg {
    FeedLoaded(NavSection, Result<FeedPage, String>),
    ContinuationLoaded(Result<FeedPage, String>),
    ShelfContinuationLoaded(usize, Result<FeedPage, String>),
    PlaybackReady(String, Result<PlaybackInfo, String>),
    #[cfg(feature = "sponsorblock")]
    SponsorSegments(String, Vec<SponsorSegment>),
    SubtitlesLoaded(String, SubtitleTrackData),
    PlaylistLoaded(Option<String>, Result<Playlist, String>),
    PlaylistContinuationLoaded(String, Result<(Vec<VideoItem>, Option<String>), String>),
    ChannelLoaded(u32, Result<ChannelPage, String>),
    ChannelContinuationLoaded(String, Result<(Vec<VideoItem>, Option<String>), String>),
    CommentsLoaded(String, Vec<CommentItem>),
    LiveChatLoaded(String, Vec<LiveChatMessage>, Option<String>),
    SearchSuggestions(String, Vec<String>),
    DeviceCode(Result<(DeviceCodePrompt, String, String), String>),
    AuthCompleted(AuthTokens),
    AuthFailed(String),
    DevModeUrlReceived(String),
    DevModeRenewed(Result<String, String>),
    RemoteCmd(devmode::RemoteCommand),
    LoungePairingReady(Result<LoungePairingInfo, String>),
    LoungeCmd(LoungeCommand),
    StoryboardSheetReady(String, rusttube_core::jpeg::RgbaImage),
    StoryboardSheetFailed(String),
    PreloadReady(u32, String, Result<PlaybackInfo, String>),
    UserPlaylistsLoaded(Result<Vec<(String, String)>, String>),
    PlaylistAddResult(String, Result<(), String>),
    RydLoaded(String, String),
    DeArrowLoaded(String, String),
}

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
    let mut cfg = AppConfig::load_or_default(&cfg_path);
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

    let mut store = UserStore::load(&data_dir);
    let http: Arc<dyn HttpClient> = match CurlHttpClient::try_load() {
        Ok(c) => Arc::new(c),
        Err(_) => Arc::new(MockHttpClient::new()),
    };
    let innertube = Arc::new(InnerTubeClient::new(http.clone(), cfg.language, &cfg.region_code));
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

    let mut nav = NavigationState::with_splash();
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
    let mut feed = FeedPage {
        chips: Vec::new(),
        shelves: Vec::new(),
        continuation_token: None,
    };
    let mut feed_loading = true;
    let mut feed_error: Option<String> = None;
    let mut continuation_inflight = false;
    let mut shelf_continuation_inflight: HashSet<usize> = HashSet::new();

    let mut search_query = String::new();
    let mut search_suggestions: Vec<String> = store.search_history.clone();
    let mut search_filter = SearchFilter::All;

    let mut active_watch: Option<PlaybackInfo> = None;
    let mut active_video_item: Option<VideoItem> = None;
    let mut active_video_id = String::new();
    let mut watch_queue: Vec<VideoItem> = Vec::new();
    let mut watch_queue_idx: usize = 0;
    let mut player = PlayerController::new(Box::new(StarfishMediaBackend::new(http.clone())));
    player.set_playback_profile(cfg.playback_profile());
    let _ = player.set_speed(cfg.default_playback_speed);
    let mut ui_anim = UiAnimState::default();
    let mut last_frame_time = Instant::now();
    let mut needs_redraw = true;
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

    let mut active_panel = PlayerPanel::None;
    let mut panel_idx: usize = 0;
    let mut last_settings_idx: usize = 0;
    let mut loop_mode = LoopMode::Off;
    let mut active_caption_idx: Option<usize> = None;
    let mut active_audio_idx: usize = 0;
    let mut audio_quality_idx: usize = 0;
    let mut comments: Vec<CommentItem> = Vec::new();
    let mut live_chat: Vec<LiveChatMessage> = Vec::new();
    let mut live_chat_token: Option<String> = None;
    let mut last_chat_poll = Instant::now();
    let mut show_up_next = false;
    let mut up_next_idx: usize = 0;
    let mut autoplay_started: Option<Instant> = None;
    let mut autoplay_next_item: Option<VideoItem> = None;
    let mut autoplay_dismissed_for_vid: Option<String> = None;
    let mut autoplay_focus_btn: usize = 0;

    let mut active_channel: Option<ChannelPage> = None;
    let mut channel_tab: usize = 0;
    let mut channel_cont_inflight = false;
    let mut active_playlist: Option<Playlist> = None;
    let mut playlist_idx: usize = 0;
    let mut playlist_action_focus: Option<usize> = None;
    let mut playlist_cont_inflight = false;
    let mut channel_req_gen: u32 = 0;
    let mut pending_lounge_start: Option<(String, f64)> = None;
    let mut last_seek_at = Instant::now() - Duration::from_secs(10);
    let mut shorts_items: Vec<VideoItem> = Vec::new();
    let mut shorts_idx: usize = 0;

    #[cfg(feature = "sponsorblock")]
    let mut sb_engine = SponsorBlockEngine::default();
    #[cfg(feature = "sponsorblock")]
    let mut sb_segments: Vec<SponsorSegment> = Vec::new();
    #[cfg(feature = "sponsorblock")]
    let mut last_sb_skip_from: Option<f64> = None;
    #[cfg(feature = "sponsorblock")]
    let mut sb_prompt_seg: Option<SponsorSegment> = None;
    #[cfg(feature = "sponsorblock")]
    let mut sb_prompt_shown_at: Option<Instant> = None;
    #[cfg(feature = "sponsorblock")]
    let mut sb_prompt_dismissed_uuid: Option<String> = None;
    #[cfg(feature = "sponsorblock")]
    let mut sb_muted_active = false;

    let mut sb_toast: Option<(String, Instant)> = None;
    let mut subtitles_data: Option<SubtitleTrackData> = None;
    let mut subtitles_enabled = cfg.subtitles.enabled_by_default;
    let mut last_osd_activity = Instant::now();
    let mut osd_force_hidden = false;
    let mut last_progress_save = Instant::now();
    let mut device_code_prompt: Option<DeviceCodePrompt> = None;
    let mut device_code_cancel: Option<Arc<AtomicBool>> = None;
    let mut device_code_inflight = false;
    let mut screensaver_disabled = false;
    let mut current_cpn = String::new();
    let mut playback_started_at = Instant::now();
    let mut first_watchtime_sent = false;
    let mut last_watchtime_pos: f64 = 0.0;
    let mut last_watchtime_sent = Instant::now();
    let mut is_disliked = false;
    let mut stream_403_retries: u8 = 0;
    let mut failed_403_profiles: Vec<String> = Vec::new();
    let mut stream_403_resume_secs: Option<f64> = None;
    let mut stream_403_refresh_inflight = false;
    let mut stream_playing_since: Option<Instant> = None;
    let mut last_tracked_vid = String::new();

    let mut web_remote_server: Option<devmode::LocalPairingServer> = None;
    if cfg.web_remote_enabled {
        let tx_rem = msg_tx.clone();
        if let Ok(srv) = devmode::LocalPairingServer::start_with_remote(move |cmd| {
            let _ = tx_rem.send(AsyncMsg::RemoteCmd(cmd));
        }) {
            web_remote_server = Some(srv);
        }
    }
    let mut devmode_modal_info: Option<DevModeModalInfo> = None;
    let mut last_devmode_renew = Instant::now();
    let mut lounge_modal_info: Option<LoungeModalInfo> = None;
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
    let mut abr_ctrl = AbrController::new(cfg.max_video_height);
    let mut last_abr_tick = Instant::now();
    let mut storyboard_sheets: HashMap<String, rusttube_core::jpeg::RgbaImage> = HashMap::new();
    let mut storyboard_inflight: HashSet<String> = HashSet::new();
    let mut storyboard_failed: HashMap<String, Instant> = HashMap::new();
    let mut last_storyboard_key: Option<(String, u32, u32)> = None;
    let mut storyboard_preview_ready = false;
    let mut seek_preview_secs: Option<f64> = None;
    let mut seek_preview_last_input: Option<Instant> = None;
    let mut preloaded_watch: Option<PreloadedWatch> = None;
    let preload_gen = Arc::new(AtomicU32::new(0));
    let mut preload_inflight_vid: Option<String> = None;
    let mut context_menu: Option<ContextMenuState> = None;
    let mut select_hold_start: Option<Instant> = None;
    let mut select_long_press_fired = false;
    let mut ryd_dislikes_text: Option<String> = None;
    let mut last_decipher_gc_check = Instant::now();
    let mut audio_only = false;

    'main_loop: loop {
        let frame_start = Instant::now();
        while let Ok(msg) = msg_rx.try_recv() {
            needs_redraw = true;
            match msg {
                AsyncMsg::FeedLoaded(sec, res) => {
                    let is_initial_home = sec == NavSection::Home
                        && matches!(nav.screen, ActiveScreen::Splash | ActiveScreen::AccountPicker);
                    if sec != nav.active_section && !is_initial_home {
                        continue;
                    }
                    feed_loading = false;
                    continuation_inflight = false;
                    shelf_continuation_inflight.clear();
                    match res {
                        Ok(mut loaded) => {
                            if sec == NavSection::Library {
                                prepend_local_library_shelves(&store, &mut loaded);
                            }
                            filter_hidden_feed(&store, &mut loaded);
                            apply_watched_progress(&store, &mut loaded);
                            if !loaded.shelves.is_empty() {
                                if sec == NavSection::Shorts {
                                    shorts_items = loaded
                                        .shelves
                                        .iter()
                                        .flat_map(|s| s.items.iter().cloned())
                                        .collect();
                                }
                                feed = loaded;
                                feed_error = None;
                                thumb_loader.enqueue_thumbnails(&feed, &mut queued_thumbs);
                            } else if matches!(sec, NavSection::Subscriptions | NavSection::Library) && store.auth_tokens.is_none() {
                                feed = loaded;
                                feed_error = None;
                            } else {
                                feed_error = Some("YouTube вернул пустую ленту".into());
                            }
                        }
                        Err(e) => {
                            if sec == NavSection::Library {
                                let mut local = FeedPage {
                                    chips: Vec::new(),
                                    shelves: Vec::new(),
                                    continuation_token: None,
                                };
                                prepend_local_library_shelves(&store, &mut local);
                                if !local.shelves.is_empty() {
                                    feed = local;
                                        feed_error = None;
                                    thumb_loader.enqueue_thumbnails(&feed, &mut queued_thumbs);
                                } else {
                                    feed_error = Some(e);
                                }
                            } else {
                                feed_error = Some(e);
                            }
                        }
                    }
                }
                AsyncMsg::ContinuationLoaded(res) => {
                    continuation_inflight = false;
                    if let Ok(mut more) = res {
                        filter_hidden_feed(&store, &mut more);
                        apply_watched_progress(&store, &mut more);
                        feed.continuation_token = more.continuation_token.take();
                        if !more.shelves.is_empty() {
                            thumb_loader.enqueue_thumbnails(&more, &mut queued_thumbs);
                            feed.shelves.extend(more.shelves);
                        }
                    }
                }
                AsyncMsg::ShelfContinuationLoaded(shelf_idx, res) => {
                    shelf_continuation_inflight.remove(&shelf_idx);
                    if let Ok(mut more) = res {
                        filter_hidden_feed(&store, &mut more);
                        apply_watched_progress(&store, &mut more);
                        thumb_loader.enqueue_thumbnails(&more, &mut queued_thumbs);
                        if let Some(target_shelf) = feed.shelves.get_mut(shelf_idx) {
                            target_shelf.continuation_token = more.continuation_token.take();
                            let mut existing: HashSet<String> = target_shelf
                                .items
                                .iter()
                                .map(|v| v.video_id.clone())
                                .collect();
                            for s in more.shelves {
                                if target_shelf.continuation_token.is_none() && s.continuation_token.is_some() {
                                    target_shelf.continuation_token = s.continuation_token;
                                }
                                for item in s.items {
                                    if existing.insert(item.video_id.clone()) {
                                        target_shelf.items.push(item);
                            }
                        }
                    }
                        }
                    }
                }
                AsyncMsg::PlaybackReady(vid, res) => {
                    if vid == active_video_id {
                        stream_403_refresh_inflight = false;
                        match res {
                            Ok(mut info) => {
                                filter_hidden_items(&store, &mut info.related_videos);
                                apply_progress_to_items(&store, &mut info.related_videos);
                                if !info.related_videos.is_empty() {
                                    thumb_loader.enqueue_video_items(&info.related_videos, &mut queued_thumbs);
                                    if watch_queue.is_empty() {
                                        watch_queue = info.related_videos.clone();
                                        watch_queue_idx = 0;
                                    }
                                }
                                for (i, ch) in info.chapters.iter().enumerate() {
                                    if let Some(ref url) = ch.thumbnail_url {
                                        thumb_loader.enqueue_image_url(
                                            format!("ch:{}:{}", info.video_id, i),
                                            url.clone(),
                                            160,
                                            90,
                                            &mut queued_thumbs,
                                        );
                                    }
                                }
                                if let Some((idx, track)) =
                                    pick_subtitle_track(&info, &cfg.subtitles.preferred_language)
                                {
                                    active_caption_idx = Some(idx);
                                    spawn_fetch_subtitles(
                                        &http,
                                        track,
                                        &cfg.subtitles.preferred_language,
                                        &vid,
                                        &msg_tx,
                                    );
                                } else {
                                    active_caption_idx = None;
                                }
                                if let Some(ref ctok) = info.comments_continuation {
                                    let it = innertube.clone();
                                    let tx = msg_tx.clone();
                                    let tok = ctok.clone();
                                    let v = vid.clone();
                                    std::thread::spawn(move || {
                                        if let Ok((items, _)) = it.fetch_comments(&tok) {
                                            let _ = tx.send(AsyncMsg::CommentsLoaded(v, items));
                                        }
                                    });
                                }
                                if let Some(ref li) = info.live_info {
                                    live_chat_token = li.live_chat_continuation.clone();
                                }
                                active_audio_idx = rusttube_player::selector::default_audio_index(&info).unwrap_or(0);
                                is_disliked = false;
                        abr_ctrl.reset(cfg.max_video_height);
                        storyboard_sheets.clear();
                        storyboard_inflight.clear();
                        storyboard_failed.clear();
                        last_storyboard_key = None;
                        storyboard_preview_ready = false;
                        seek_preview_secs = None;
                        seek_preview_last_input = None;
                        if let Some(ref mut gl) = gles {
                            gl.remove_image("__storyboard_preview");
                        }
                        ryd_dislikes_text = None;
                        #[cfg(feature = "sponsorblock")]
                        if cfg.ryd_enabled {
                            let http_ryd = http.clone();
                            let vid_ryd = info.video_id.clone();
                            let tx_ryd = msg_tx.clone();
                            bg_pool.submit_coalesced("ryd_votes", move || {
                                if let Ok(v) = rusttube_sponsorblock::ryd_dearrow::fetch_ryd_votes(&http_ryd, &vid_ryd) {
                                    let txt = rusttube_sponsorblock::ryd_dearrow::format_compact_count_ru(v.dislikes);
                                    let _ = tx_ryd.send(AsyncMsg::RydLoaded(vid_ryd, txt));
                                }
                            });
                        }
                        #[cfg(feature = "sponsorblock")]
                        if cfg.dearrow_enabled {
                            let http_da = http.clone();
                            let vid_da = info.video_id.clone();
                            let tx_da = msg_tx.clone();
                            bg_pool.submit_coalesced("dearrow_branding", move || {
                                if let Some(b) = rusttube_sponsorblock::ryd_dearrow::fetch_dearrow_branding(&http_da, &vid_da) {
                                    if let Some(title) = b.title {
                                        let _ = tx_da.send(AsyncMsg::DeArrowLoaded(vid_da, title));
                                    }
                                }
                            });
                        }
                                current_cpn = if !info.tracking_cpn.is_empty() {
                                    info.tracking_cpn.clone()
                                } else {
                                    rusttube_innertube::actions::generate_cpn(&vid)
                                };
                                let local_resume = store.resume_position(&vid);
                                let server_resume = active_video_item
                                    .as_ref()
                                    .and_then(|item| {
                                        if item.watched_progress > 0.01 && item.watched_progress < 0.96 && info.length_secs > 15.0 {
                                            Some((item.watched_progress as f64) * info.length_secs)
                                        } else {
                                            None
                                        }
                                    })
                                    .unwrap_or(0.0);
                                let refresh_resume = stream_403_resume_secs.take().unwrap_or(0.0);
                                let lounge_resume = pending_lounge_start
                                    .as_ref()
                                    .and_then(|(lvid, ls)| if lvid == &vid { Some(*ls) } else { None })
                                    .unwrap_or(0.0);
                                if lounge_resume > 0.0 {
                                    pending_lounge_start = None;
                                }
                                let base_resume = if local_resume > server_resume { local_resume } else { server_resume };
                                let resume_pos = if lounge_resume > 1.0 {
                                    lounge_resume
                                } else if refresh_resume > 1.0 {
                                    refresh_resume
                                } else {
                                    base_resume
                                };
                                let will_resume = (lounge_resume > 1.0 || resume_pos > 5.0)
                                    && (info.length_secs <= 0.0 || resume_pos + 15.0 < info.length_secs);
                                let start_pos = if will_resume { resume_pos } else { 0.0 };
                                player.set_playback_profile(cfg.playback_profile());
                                let _ = player.open_playback_at(
                                    info.clone(),
                                    cfg.max_video_height,
                                    Some(active_audio_idx),
                                    start_pos,
                                );
                                last_watchtime_pos = start_pos;
                                last_watchtime_sent = Instant::now();
                                playback_started_at = Instant::now();
                                first_watchtime_sent = false;
                                if let Some(ref card) = active_video_item { if (info.title.is_empty() || info.title == vid) && !card.title.is_empty() { info.title = card.title.clone(); } if info.channel_name.is_empty() && !card.channel_name.is_empty() { info.channel_name = card.channel_name.clone(); } }
                                if let (Some(ref cid), Some(ref av)) = (info.channel_id.as_ref(), info.channel_avatar_url.as_ref()) {
                                    thumb_loader.enqueue_image_url(format!("av:{}", cid), (*av).clone(), 160, 160, &mut queued_thumbs);
                                }
                                active_watch = Some(info);
                                save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                if store.auth_tokens.is_some() {
                                if let Some(ref w) = active_watch {
                                    if let Some(ref url) = w.playback_url {
                                        let it = innertube.clone();
                                        let url = url.clone();
                                        let vid_id = w.video_id.clone();
                                        let cpn = current_cpn.clone();
                                        let len = w.length_secs;
                                        std::thread::spawn(move || {
                                            let _ = it.report_playback_start(&url, &vid_id, &cpn, len);
                                        });
                                    }
                                }
                                }
                                autoplay_started = None;
                                osd_force_hidden = false;
                                last_osd_activity = Instant::now();
                                last_progress_save = Instant::now();
                            }
                            Err(e) => {
                                sb_toast = Some((format!("Ошибка видео: {}", e), Instant::now()));
                            }
                        }
                    }
                }
                #[cfg(feature = "sponsorblock")]
                AsyncMsg::SponsorSegments(vid, segs) => {
                    if vid == active_video_id {
                        sb_engine.load_segments(segs.clone());
                        sb_segments = segs;
                        sb_prompt_seg = None;
                        sb_prompt_shown_at = None;
                        sb_prompt_dismissed_uuid = None;
                    }
                }
                AsyncMsg::SubtitlesLoaded(vid, track) => {
                    if vid == active_video_id {
                        subtitles_data = Some(track);
                    }
                }
                AsyncMsg::PlaylistLoaded(seed_vid, res) => {
                    playlist_cont_inflight = false;
                    match res {
                        Ok(mut pl) if !pl.items.is_empty() => {
                            filter_hidden_items(&store, &mut pl.items);
                            if pl.items.is_empty() {
                                sb_toast = Some(("Плейлист пуст".into(), Instant::now()));
                                continue;
                            }
                            apply_progress_to_items(&store, &mut pl.items);
                            thumb_loader.enqueue_video_items(&pl.items, &mut queued_thumbs);
                            let is_mix = pl.is_mix || pl.playlist_id.starts_with("RD");
                            if is_mix {
                                let start_idx = seed_vid
                                    .as_deref()
                                    .and_then(|sv| pl.items.iter().position(|it| it.video_id == sv))
                                    .unwrap_or(0);
                                watch_queue = pl.items.clone();
                                watch_queue_idx = start_idx;
                                let first_item = pl.items[start_idx].clone();
                                active_playlist = Some(pl);
                                playlist_idx = start_idx;
                                playlist_action_focus = None;
                                start_video_watch(
                                    &first_item, true, &mut nav, &mut active_video_id,
                                    &mut active_video_item, &mut active_watch, &mut player,
                                    &mut subtitles_data, &mut comments, &mut live_chat,
                                    &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                    #[cfg(feature = "sponsorblock")] &sb_client,
                                    #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                    #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                );
                                sb_toast = Some(("Джем запущен".into(), Instant::now()));
                            } else {
                                watch_queue = pl.items.clone();
                                watch_queue_idx = 0;
                                active_playlist = Some(pl);
                                playlist_idx = 0;
                                playlist_action_focus = None;
                                nav.push_screen(ActiveScreen::PlaylistMix);
                                sb_toast = Some(("Плейлист загружен".into(), Instant::now()));
                            }
                        }
                        Ok(_) => sb_toast = Some(("Плейлист пуст".into(), Instant::now())),
                        Err(e) => sb_toast = Some((format!("Плейлист: {}", e), Instant::now())),
                    }
                }
                AsyncMsg::PlaylistContinuationLoaded(pid, res) => {
                    playlist_cont_inflight = false;
                    if let Ok((mut more, next_tok)) = res {
                        filter_hidden_items(&store, &mut more);
                        apply_progress_to_items(&store, &mut more);
                        thumb_loader.enqueue_video_items(&more, &mut queued_thumbs);
                        if let Some(ref mut pl) = active_playlist {
                            if pl.playlist_id == pid {
                                for it in more {
                                    if !pl.items.iter().any(|e| e.video_id == it.video_id) {
                                        pl.items.push(it);
                                    }
                                }
                                pl.continuation_token = next_tok;
                            }
                        }
                    }
                }
                AsyncMsg::ChannelLoaded(req_gen, res) => {
                    if req_gen != channel_req_gen {
                        continue;
                    }
                    channel_cont_inflight = false;
                    match res {
                        Ok(mut ch) => {
                            if let Some(ref bn) = ch.banner_url {
                                thumb_loader.enqueue_image_url(format!("bn:{}", ch.channel_id), bn.clone(), 1280, 240, &mut queued_thumbs);
                            }
                            if let Some(ref av) = ch.avatar_url {
                                thumb_loader.enqueue_image_url(format!("av:{}", ch.channel_id), av.clone(), 160, 160, &mut queued_thumbs);
                            }
                            if ch.is_subscribed && !store.is_subscribed(&ch.channel_id) {
                                store.toggle_subscribe(&ch.channel_id, &ch.title);
                            } else if store.is_subscribed(&ch.channel_id) {
                                ch.is_subscribed = true;
                            }
                            for sh in &mut ch.shelves {
                                filter_hidden_items(&store, &mut sh.items);
                                apply_progress_to_items(&store, &mut sh.items);
                                thumb_loader.enqueue_video_items(&sh.items, &mut queued_thumbs);
                            }
                            active_channel = Some(ch);
                            if sb_toast.as_ref().map(|(m, _)| m == "Открытие канала...").unwrap_or(false) {
                                sb_toast = None;
                            }
                            if nav.screen != ActiveScreen::Channel {
                                channel_tab = 0;
                                nav.push_screen(ActiveScreen::Channel);
                            } else {
                                nav.reset_feed_scroll();
                            }
                        }
                        Err(e) => sb_toast = Some((format!("Канал: {}", e), Instant::now())),
                    }
                }
                AsyncMsg::ChannelContinuationLoaded(cid, res) => {
                    channel_cont_inflight = false;
                    if let Ok((mut more, next_tok)) = res {
                        filter_hidden_items(&store, &mut more);
                        apply_progress_to_items(&store, &mut more);
                        thumb_loader.enqueue_video_items(&more, &mut queued_thumbs);
                        if let Some(ref mut ch) = active_channel {
                            if ch.channel_id == cid {
                                if let Some(sh) = ch.shelves.first_mut() {
                                    for it in more {
                                        if !sh.items.iter().any(|e| e.video_id == it.video_id) {
                                            sh.items.push(it);
                                        }
                                    }
                                    sh.continuation_token = next_tok.clone();
                                }
                                ch.continuation_token = next_tok;
                            }
                        }
                    }
                }
                AsyncMsg::CommentsLoaded(vid, items) => {
                    if vid == active_video_id {
                        comments = items;
                    }
                }
                AsyncMsg::LiveChatLoaded(vid, msgs, next_tok) => {
                    if vid == active_video_id {
                        live_chat.extend(msgs);
                        if live_chat.len() > 80 {
                            let drop_n = live_chat.len() - 80;
                            live_chat.drain(0..drop_n);
                        }
                        if next_tok.is_some() {
                            live_chat_token = next_tok;
                        }
                    }
                }
                AsyncMsg::SearchSuggestions(q, sugs) => {
                    if q == search_query {
                        search_suggestions = sugs;
                    }
                }
                AsyncMsg::DeviceCode(res) => {
                    device_code_inflight = false;
                    if let Some(prev) = device_code_cancel.take() {
                        prev.store(true, Ordering::Relaxed);
                    }
                    match res {
                        Ok((dc, cid, csec)) => {
                            let cancel = Arc::new(AtomicBool::new(false));
                            device_code_cancel = Some(cancel.clone());
                            let it = innertube.clone();
                            let tx = msg_tx.clone();
                            let code = dc.device_code.clone();
                            let interval = dc.interval_secs.max(5);
                            std::thread::spawn(move || {
                                for _ in 0..60 {
                                    let mut waited = 0u64;
                                    while waited < interval * 10 {
                                        if cancel.load(Ordering::Relaxed) {
                                            return;
                                        }
                                        std::thread::sleep(Duration::from_millis(100));
                                        waited += 1;
                                    }
                                    if cancel.load(Ordering::Relaxed) {
                                        return;
                                    }
                                    match it.poll_device_token(&cid, &csec, &code) {
                                        Ok(Some(mut tokens)) => {
                                            if cancel.load(Ordering::Relaxed) {
                                                return;
                                            }
                                            it.set_access_token(Some(tokens.access_token.clone()));
                                            let (acc_name, acc_handle, acc_avatar) = it.fetch_account_info();
                                            tokens.account_name = acc_name;
                                            tokens.account_handle = acc_handle;
                                            tokens.account_avatar_url = acc_avatar;
                                            if !cancel.load(Ordering::Relaxed) {
                                                let _ = tx.send(AsyncMsg::AuthCompleted(tokens));
                                            }
                                            break;
                                        }
                                        Ok(None) => {}
                                        Err(e) => {
                                            if !cancel.load(Ordering::Relaxed) {
                                                let _ = tx.send(AsyncMsg::AuthFailed(e.to_string()));
                                            }
                                            break;
                                        }
                                    }
                                }
                            });
                            device_code_prompt = Some(dc);
                        }
                        Err(e) => sb_toast = Some((format!("OAuth2: {}", e), Instant::now())),
                    }
                }
                AsyncMsg::AuthFailed(err) => {
                    device_code_inflight = false;
                    if let Some(prev) = device_code_cancel.take() {
                        prev.store(true, Ordering::Relaxed);
                    }
                    device_code_prompt = None;
                    sb_toast = Some((err, Instant::now()));
                }
                AsyncMsg::AuthCompleted(tokens) => {
                    innertube.set_access_token(Some(tokens.access_token.clone()));
                    innertube.set_refresh_token(tokens.refresh_token.clone());
                    store.add_or_update_account(tokens);
                    for (i, acc) in store.accounts.iter().enumerate() {
                        if let Some(ref url) = acc.account_avatar_url {
                            thumb_loader.enqueue_image_url(format!("acc:{}", i), url.clone(), 220, 220, &mut queued_thumbs);
                        }
                    }
                    device_code_inflight = false;
                    if let Some(prev) = device_code_cancel.take() {
                        prev.store(true, Ordering::Relaxed);
                    }
                    device_code_prompt = None;
                    nav.active_section = NavSection::Home;
                    nav.screen = ActiveScreen::Browse(NavSection::Home);
                    nav.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
                    feed_loading = true;
                    feed_error = None;
                    spawn_browse_section(&innertube, NavSection::Home, None, &msg_tx);
                    sb_toast = Some(("Вход в аккаунт Google выполнен".into(), Instant::now()));
                }
                AsyncMsg::DevModeUrlReceived(url) => {
                    cfg.devmode_renew_url = url.clone();
                    let _ = cfg.save(&cfg_path);
                    devmode_modal_info = None;
                    last_devmode_renew = Instant::now();
                    let http_dm = http.clone();
                    let tx_dm = msg_tx.clone();
                    std::thread::spawn(move || {
                        let res = devmode::renew_session(&http_dm, &url);
                        let _ = tx_dm.send(AsyncMsg::DevModeRenewed(res));
                    });
                    sb_toast = Some(("Ссылка DevMode сохранена, продлеваем...".into(), Instant::now()));
                }
                AsyncMsg::DevModeRenewed(res) => match res {
                    Ok(msg) => sb_toast = Some((msg, Instant::now())),
                    Err(e) => sb_toast = Some((e, Instant::now())),
                }
                AsyncMsg::RemoteCmd(cmd) => {
                    match cmd {
                        devmode::RemoteCommand::DevModeUrl(url) => {
                            let _ = msg_tx.send(AsyncMsg::DevModeUrlReceived(url));
                        }
                        devmode::RemoteCommand::Search(q) => {
                            search_query = q.clone();
                            if nav.screen != ActiveScreen::Browse(NavSection::Search) {
                                nav.push_screen(ActiveScreen::Browse(NavSection::Search));
                            }
                            feed_loading = true;
                            spawn_search(&innertube, q.clone(), search_filter, &msg_tx);
                            sb_toast = Some((format!("Поиск с телефона: {}", q), Instant::now()));
                        }
                        devmode::RemoteCommand::PlayVideo(vid) => {
                            let item = VideoItem {
                                video_id: vid.clone(),
                                title: vid.clone(),
                                channel_name: String::new(),
                                channel_id: None,
                                channel_avatar_url: None,
                                thumbnail_url: format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid),
                                duration_text: None,
                                duration_secs: None,
                                views_text: None,
                                published_text: None,
                                is_live: false,
                                is_short: false,
                                is_mix: false,
                                playlist_id: None,
                                watched_progress: 0.0,
                                badges: Vec::new(),
                                feedback_token: None,
                            };
                            save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                            start_video_watch(
                                &item, nav.screen != ActiveScreen::Watch, &mut nav, &mut active_video_id,
                                &mut active_video_item, &mut active_watch, &mut player,
                                &mut subtitles_data, &mut comments, &mut live_chat,
                                &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                #[cfg(feature = "sponsorblock")] &sb_client,
                                #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                            );
                            sb_toast = Some(("Открыто видео с веб-пульта".into(), Instant::now()));
                        }
                        devmode::RemoteCommand::QueueVideo(vid) => {
                            watch_queue.push(VideoItem {
                                video_id: vid.clone(),
                                title: vid.clone(),
                                channel_name: String::new(),
                                channel_id: None,
                                channel_avatar_url: None,
                                thumbnail_url: format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", vid),
                                duration_text: None,
                                duration_secs: None,
                                views_text: None,
                                published_text: None,
                                is_live: false,
                                is_short: false,
                                is_mix: false,
                                playlist_id: None,
                                watched_progress: 0.0,
                                badges: Vec::new(),
                                feedback_token: None,
                            });
                            sb_toast = Some(("Видео добавлено в очередь".into(), Instant::now()));
                        }
                        devmode::RemoteCommand::PlayPause => {
                            if nav.screen == ActiveScreen::Watch {
                                let _ = player.toggle_play_pause();
                                osd_force_hidden = false;
                                last_osd_activity = Instant::now();
                            }
                        }
                        devmode::RemoteCommand::SeekDelta(delta) => {
                            if nav.screen == ActiveScreen::Watch {
                                let _ = player.seek_relative(delta);
                                osd_force_hidden = false;
                                last_osd_activity = Instant::now();
                            }
                        }
                        devmode::RemoteCommand::Next => {
                            if nav.screen == ActiveScreen::Watch {
                                if let Some(next_item) = advance_queue(&watch_queue, &mut watch_queue_idx, loop_mode) {
                                    save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                    start_video_watch(
                                        &next_item, false, &mut nav, &mut active_video_id,
                                        &mut active_video_item, &mut active_watch, &mut player,
                                        &mut subtitles_data, &mut comments, &mut live_chat,
                                        &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                        #[cfg(feature = "sponsorblock")] &sb_client,
                                        #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                        #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                    );
                                }
                            }
                        }
                        devmode::RemoteCommand::Previous => {
                            if nav.screen == ActiveScreen::Watch {
                                let _ = player.seek_absolute(0.0);
                            }
                        }
                        devmode::RemoteCommand::Back => {
                            if nav.screen == ActiveScreen::Watch {
                                save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                let _ = player.stop();
                                nav.pop_screen();
                            }
                        }
                    }
                }
                AsyncMsg::LoungePairingReady(res) => match res {
                    Ok(info_lg) => {
                        if cfg.lounge_screen_id != info_lg.screen_id {
                            cfg.lounge_screen_id = info_lg.screen_id.clone();
                            let _ = cfg.save(&cfg_path);
                        }
                        if !info_lg.formatted_code.is_empty() {
                            lounge_modal_info = Some(LoungeModalInfo {
                                formatted_code: info_lg.formatted_code.clone(),
                                status_text: "Ожидание подключения телефона по ТВ-коду...".into(),
                            });
                        }
                        let tx_lg = msg_tx.clone();
                        _lounge_listener = Some(LoungeListener::start(
                            http.clone(),
                            info_lg.screen_id,
                            info_lg.lounge_token,
                            "RustTube (webOS)".into(),
                            move |cmd| {
                                let _ = tx_lg.send(AsyncMsg::LoungeCmd(cmd));
                            },
                        ));
                    }
                    Err(e) => {
                        if let Some(ref mut lm) = lounge_modal_info {
                            lm.status_text = format!("Ошибка ТВ-кода: {}", e);
                        }
                        sb_toast = Some((format!("YouTube Cast: {}", e), Instant::now()));
                    }
                },
                AsyncMsg::LoungeCmd(cmd) => match cmd {
                    LoungeCommand::Connected(dev) => {
                        if let Some(ref mut lm) = lounge_modal_info {
                            lm.status_text = format!("Подключено устройство: {}", dev);
                        }
                        sb_toast = Some((format!("YouTube Cast: подключено ({})", dev), Instant::now()));
                    }
                    LoungeCommand::PlayVideo { video_id, start_secs, .. } => {
                        lounge_modal_info = None;
                        let item = VideoItem {
                            video_id: video_id.clone(),
                            title: video_id.clone(),
                            channel_name: String::new(),
                            channel_id: None,
                            channel_avatar_url: None,
                            thumbnail_url: format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", video_id),
                            duration_text: None,
                            duration_secs: None,
                            views_text: None,
                            published_text: None,
                            is_live: false,
                            is_short: false,
                            is_mix: false,
                            playlist_id: None,
                            watched_progress: 0.0,
                            badges: Vec::new(),
                                feedback_token: None,
                        };
                        save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                        start_video_watch(
                            &item, nav.screen != ActiveScreen::Watch, &mut nav, &mut active_video_id,
                            &mut active_video_item, &mut active_watch, &mut player,
                            &mut subtitles_data, &mut comments, &mut live_chat,
                            &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                            #[cfg(feature = "sponsorblock")] &sb_client,
                            #[cfg(feature = "sponsorblock")] &mut sb_segments,
                            #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                        );
                        pending_lounge_start = if start_secs > 1.0 {
                            Some((video_id.clone(), start_secs))
                        } else {
                            None
                        };
                        sb_toast = Some(("YouTube Cast: запуск видео с телефона".into(), Instant::now()));
                    }
                    LoungeCommand::QueueVideo(vid) => {
                        let _ = msg_tx.send(AsyncMsg::RemoteCmd(devmode::RemoteCommand::QueueVideo(vid)));
                    }
                    LoungeCommand::Play => {
                        if nav.screen == ActiveScreen::Watch { let _ = player.play(); }
                    }
                    LoungeCommand::Pause => {
                        if nav.screen == ActiveScreen::Watch { let _ = player.pause(); }
                    }
                    LoungeCommand::SeekTo(t) => {
                        if nav.screen == ActiveScreen::Watch {
                            let _ = player.seek_absolute(t); last_seek_at = Instant::now();
                            osd_force_hidden = false;
                            last_osd_activity = Instant::now();
                        }
                    }
                    LoungeCommand::Next => {
                        let _ = msg_tx.send(AsyncMsg::RemoteCmd(devmode::RemoteCommand::Next));
                    }
                    LoungeCommand::Previous => {
                        let _ = msg_tx.send(AsyncMsg::RemoteCmd(devmode::RemoteCommand::Previous));
                    }
                    LoungeCommand::Stop => {
                        let _ = msg_tx.send(AsyncMsg::RemoteCmd(devmode::RemoteCommand::Back));
                    }
                },
                AsyncMsg::StoryboardSheetReady(url, img) => {
                    storyboard_inflight.remove(&url);
                    storyboard_failed.remove(&url);
                    if storyboard_sheets.len() >= 2 {
                        if let Some(first_k) = storyboard_sheets.keys().next().cloned() {
                            storyboard_sheets.remove(&first_k);
                        }
                    }
                    storyboard_sheets.insert(url, img);
                }
                AsyncMsg::StoryboardSheetFailed(url) => {
                    storyboard_inflight.remove(&url);
                    storyboard_failed.insert(url, Instant::now());
                }
                AsyncMsg::PreloadReady(gen_id, vid, res) => {
                    if gen_id == preload_gen.load(Ordering::Acquire)
                        && preload_inflight_vid.as_deref() == Some(vid.as_str())
                    {
                        preload_inflight_vid = None;
                        if let Ok(info) = res {
                            rusttube_core::rt_info!("preload", "pre-resolved next video_id={}", vid);
                            preloaded_watch = Some(PreloadedWatch {
                                video_id: vid,
                                info,
                                fetched_at: Instant::now(),
                            });
                        }
                    }
                }
                AsyncMsg::UserPlaylistsLoaded(res) => {
                    if let Some(ref mut cm) = context_menu {
                        if matches!(cm.mode, ContextMenuMode::PlaylistPicker { .. }) {
                            match res {
                                Ok(playlists) => {
                                    cm.selected_idx = 0;
                                    cm.mode = ContextMenuMode::PlaylistPicker {
                                        playlists,
                                        loading: false,
                                        error: None,
                                    };
                                }
                                Err(e) => {
                                    cm.mode = ContextMenuMode::PlaylistPicker {
                                        playlists: Vec::new(),
                                        loading: false,
                                        error: Some(e),
                                    };
                                }
                            }
                        }
                    }
                }
                AsyncMsg::PlaylistAddResult(title, res) => match res {
                    Ok(()) => {
                        sb_toast = Some((format!("Добавлено в плейлист «{}»", title), Instant::now()));
                    }
                    Err(e) => {
                        sb_toast = Some((format!("Ошибка плейлиста: {}", e), Instant::now()));
                    }
                },
                AsyncMsg::RydLoaded(vid, txt) => {
                    if vid == active_video_id {
                        ryd_dislikes_text = Some(txt);
                    }
                }
                AsyncMsg::DeArrowLoaded(vid, clean_title) => {
                    if vid == active_video_id {
                        if let Some(ref mut w) = active_watch {
                            w.title = clean_title.clone();
                        }
                        if let Some(ref mut item) = active_video_item {
                            item.title = clean_title;
                        }
                    }
                }
            }
        }

        let mut uploaded_this_frame = 0usize;
        let max_uploads = if last_animating { 1 } else { 2 };
        while uploaded_this_frame < max_uploads {
            match thumb_rx.try_recv() {
                Ok((vid, img, prerounded)) => {
                    if let Some(ref mut gl) = gles {
                        for evicted_key in gl.upload_image_with_flags(&vid, &img, prerounded) {
                            queued_thumbs.remove(&evicted_key);
                        }
                    }
                    uploaded_this_frame += 1;
                    needs_redraw = true;
                }
                Err(_) => break,
            }
        }

        if nav.screen == ActiveScreen::Splash {
            let elapsed = splash_start.elapsed().as_secs_f32();
            nav.splash_progress = (elapsed / 1.8).clamp(0.0, 1.0);
            if elapsed >= 1.8 || (elapsed >= 1.2 && !feed_loading) {
                nav.open_account_picker(store.accounts.len());
            }
        }

        if let Some((_, t0)) = &sb_toast {
            if t0.elapsed() > Duration::from_millis(4500) {
                sb_toast = None;
                needs_redraw = true;
            }
        }

        if nav.screen == ActiveScreen::Watch
            && active_panel == PlayerPanel::LiveChat
            && last_chat_poll.elapsed() > Duration::from_secs(4)
        {
            if let Some(tok) = live_chat_token.clone() {
                last_chat_poll = Instant::now();
                let it = innertube.clone();
                let tx = msg_tx.clone();
                let vid = active_video_id.clone();
                bg_pool.submit_coalesced("live_chat_poll", move || {
                    if let Ok((msgs, next_tok)) = it.fetch_live_chat(&tok) {
                        let _ = tx.send(AsyncMsg::LiveChatLoaded(vid, msgs, next_tok));
                    }
                });
            }
        }

        if !cfg.devmode_renew_url.is_empty()
            && last_devmode_renew.elapsed() >= Duration::from_secs(12 * 3600)
        {
            last_devmode_renew = Instant::now();
            let http_dm = http.clone();
            let url_dm = cfg.devmode_renew_url.clone();
            let tx_dm = msg_tx.clone();
            std::thread::spawn(move || {
                let res = devmode::renew_session(&http_dm, &url_dm);
                let _ = tx_dm.send(AsyncMsg::DevModeRenewed(res));
            });
        }

        while let Some(ev) = pending_event.take().or_else(|| window.poll_event()) {
            needs_redraw = true;
            let key = match ev {
                PlatformEvent::Quit => {
                    save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                    let pos_secs = player.position_secs();
                    if store.auth_tokens.is_some() && pos_secs > 2.0 {
                        if let Some(ref w) = active_watch {
                            if let Some(ref url) = w.watchtime_url {
                                let (done_tx, done_rx) = mpsc::channel::<()>();
                                let it = innertube.clone();
                                let url = url.clone();
                                let vid_id = w.video_id.clone();
                                let cpn = current_cpn.clone();
                                let st = last_watchtime_pos;
                                let len = w.length_secs;
                                let rt = playback_started_at.elapsed().as_secs_f64();
                                bg_pool.submit(move || {
                                    let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", true);
                                    let _ = done_tx.send(());
                                });
                                let _ = done_rx.recv_timeout(Duration::from_millis(350));
                            }
                        }
                    }
                    apply_watched_progress(&store, &mut feed);
                    let _ = player.stop();
                    break 'main_loop;
                }
                PlatformEvent::Background => {
                    save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                    let pos_secs = player.position_secs();
                    if store.auth_tokens.is_some() && pos_secs > 2.0 {
                        if let Some(ref w) = active_watch {
                            if let Some(ref url) = w.watchtime_url {
                                let it = innertube.clone();
                                let url = url.clone();
                                let vid_id = w.video_id.clone();
                                let cpn = current_cpn.clone();
                                let st = last_watchtime_pos;
                                let len = w.length_secs;
                                let rt = playback_started_at.elapsed().as_secs_f64();
                                bg_pool.submit_coalesced("watchtime", move || {
                                    let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", false);
                                });
                            }
                        }
                        last_watchtime_pos = pos_secs;
                        last_watchtime_sent = Instant::now();
                    }
                    let _ = player.pause();
                    continue;
                }
                PlatformEvent::Foreground => {
                    continue;
                }
                PlatformEvent::Wheel { dy } => {
                    if dy > 0 { RemoteKey::Up } else { RemoteKey::Down }
                }
                PlatformEvent::PointerClick { .. } => RemoteKey::Select,
                PlatformEvent::KeyRepeat(RemoteKey::Select) => {
                    if context_menu.is_none()
                        && devmode_modal_info.is_none()
                        && lounge_modal_info.is_none()
                        && device_code_prompt.is_none()
                    {
                        if let Some(t0) = select_hold_start {
                            if !select_long_press_fired && t0.elapsed() >= Duration::from_millis(550) {
                                if let Some(item) = focused_video_card(
                                    &nav,
                                    &feed,
                                    active_channel.as_ref(),
                                    active_playlist.as_ref(),
                                    playlist_idx,
                                    show_up_next,
                                    active_watch.as_ref(),
                                    &watch_queue,
                                    up_next_idx,
                                ) {
                                    let is_wl = store.is_watch_later(&item.video_id);
                                    let is_lk = store.is_liked(&item.video_id);
                                    context_menu = Some(ContextMenuState::new(item, is_wl, is_lk));
                                    select_long_press_fired = true;
                                    select_hold_start = None;
                                }
                            }
                        }
                    }
                    continue;
                }
                PlatformEvent::KeyRepeat(k) => k,
                PlatformEvent::KeyUp(RemoteKey::Select) => {
                    let was_held = select_hold_start.take().is_some();
                    if select_long_press_fired {
                        select_long_press_fired = false;
                        continue;
                    }
                    if was_held {
                        RemoteKey::Select
                    } else {
                        continue;
                    }
                }
                PlatformEvent::KeyUp(_) => {
                    continue;
                }
                PlatformEvent::Key(RemoteKey::Select) => {
                    let can_long_press = context_menu.is_none()
                        && devmode_modal_info.is_none()
                        && lounge_modal_info.is_none()
                        && device_code_prompt.is_none()
                        && focused_video_card(
                            &nav,
                            &feed,
                            active_channel.as_ref(),
                            active_playlist.as_ref(),
                            playlist_idx,
                            show_up_next,
                            active_watch.as_ref(),
                            &watch_queue,
                            up_next_idx,
                        )
                        .is_some();
                    if can_long_press {
                        select_hold_start = Some(Instant::now());
                        select_long_press_fired = false;
                        continue;
                    }
                    RemoteKey::Select
                }
                PlatformEvent::Key(k) => {
                    select_hold_start = None;
                    select_long_press_fired = false;
                    k
                }
            };

            let was_osd_visible = !osd_force_hidden
                && (active_panel != PlayerPanel::None
                    || show_up_next
                    || autoplay_started.is_some()
                    || player.state() != PlaybackState::Playing
                    || last_osd_activity.elapsed() < Duration::from_secs(5));
            if key != RemoteKey::Back {
                osd_force_hidden = false;
                last_osd_activity = Instant::now();
            }

            if devmode_modal_info.is_some() {
                if key == RemoteKey::Back {
                    devmode_modal_info = None;
                }
                continue;
            }
            if lounge_modal_info.is_some() {
                if key == RemoteKey::Back {
                    lounge_modal_info = None;
                }
                continue;
            }

            // --- CARD CONTEXT MENU MODAL ---
            if context_menu.is_some() {
                let mut close_menu = false;
                let mut pending_action: Option<(VideoItem, ContextMenuAction)> = None;
                let mut pending_playlist_pick: Option<(VideoItem, String, String)> = None;
                if let Some(ref mut cm) = context_menu {
                    match key {
                        RemoteKey::Back => {
                            if matches!(cm.mode, ContextMenuMode::PlaylistPicker { .. }) {
                                cm.mode = ContextMenuMode::Actions;
                                cm.selected_idx = 2;
                            } else {
                                close_menu = true;
                            }
                        }
                        RemoteKey::Up => {
                            let n = cm.row_count();
                            if n > 0 {
                                cm.selected_idx = if cm.selected_idx == 0 { n - 1 } else { cm.selected_idx - 1 };
                            }
                        }
                        RemoteKey::Down => {
                            let n = cm.row_count();
                            if n > 0 {
                                cm.selected_idx = (cm.selected_idx + 1) % n;
                            }
                        }
                        RemoteKey::Select => {
                            match &cm.mode {
                                ContextMenuMode::Actions => {
                                    if let Some(&act) = ContextMenuAction::ALL.get(cm.selected_idx) {
                                        pending_action = Some((cm.item.clone(), act));
                                    }
                                }
                                ContextMenuMode::PlaylistPicker { playlists, loading, .. } => {
                                    if !*loading {
                                        if let Some((pid, title)) = playlists.get(cm.selected_idx).cloned() {
                                            pending_playlist_pick = Some((cm.item.clone(), pid, title));
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if let Some((item, pid, title)) = pending_playlist_pick {
                    let it = innertube.clone();
                    let vid = item.video_id.clone();
                    let tx = msg_tx.clone();
                    let title_c = title.clone();
                    std::thread::spawn(move || {
                        let res = it.add_to_playlist(&pid, &vid).map_err(|e| e.to_string());
                        let _ = tx.send(AsyncMsg::PlaylistAddResult(title_c, res));
                    });
                    sb_toast = Some((format!("Сохранение в «{}»...", title), Instant::now()));
                    close_menu = true;
                }
                if let Some((item, act)) = pending_action {
                    match act {
                        ContextMenuAction::GoToChannel => {
                            if let Some(cid) = item.channel_id.clone() {
                                if matches!(nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer) {
                                    save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                    let _ = player.stop();
                                    active_watch = None;
                                    active_video_id.clear();
                                    audio_only = false;
                                    player.set_audio_only(false);
                                    let _ = player.set_video_area(0, 0, 1920, 1080);
                                }
                                channel_req_gen = channel_req_gen.wrapping_add(1);
                                let req_gen = channel_req_gen;
                                let it = innertube.clone();
                                let tx = msg_tx.clone();
                                std::thread::spawn(move || {
                                    let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                    let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                });
                                sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                close_menu = true;
                            } else {
                                sb_toast = Some(("ID канала недоступен".into(), Instant::now()));
                            }
                        }
                        ContextMenuAction::WatchLater => {
                            let added = store.toggle_watch_later(item.clone());
                            let it = innertube.clone();
                            let vid = item.video_id.clone();
                            std::thread::spawn(move || {
                                if added { let _ = it.add_to_watch_later(&vid); } else { let _ = it.remove_from_watch_later(&vid); }
                            });
                            sb_toast = Some((if added { "Добавлено в «Смотреть позже»" } else { "Удалено из «Смотреть позже»" }.into(), Instant::now()));
                            close_menu = true;
                        }
                        ContextMenuAction::AddToPlaylist => {
                            if store.auth_tokens.is_none() {
                                sb_toast = Some(("Войдите в аккаунт Google для работы с плейлистами".into(), Instant::now()));
                            } else if let Some(ref mut cm) = context_menu {
                                cm.selected_idx = 0;
                                cm.mode = ContextMenuMode::PlaylistPicker {
                                    playlists: Vec::new(),
                                    loading: true,
                                    error: None,
                                };
                                let it = innertube.clone();
                                let tx = msg_tx.clone();
                                let vid = item.video_id.clone();
                                std::thread::spawn(move || {
                                    let res = it.fetch_user_playlists(&vid).map_err(|e| e.to_string());
                                    let _ = tx.send(AsyncMsg::UserPlaylistsLoaded(res));
                                });
                            }
                        }
                        ContextMenuAction::AddToQueue => {
                            let dup_tail = watch_queue.last().map(|v| v.video_id == item.video_id).unwrap_or(false);
                            if !dup_tail {
                                watch_queue.push(item);
                            }
                            sb_toast = Some(("Добавлено в очередь воспроизведения".into(), Instant::now()));
                            close_menu = true;
                        }
                        ContextMenuAction::ToggleLike => {
                            let liked = store.toggle_like(item.clone());
                            spawn_rate(&innertube, item.video_id, if liked { "like" } else { "none" });
                            sb_toast = Some((if liked { "Отмечено «Нравится»" } else { "Отметка «Нравится» снята" }.into(), Instant::now()));
                            close_menu = true;
                        }
                        ContextMenuAction::NotInterested => {
                            store.hide_video(&item.video_id);
                            filter_hidden_feed(&store, &mut feed);
                            filter_hidden_items(&store, &mut watch_queue);
                            if let Some(ref mut w) = active_watch {
                                filter_hidden_items(&store, &mut w.related_videos);
                            }
                            if let Some(ref mut ch) = active_channel {
                                for sh in &mut ch.shelves {
                                    filter_hidden_items(&store, &mut sh.items);
                                }
                            }
                            if let Some(ref mut pl) = active_playlist {
                                filter_hidden_items(&store, &mut pl.items);
                                if playlist_idx >= pl.items.len() && !pl.items.is_empty() {
                                    playlist_idx = pl.items.len() - 1;
                                }
                            }
                            if let Some(tok) = item.feedback_token.clone() {
                                let it = innertube.clone();
                                std::thread::spawn(move || {
                                    let _ = it.send_feedback(&tok);
                                });
                            }
                            sb_toast = Some(("Видео скрыто из рекомендаций".into(), Instant::now()));
                            close_menu = true;
                        }
                    }
                }
                if close_menu {
                    context_menu = None;
                }
                continue;
            }

            // Dedicated context-menu shortcut keys (Menu / Info, plus Yellow outside Channel/Search/Watch)
            let is_context_shortcut = matches!(key, RemoteKey::Menu | RemoteKey::Info)
                && nav.screen != ActiveScreen::Watch
                || (key == RemoteKey::Yellow
                    && !matches!(
                        nav.screen,
                        ActiveScreen::Channel | ActiveScreen::Watch | ActiveScreen::Browse(NavSection::Search)
                    ));
            if is_context_shortcut {
                if let Some(item) = focused_video_card(
                    &nav,
                    &feed,
                    active_channel.as_ref(),
                    active_playlist.as_ref(),
                    playlist_idx,
                    show_up_next,
                    active_watch.as_ref(),
                    &watch_queue,
                    up_next_idx,
                ) {
                    let is_wl = store.is_watch_later(&item.video_id);
                    let is_lk = store.is_liked(&item.video_id);
                    context_menu = Some(ContextMenuState::new(item, is_wl, is_lk));
                    continue;
                }
            }

            // --- ACCOUNT PICKER («Кто смотрит?») ---
            if nav.screen == ActiveScreen::AccountPicker {
                if device_code_prompt.is_some() {
                    if key == RemoteKey::Back {
                        device_code_prompt = None;
                        device_code_inflight = false;
                        if let Some(prev) = device_code_cancel.take() {
                            prev.store(true, Ordering::Relaxed);
                        }
                    }
                    continue;
                }
                match key {
                    RemoteKey::Back => {
                        if !nav.pop_screen() {
                            nav.active_section = NavSection::Home;
                            nav.screen = ActiveScreen::Browse(NavSection::Home);
                            nav.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
                        }
                    }
                    RemoteKey::Select => match nav.focus {
                        FocusZone::AccountPickerAvatar { index } if index < store.accounts.len() => {
                            store.select_account(Some(index));
                            if let Some(ref tok) = store.auth_tokens {
                                innertube.set_access_token(Some(tok.access_token.clone()));
                                innertube.set_refresh_token(tok.refresh_token.clone());
                                // Background token refresh if refresh_token is available
                                if let Some(ref rtok) = tok.refresh_token {
                                    let it = innertube.clone();
                                    let tx = msg_tx.clone();
                                    let rt = rtok.clone();
                                    let pn = tok.account_name.clone();
                                    let ph = tok.account_handle.clone();
                                    let pa = tok.account_avatar_url.clone();
                                    std::thread::spawn(move || {
                                        if let Ok(mut refreshed) = it.refresh_access_token_auto(&rt) {
                                            it.set_access_token(Some(refreshed.access_token.clone()));
                                            let (n, h, av) = it.fetch_account_info();
                                            refreshed.account_name = n.or(pn);
                                            refreshed.account_handle = h.or(ph);
                                            refreshed.account_avatar_url = av.or(pa);
                                            let _ = tx.send(AsyncMsg::AuthCompleted(refreshed));
                                        }
                                    });
                                }
                            }
                            nav.active_section = NavSection::Home;
                            nav.screen = ActiveScreen::Browse(NavSection::Home);
                            nav.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
                            feed_loading = true;
                            feed_error = None;
                            spawn_browse_section(&innertube, NavSection::Home, None, &msg_tx);
                        }
                        FocusZone::AccountPickerAvatar { index } if index == store.accounts.len() => {
                            if device_code_inflight || device_code_prompt.is_some() {
                                continue;
                            }
                            if let Some(prev) = device_code_cancel.take() {
                                prev.store(true, Ordering::Relaxed);
                            }
                            device_code_inflight = true;
                            let it = innertube.clone();
                            let tx = msg_tx.clone();
                            std::thread::spawn(move || {
                                let res = it.request_device_code_auto().map_err(|e| e.to_string());
                                let _ = tx.send(AsyncMsg::DeviceCode(res));
                            });
                            sb_toast = Some(("Запрос кода активации YouTube...".into(), Instant::now()));
                        }
                        FocusZone::AccountPickerGear { index } => {
                            store.remove_account(index);
                            innertube.set_access_token(store.auth_tokens.as_ref().map(|t| t.access_token.clone()));
                            innertube.set_refresh_token(store.auth_tokens.as_ref().and_then(|t| t.refresh_token.clone()));
                            nav.focus = FocusZone::AccountPickerAvatar { index: 0 };
                            sb_toast = Some(("Аккаунт удалён".into(), Instant::now()));
                        }
                        FocusZone::AccountPickerGuest => {
                            store.select_account(None);
                            innertube.set_access_token(None);
                            innertube.set_refresh_token(None);
                            nav.active_section = NavSection::Home;
                            nav.screen = ActiveScreen::Browse(NavSection::Home);
                            nav.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
                            if feed.shelves.is_empty() {
                                feed_loading = true;
                                feed_error = None;
                                spawn_browse_section(&innertube, NavSection::Home, None, &msg_tx);
                            }
                        }
                        _ => {}
                    },
                    _ => {
                        nav.handle_account_picker_key(key, store.accounts.len());
                    }
                }
                continue;
                                        }

            // --- SHORTS VERTICAL PLAYER ---
            if nav.screen == ActiveScreen::ShortsPlayer {
                let in_rail = match nav.focus {
                    FocusZone::ShortsRail { index } => Some(index),
                    _ => None,
                };
                match key {
                    RemoteKey::Right => {
                        if in_rail.is_none() {
                            nav.focus = FocusZone::ShortsRail { index: 0 };
                        }
                    }
                    RemoteKey::Left => {
                        if in_rail.is_some() {
                            nav.focus = FocusZone::PlayerControls { button: 0 };
                        }
                    }
                    RemoteKey::Down | RemoteKey::ChannelDown => {
                        if let Some(i) = in_rail {
                            nav.focus = FocusZone::ShortsRail { index: (i + 1).min(3) };
                        } else if shorts_idx + 1 < shorts_items.len() {
                            shorts_idx += 1;
                            let item = shorts_items[shorts_idx].clone();
                            start_video_watch(
                                &item, false, &mut nav, &mut active_video_id,
                                &mut active_video_item, &mut active_watch, &mut player,
                                &mut subtitles_data, &mut comments, &mut live_chat,
                                &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                #[cfg(feature = "sponsorblock")] &sb_client,
                                #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                            );
                        }
                    }
                    RemoteKey::Up | RemoteKey::ChannelUp => {
                        if let Some(i) = in_rail {
                            nav.focus = FocusZone::ShortsRail { index: i.saturating_sub(1) };
                        } else if shorts_idx > 0 {
                            shorts_idx -= 1;
                            let item = shorts_items[shorts_idx].clone();
                            start_video_watch(
                                &item, false, &mut nav, &mut active_video_id,
                                &mut active_video_item, &mut active_watch, &mut player,
                                &mut subtitles_data, &mut comments, &mut live_chat,
                                &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                #[cfg(feature = "sponsorblock")] &sb_client,
                                #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                            );
                        }
                    }
                    RemoteKey::PlayPause => {
                        let _ = player.toggle_play_pause();
                    }
                    RemoteKey::Select => {
                        if let Some(i) = in_rail {
                            if let Some(item) = shorts_items.get(shorts_idx).cloned() {
                                match i {
                                    0 => {
                                        if store.auth_tokens.is_none() {
                                            sb_toast = Some(("Войдите в аккаунт Google для оценки видео".into(), Instant::now()));
                                        } else {
                                            let liked = store.toggle_like(item.clone());
                                            if liked { is_disliked = false; }
                                            spawn_rate(&innertube, item.video_id, if liked { "like" } else { "none" });
                                            sb_toast = Some((if liked { "Shorts: Нравится" } else { "Лайк снят" }.into(), Instant::now()));
                                        }
                                    }
                                    1 => {
                                        if store.auth_tokens.is_none() {
                                            sb_toast = Some(("Войдите в аккаунт Google для оценки видео".into(), Instant::now()));
                                        } else {
                                            is_disliked = !is_disliked;
                                            if is_disliked && store.is_liked(&item.video_id) {
                                                let _ = store.toggle_like(item.clone());
                                            }
                                            spawn_rate(&innertube, item.video_id, if is_disliked { "dislike" } else { "none" });
                                            sb_toast = Some((if is_disliked { "Отмечено «Не нравится»" } else { "Оценка снята" }.into(), Instant::now()));
                                        }
                                    }
                                    2 => {
                                        subtitles_enabled = !subtitles_enabled;
                                        let mut unavailable = false;
                                        if subtitles_enabled {
                                            if let Some(ref info) = active_watch {
                                                if info.captions.is_empty() {
                                                    subtitles_enabled = false;
                                                    unavailable = true;
                                                } else {
                                                    if active_caption_idx.is_none() {
                                                        let ci = info.captions.iter().position(|c| c.language_code.starts_with("ru"))
                                                            .or_else(|| info.captions.iter().position(|c| c.language_code.starts_with("en")))
                                                            .unwrap_or(0);
                                                        active_caption_idx = Some(ci);
                                                    }
                                                    if subtitles_data.is_none() {
                                                        if let Some(ci) = active_caption_idx {
                                                            if let Some(track) = info.captions.get(ci) {
                                                                spawn_fetch_subtitles(&http, track, &track.language_code, &active_video_id, &msg_tx);
                                                            }
                                                        }
                                                    }
                                                }
                                            } else {
                                                subtitles_enabled = false;
                                                unavailable = true;
                                            }
                                        }
                                        let msg = if unavailable {
                                            "Субтитры недоступны"
                                        } else if subtitles_enabled {
                                            "Субтитры: Вкл"
                                        } else {
                                            "Субтитры: Выкл"
                                        };
                                        sb_toast = Some((msg.into(), Instant::now()));
                                    }
                                    3 => {
                                        if let Some(cid) = item.channel_id.clone() {
                                            save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                            let _ = player.stop();
                                            active_watch = None;
                                            active_video_id.clear();
                                            audio_only = false;
                                            player.set_audio_only(false);
                                            let _ = player.set_video_area(0, 0, 1920, 1080);
                                            channel_req_gen = channel_req_gen.wrapping_add(1);
                                            let req_gen = channel_req_gen;
                                            let it = innertube.clone();
                                            let tx = msg_tx.clone();
                                            std::thread::spawn(move || {
                                                let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                                let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                            });
                                            sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                        } else {
                                            sb_toast = Some(("ID канала недоступен".into(), Instant::now()));
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        } else {
                            let _ = player.toggle_play_pause();
                        }
                    }
                    RemoteKey::Back | RemoteKey::Stop => {
                        save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                        let pos_secs = player.position_secs();
                        if store.auth_tokens.is_some() && pos_secs > 2.0 {
                            if let Some(ref w) = active_watch {
                                if let Some(ref url) = w.watchtime_url {
                                    let it = innertube.clone();
                                    let url = url.clone();
                                    let vid_id = w.video_id.clone();
                                    let cpn = current_cpn.clone();
                                    let st = last_watchtime_pos;
                                    let len = w.length_secs;
                                    let rt = playback_started_at.elapsed().as_secs_f64();
                                    bg_pool.submit_coalesced("watchtime", move || {
                                        let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", true);
                                    });
                                }
                            }
                        }
                        let _ = player.stop();
                        audio_only = false;
                        player.set_audio_only(false);
                        let _ = player.set_video_area(0, 0, 1920, 1080);
                        active_watch = None;
                        active_video_id.clear();
                        nav.pop_screen();
                    }
                    _ => {}
                }
                continue;
            }

            // --- CHANNEL PAGE ---
            if nav.screen == ActiveScreen::Channel {
                if nav.rail_expanded {
                    match key {
                        RemoteKey::Right | RemoteKey::Back => {
                            nav.rail_expanded = false;
                            let has_shelves = active_channel
                                .as_ref()
                                .map(|c| !c.shelves.is_empty() && c.shelves.iter().any(|s| !s.items.is_empty()))
                                .unwrap_or(false);
                            nav.focus = if has_shelves {
                                FocusZone::ShelfCard { shelf: 0, card: 0 }
                            } else {
                                FocusZone::CategoryChips { index: 1 + channel_tab }
                            };
                            continue;
                        }
                        RemoteKey::Select => {
                            nav.handle_key(key, 0, &[], 0);
                            if let ActiveScreen::Browse(sec) = nav.screen {
                                if !matches!(sec, NavSection::Search | NavSection::Settings) {
                                    feed_loading = true;
                                    feed_error = None;
                                    spawn_browse_section(&innertube, sec, None, &msg_tx);
                                }
                            }
                            continue;
                        }
                        _ => {
                            nav.handle_key(key, 0, &[], 0);
                            continue;
                        }
                    }
                }
                let chip_count = active_channel.as_ref().map(|c| 1 + c.tabs.len()).unwrap_or(1);
                let is_shorts_tab = active_channel
                    .as_ref()
                    .map(|ch| {
                        let tab_t = ch.tabs.get(channel_tab).map(|(t, _)| t.to_lowercase()).unwrap_or_default();
                        tab_t.contains("short")
                            || (ch.shelves.len() == 1
                                && !ch.shelves[0].items.is_empty()
                                && ch.shelves[0].items.iter().all(|v| v.is_short))
                    })
                    .unwrap_or(false);
                let is_grid_tab = active_channel
                    .as_ref()
                    .map(|ch| ch.is_grid || (ch.shelves.len() == 1 && (channel_tab > 0 || is_shorts_tab)))
                    .unwrap_or(false);
                match key {
                    RemoteKey::Back => { nav.pop_screen(); continue; }
                    RemoteKey::Red => {
                        if let Some(ref mut ch) = active_channel {
                            let sub = store.toggle_subscribe(&ch.channel_id, &ch.title);
                            ch.is_subscribed = sub;
                            let it = innertube.clone();
                            let cid = ch.channel_id.clone();
                            std::thread::spawn(move || { let _ = it.toggle_subscribe(&cid, sub); });
                            sb_toast = Some((if sub { "Вы подписались на канал" } else { "Подписка отменена" }.into(), Instant::now()));
                        }
                        continue;
                    }
                    RemoteKey::Yellow => {
                        if let Some(ref ch) = active_channel {
                            if !ch.tabs.is_empty() {
                                channel_tab = (channel_tab + 1) % ch.tabs.len();
                                let cid = ch.channel_id.clone();
                                let params = ch.tabs[channel_tab].1.clone();
                                channel_req_gen = channel_req_gen.wrapping_add(1);
                                let req_gen = channel_req_gen;
                                let it = innertube.clone();
                                let tx = msg_tx.clone();
                                std::thread::spawn(move || {
                                    let p_opt = if params.is_empty() { None } else { Some(params.as_str()) };
                                    let res = it.browse_channel(&cid, p_opt).map_err(|e| e.to_string());
                                    let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                });
                            }
                        }
                        continue;
                    }
                    RemoteKey::Select => {
                        match nav.focus {
                            FocusZone::CategoryChips { index: 0 } => {
                                if let Some(ref mut ch) = active_channel {
                                    let sub = store.toggle_subscribe(&ch.channel_id, &ch.title);
                                    ch.is_subscribed = sub;
                                    let it = innertube.clone();
                                    let cid = ch.channel_id.clone();
                                    std::thread::spawn(move || { let _ = it.toggle_subscribe(&cid, sub); });
                                    sb_toast = Some((if sub { "Вы подписались на канал" } else { "Подписка отменена" }.into(), Instant::now()));
                                }
                                continue;
                            }
                            FocusZone::CategoryChips { index } if index >= 1 => {
                                if let Some(ref ch) = active_channel {
                                    let tab_i = index - 1;
                                    if let Some((_, params)) = ch.tabs.get(tab_i) {
                                        channel_tab = tab_i;
                                        let cid = ch.channel_id.clone();
                                        let p = params.clone();
                                        channel_req_gen = channel_req_gen.wrapping_add(1);
                                        let req_gen = channel_req_gen;
                                        let it = innertube.clone();
                                        let tx = msg_tx.clone();
                                        std::thread::spawn(move || {
                                            let p_opt = if p.is_empty() { None } else { Some(p.as_str()) };
                                            let res = it.browse_channel(&cid, p_opt).map_err(|e| e.to_string());
                                            let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                        });
                                    }
                                }
                                continue;
                            }
                            FocusZone::ShelfCard { shelf, card } => {
                                if let Some(item) = active_channel.as_ref().and_then(|c| c.shelves.get(shelf)).and_then(|sh| sh.items.get(card)).cloned() {
                                    if item.video_id.starts_with("ch:") {
                                        if let Some(cid) = item.channel_id.clone().or_else(|| item.video_id.strip_prefix("ch:").map(str::to_string)) {
                                            channel_req_gen = channel_req_gen.wrapping_add(1);
                                            let req_gen = channel_req_gen;
                                            let it = innertube.clone();
                                            let tx = msg_tx.clone();
                                            std::thread::spawn(move || {
                                                let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                                let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                            });
                                            sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                        }
                                        continue;
                                    }
                                    if item.is_mix || item.playlist_id.is_some() {
                                        if let Some(pid) = item.playlist_id.clone() {
                                            let seed_vid = if item.video_id.len() == 11 { Some(item.video_id.clone()) } else { None };
                                            let it = innertube.clone();
                                            let tx = msg_tx.clone();
                                            std::thread::spawn(move || {
                                                let res = it.browse_playlist_with_seed(&pid, seed_vid.as_deref()).map_err(|e| e.to_string());
                                                let _ = tx.send(AsyncMsg::PlaylistLoaded(seed_vid, res));
                                            });
                                            continue;
                                        }
                                    }
                                    if item.is_short || is_shorts_tab {
                                        shorts_items = active_channel
                                            .as_ref()
                                            .and_then(|c| c.shelves.get(shelf))
                                            .map(|sh| sh.items.clone())
                                            .unwrap_or_else(|| vec![item.clone()]);
                                        shorts_idx = shorts_items.iter().position(|x| x.video_id == item.video_id).unwrap_or(0);
                                        let _ = player.set_video_area(656, 0, 608, 1080);
                                        nav.push_screen(ActiveScreen::ShortsPlayer);
                                        nav.focus = FocusZone::PlayerControls { button: 0 };
                                        start_video_watch(
                                            &item, false, &mut nav, &mut active_video_id,
                                            &mut active_video_item, &mut active_watch, &mut player,
                                            &mut subtitles_data, &mut comments, &mut live_chat,
                                            &mut live_chat_token, &innertube, &msg_tx,
                                            &mut preloaded_watch, &preload_gen,
                                            #[cfg(feature = "sponsorblock")] &sb_client,
                                            #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                            #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                        );
                                        continue;
                                    }
                                    watch_queue.clear();
                                    watch_queue_idx = 0;
                                    start_video_watch(
                                        &item, true, &mut nav, &mut active_video_id,
                                        &mut active_video_item, &mut active_watch, &mut player,
                                        &mut subtitles_data, &mut comments, &mut live_chat,
                                        &mut live_chat_token, &innertube, &msg_tx,
                                        &mut preloaded_watch, &preload_gen,
                                        #[cfg(feature = "sponsorblock")] &sb_client,
                                        #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                        #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                    );
                                    continue;
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {
                        if is_grid_tab {
                            if let FocusZone::ShelfCard { shelf: 0, card } = nav.focus {
                                let cols: usize = if is_shorts_tab { 5 } else { 3 };
                                let total = active_channel
                                    .as_ref()
                                    .and_then(|c| c.shelves.first())
                                    .map(|sh| sh.items.len())
                                    .unwrap_or(0);
                                let mut next_card = card;
                                let mut handled = true;
                                match key {
                                    RemoteKey::Left => {
                                        if card % cols == 0 {
                                            nav.rail_expanded = true;
                                            nav.focus = FocusZone::SidebarRail {
                                                index: rusttube_ui::navigation::sidebar_index_for(nav.active_section),
                                            };
                                            continue;
                                        } else {
                                            next_card = card - 1;
                                        }
                                    }
                                    RemoteKey::Right => {
                                        if card + 1 < total {
                                            next_card = card + 1;
                                        }
                                    }
                                    RemoteKey::Up => {
                                        if card >= cols {
                                            next_card = card - cols;
                                        } else {
                                            nav.focus = FocusZone::CategoryChips { index: (1 + channel_tab).min(chip_count.saturating_sub(1)) };
                                            continue;
                                        }
                                    }
                                    RemoteKey::Down => {
                                        if card + cols < total {
                                            next_card = card + cols;
                                        } else if total > 0 && card / cols < (total - 1) / cols {
                                            next_card = total - 1;
                                        }
                                    }
                                    _ => {
                                        handled = false;
                                    }
                                }
                                if handled {
                                    nav.focus = FocusZone::ShelfCard { shelf: 0, card: next_card };
                                    let row = next_card / cols;
                                    if row < nav.shelf_scroll_y {
                                        nav.shelf_scroll_y = row;
                                    } else if row >= nav.shelf_scroll_y + 2 {
                                        nav.shelf_scroll_y = row - 1;
                                    }
                                    if !channel_cont_inflight && next_card + cols * 2 >= total {
                                        if let Some(ref ch) = active_channel {
                                            let tok_opt = ch
                                                .continuation_token
                                                .clone()
                                                .or_else(|| ch.shelves.first().and_then(|sh| sh.continuation_token.clone()));
                                            if let Some(tok) = tok_opt {
                                                channel_cont_inflight = true;
                                                let cid = ch.channel_id.clone();
                                                let it = innertube.clone();
                                                let tx = msg_tx.clone();
                                                std::thread::spawn(move || {
                                                    let res = it.browse_channel_continuation(&tok).map_err(|e| e.to_string());
                                                    let _ = tx.send(AsyncMsg::ChannelContinuationLoaded(cid, res));
                                                });
                                            }
                                        }
                                    }
                                    continue;
                                }
                            }
                        }
                        let counts: Vec<usize> = active_channel.as_ref().map(|c| c.shelves.iter().map(|sh| sh.items.len()).collect()).unwrap_or_default();
                        nav.handle_key(key, chip_count, &counts, 9);
                        continue;
                    }
                }
            }

            // --- PLAYLIST / MIX VIEWER ---
            if nav.screen == ActiveScreen::PlaylistMix {
                if nav.rail_expanded {
                    match key {
                        RemoteKey::Right | RemoteKey::Back => {
                            nav.rail_expanded = false;
                            continue;
                        }
                        RemoteKey::Select => {
                            nav.handle_key(key, 0, &[], 0);
                            if let ActiveScreen::Browse(sec) = nav.screen {
                                if !matches!(sec, NavSection::Search | NavSection::Settings) {
                                    feed_loading = true;
                                    feed_error = None;
                                    spawn_browse_section(&innertube, sec, None, &msg_tx);
                                }
                            }
                            continue;
                        }
                        _ => {
                            nav.handle_key(key, 0, &[], 0);
                            continue;
                        }
                    }
                }
                match key {
                    RemoteKey::Back => { nav.pop_screen(); continue; }
                    RemoteKey::Left => {
                        if playlist_action_focus.is_none() {
                            playlist_action_focus = Some(0);
                        } else {
                            nav.rail_expanded = true;
                            nav.focus = FocusZone::SidebarRail {
                                index: rusttube_ui::navigation::sidebar_index_for(nav.active_section),
                            };
                        }
                        continue;
                    }
                    RemoteKey::Right => {
                        if playlist_action_focus.is_some() {
                            playlist_action_focus = None;
                        }
                        continue;
                    }
                    RemoteKey::Up => {
                        if playlist_action_focus == Some(1) {
                            playlist_action_focus = Some(0);
                        } else if playlist_action_focus.is_none() && playlist_idx > 0 {
                            playlist_idx -= 1;
                        }
                        continue;
                    }
                    RemoteKey::Down => {
                        if playlist_action_focus == Some(0) {
                            playlist_action_focus = Some(1);
                        } else if playlist_action_focus.is_none() {
                            if let Some(ref pl) = active_playlist {
                                if playlist_idx + 1 < pl.items.len() {
                                    playlist_idx += 1;
                                }
                                if !playlist_cont_inflight && playlist_idx + 6 >= pl.items.len() {
                                    if let Some(tok) = pl.continuation_token.clone() {
                                        playlist_cont_inflight = true;
                                        let pid = pl.playlist_id.clone();
                                        let it = innertube.clone();
                                        let tx = msg_tx.clone();
                                        std::thread::spawn(move || {
                                            let res = it.browse_playlist_continuation(&tok).map_err(|e| e.to_string());
                                            let _ = tx.send(AsyncMsg::PlaylistContinuationLoaded(pid, res));
                                        });
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    RemoteKey::Select => {
                        if let Some(ref pl) = active_playlist {
                            if !pl.items.is_empty() {
                                let (queue, start_idx) = match playlist_action_focus {
                                    Some(0) => (pl.items.clone(), 0usize),
                                    Some(1) => {
                                        let mut shuffled = pl.items.clone();
                                        let mut seed = std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .map(|d| d.as_nanos() as u64)
                                            .unwrap_or(0x9e3779b97f4a7c15);
                                        if seed == 0 {
                                            seed = 0x517cc1b727220a95;
                                        }
                                        let n = shuffled.len();
                                        let mut i = n;
                                        while i > 1 {
                                            i -= 1;
                                            seed ^= seed << 13;
                                            seed ^= seed >> 7;
                                            seed ^= seed << 17;
                                            let j = (seed as usize) % (i + 1);
                                            shuffled.swap(i, j);
                                        }
                                        (shuffled, 0usize)
                                    }
                                    _ => (pl.items.clone(), playlist_idx.min(pl.items.len() - 1)),
                                };
                                let item = queue[start_idx].clone();
                                watch_queue = queue;
                                watch_queue_idx = start_idx;
                                start_video_watch(
                                    &item, true, &mut nav, &mut active_video_id,
                                    &mut active_video_item, &mut active_watch, &mut player,
                                    &mut subtitles_data, &mut comments, &mut live_chat,
                                    &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                    #[cfg(feature = "sponsorblock")] &sb_client,
                                    #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                    #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                );
                            }
                        }
                        continue;
                    }
                    _ => continue,
                }
            }

            // --- WATCH SCREEN: PANELS, UP-NEXT, AUTOPLAY, CONTROLS ---
            if nav.screen == ActiveScreen::Watch {
                #[cfg(feature = "sponsorblock")]
                if let Some(seg) = sb_prompt_seg.clone() {
                    let no_overlay = active_panel == PlayerPanel::None && !show_up_next && autoplay_started.is_none();
                    if no_overlay && ((key == RemoteKey::Select && !was_osd_visible) || key == RemoteKey::Green) {
                        last_sb_skip_from = Some(player.position_secs());
                        let _ = player.seek_absolute(seg.end_secs);
                        sb_prompt_dismissed_uuid = Some(seg.uuid.clone());
                        sb_prompt_seg = None;
                        sb_prompt_shown_at = None;
                        let lbl = rusttube_ui::panels::sponsor_category_label_ru(&seg.category);
                        sb_toast = Some((format!("Пропущено: {}", lbl), Instant::now()));
                        continue;
                    } else if key == RemoteKey::Back {
                        // Dismiss prompt for this segment UUID without blocking normal Back action
                        sb_prompt_dismissed_uuid = Some(seg.uuid.clone());
                        sb_prompt_seg = None;
                        sb_prompt_shown_at = None;
                    }
                }

                if autoplay_started.is_some() {
                    match key {
                        RemoteKey::Left => {
                            autoplay_focus_btn = 0;
                            continue;
                        }
                        RemoteKey::Right => {
                            autoplay_focus_btn = 1;
                            continue;
                        }
                        RemoteKey::Back => {
                            rusttube_core::rt_info!("autoplay", "cancelled by Back for video_id={}", active_video_id);
                            autoplay_started = None;
                            autoplay_next_item = None;
                            autoplay_dismissed_for_vid = Some(active_video_id.clone());
                            autoplay_focus_btn = 0;
                            let _ = player.pause();
                            osd_force_hidden = false;
                            last_osd_activity = Instant::now();
                            sb_toast = Some(("Автопереход отменён".into(), Instant::now()));
                            continue;
                        }
                        RemoteKey::Select => {
                            if autoplay_focus_btn == 1 {
                                rusttube_core::rt_info!("autoplay", "cancelled by button for video_id={}", active_video_id);
                                autoplay_started = None;
                                autoplay_next_item = None;
                                autoplay_dismissed_for_vid = Some(active_video_id.clone());
                                autoplay_focus_btn = 0;
                                let _ = player.pause();
                                osd_force_hidden = false;
                                last_osd_activity = Instant::now();
                                sb_toast = Some(("Автопереход отменён".into(), Instant::now()));
                            } else {
                                autoplay_started = None;
                                autoplay_dismissed_for_vid = None;
                                autoplay_focus_btn = 0;
                                if let Some(next_item) = autoplay_next_item.take() {
                                    rusttube_core::rt_info!("autoplay", "play now video_id={}", next_item.video_id);
                                    if let Some(pos) = watch_queue.iter().position(|v| v.video_id == next_item.video_id) {
                                        watch_queue_idx = pos;
                                    }
                                    save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                    start_video_watch(
                                        &next_item, true, &mut nav, &mut active_video_id,
                                        &mut active_video_item, &mut active_watch, &mut player,
                                        &mut subtitles_data, &mut comments, &mut live_chat,
                                        &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                        #[cfg(feature = "sponsorblock")] &sb_client,
                                        #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                        #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                    );
                                }
                            }
                            continue;
                        }
                        RemoteKey::Up | RemoteKey::Down => {
                            continue;
                        }
                        _ => {}
                    }
                }

                if active_panel != PlayerPanel::None {
                    let max_rows = panel_row_count(active_panel, active_watch.as_ref(), comments.len(), live_chat.len());
                    match key {
                        RemoteKey::Back => {
                            if matches!(active_panel, PlayerPanel::Quality | PlayerPanel::Captions | PlayerPanel::AudioQuality | PlayerPanel::AudioTrack | PlayerPanel::Speed | PlayerPanel::Loop | PlayerPanel::SponsorBlock) {
                                active_panel = PlayerPanel::Settings;
                                panel_idx = last_settings_idx;
                            } else {
                                active_panel = PlayerPanel::None;
                            }
                        }
                        RemoteKey::Up if panel_idx > 0 => { panel_idx -= 1; }
                        RemoteKey::Down if panel_idx + 1 < max_rows => { panel_idx += 1; }
                        RemoteKey::Select => {
                            if active_panel == PlayerPanel::Settings {
                                match panel_idx {
                                    0 => {
                                        last_settings_idx = 0;
                                        active_panel = PlayerPanel::Quality;
                                        panel_idx = QUALITIES.iter().position(|&h| h == cfg.max_video_height).unwrap_or(0);
                                    }
                                    1 => {
                                        last_settings_idx = 1;
                                        active_panel = PlayerPanel::Captions;
                                        panel_idx = if subtitles_enabled { active_caption_idx.map(|i| i + 1).unwrap_or(0) } else { 0 };
                                    }
                                    2 => {
                                        last_settings_idx = 2;
                                        active_panel = PlayerPanel::AudioQuality;
                                        panel_idx = audio_quality_idx;
                                    }
                                    3 => {
                                        last_settings_idx = 3;
                                        active_panel = PlayerPanel::AudioTrack;
                                        panel_idx = active_watch
                                            .as_ref()
                                            .and_then(|pb| {
                                                rusttube_player::selector::compatible_audio_indices(pb)
                                                    .iter()
                                                    .position(|&i| i == active_audio_idx)
                                            })
                                            .unwrap_or(0);
                                    }
                                    4 => {
                                        last_settings_idx = 4;
                                        active_panel = PlayerPanel::Speed;
                                        panel_idx = SPEEDS.iter().position(|&s| (s - player.speed).abs() < 0.01).unwrap_or(0);
                                    }
                                    5 => {
                                        last_settings_idx = 5;
                                        active_panel = PlayerPanel::Loop;
                                        panel_idx = if matches!(loop_mode, LoopMode::Off) { 0 } else { 1 };
                                    }
                                    6 => {
                                        audio_only = !audio_only;
                                        player.set_audio_only(audio_only);
                                        let _ = player.set_video_area(0, 0, 1920, 1080);
                                        if let Some(ref pb) = active_watch {
                                            let pos = player.position_secs();
                                            let start = if pos > 1.0 { pos } else { 0.0 };
                                            let _ = player.open_playback_at(
                                                pb.clone(),
                                                cfg.max_video_height,
                                                Some(active_audio_idx),
                                                start,
                                            );
                                        }
                                        if audio_only {
                                            active_panel = PlayerPanel::None;
                                            osd_force_hidden = true;
                                            sb_toast = Some(("Режим «Только аудио» включён".into(), Instant::now()));
                                        } else {
                                            sb_toast = Some(("Видео включено".into(), Instant::now()));
                                        }
                                    }
                                    7 => {
                                        last_settings_idx = 7;
                                        active_panel = PlayerPanel::SponsorBlock;
                                        panel_idx = 0;
                                    }
                                    8 => {
                                        cfg.preferred_codec = cfg.preferred_codec.next();
                                        let _ = cfg.save(&cfg_path);
                                        player.set_playback_profile(cfg.playback_profile());
                                        if let Some(ref pb) = active_watch {
                                            let pos = player.position_secs();
                                            let start = if pos > 1.0 { pos } else { 0.0 };
                                            let _ = player.open_playback_at(pb.clone(), cfg.max_video_height, Some(active_audio_idx), start);
                                        }
                                        sb_toast = Some((format!("Кодек видео: {}", cfg.preferred_codec.label_ru()), Instant::now()));
                                    }
                                    9 => {
                                        cfg.max_video_fps = if cfg.max_video_fps <= 30 { 60 } else { 30 };
                                        let _ = cfg.save(&cfg_path);
                                        player.set_playback_profile(cfg.playback_profile());
                                        if let Some(ref pb) = active_watch {
                                            let pos = player.position_secs();
                                            let start = if pos > 1.0 { pos } else { 0.0 };
                                            let _ = player.open_playback_at(pb.clone(), cfg.max_video_height, Some(active_audio_idx), start);
                                        }
                                        sb_toast = Some((format!("Макс. частота кадров: {} fps", cfg.max_video_fps), Instant::now()));
                                    }
                                    _ => {}
                                }
                            } else if active_panel == PlayerPanel::Description {
                                if panel_idx == 0 {
                                    if let Some(cid) = active_watch.as_ref().and_then(|w| w.channel_id.clone()) {
                                        active_panel = PlayerPanel::None;
                                        save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                        let _ = player.stop();
                                        active_watch = None;
                                        active_video_id.clear();
                                        audio_only = false;
                                        player.set_audio_only(false);
                                        let _ = player.set_video_area(0, 0, 1920, 1080);
                                        sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                        channel_req_gen = channel_req_gen.wrapping_add(1);
                                        let req_gen = channel_req_gen;
                                        let it = innertube.clone();
                                        let tx = msg_tx.clone();
                                        std::thread::spawn(move || {
                                            let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                            let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                        });
                                    }
                                } else if let Some(ref w) = active_watch {
                                    let lines = rusttube_ui::panels::description_lines(&w.description);
                                    if let Some(line) = lines.get(panel_idx - 1) {
                                        if let Some(secs) = rusttube_ui::panels::parse_description_timestamp(line) {
                                            let _ = player.seek_absolute(secs); last_seek_at = Instant::now();
                                            let total = secs.max(0.0) as u64;
                                            let ts = if total >= 3600 {
                                                format!("{}:{:02}:{:02}", total / 3600, (total % 3600) / 60, total % 60)
                                            } else {
                                                format!("{}:{:02}", total / 60, total % 60)
                                            };
                                            sb_toast = Some((format!("Переход к {}", ts), Instant::now()));
                                        }
                                    }
                                }
                            } else {
                                apply_panel_selection(
                                &mut active_panel, panel_idx, &mut cfg, &cfg_path,
                                active_watch.as_ref(), &mut player, &http, &msg_tx,
                                &active_video_id, &mut subtitles_enabled,
                                &mut active_caption_idx, &mut active_audio_idx, &mut audio_quality_idx, &mut loop_mode, &mut sb_toast,
                            );
                            let keep_open = active_panel == PlayerPanel::Captions
                                && panel_idx > active_watch.as_ref().map(|w| w.captions.len().min(6)).unwrap_or(0);
                            if !keep_open && matches!(active_panel, PlayerPanel::Quality | PlayerPanel::Speed | PlayerPanel::Captions | PlayerPanel::AudioTrack | PlayerPanel::AudioQuality | PlayerPanel::Loop | PlayerPanel::Chapters) {
                                active_panel = PlayerPanel::None;
                            }
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                if show_up_next {
                    let up_items_len = active_watch
                        .as_ref()
                        .map(|w| w.related_videos.len())
                        .filter(|&n| n > 0)
                        .unwrap_or(watch_queue.len());
                    match key {
                        RemoteKey::Up | RemoteKey::Back => { show_up_next = false; }
                        RemoteKey::Left if up_next_idx > 0 => { up_next_idx -= 1; }
                        RemoteKey::Right if up_next_idx + 1 < up_items_len => { up_next_idx += 1; }
                        RemoteKey::Select => {
                            let picked = active_watch
                                .as_ref()
                                .and_then(|w| w.related_videos.get(up_next_idx).cloned())
                                .or_else(|| watch_queue.get(up_next_idx).cloned());
                            if let Some(next_item) = picked {
                                if let Some(ref w) = active_watch {
                                    if !w.related_videos.is_empty() {
                                        watch_queue = w.related_videos.clone();
                                    }
                                }
                                watch_queue_idx = up_next_idx;
                                show_up_next = false;
                                #[cfg(feature = "sponsorblock")]
                                {
                                    sb_prompt_seg = None;
                                    sb_prompt_shown_at = None;
                                    sb_prompt_dismissed_uuid = None;
                                }
                                save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                start_video_watch(
                                    &next_item, true, &mut nav, &mut active_video_id,
                                    &mut active_video_item, &mut active_watch, &mut player,
                                    &mut subtitles_data, &mut comments, &mut live_chat,
                                    &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                    #[cfg(feature = "sponsorblock")] &sb_client,
                                    #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                    #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                );
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                match key {
                    RemoteKey::PlayPause => {
                        let was_playing = player.state() == PlaybackState::Playing;
                        let _ = player.toggle_play_pause();
                        if was_playing {
                            let pos_secs = player.position_secs();
                            if store.auth_tokens.is_some() && pos_secs > 2.0 {
                                if let Some(ref w) = active_watch {
                                    if let Some(ref url) = w.watchtime_url {
                                        let it = innertube.clone();
                                        let url = url.clone();
                                        let vid_id = w.video_id.clone();
                                        let cpn = current_cpn.clone();
                                        let st = last_watchtime_pos;
                                        let len = w.length_secs;
                                        let rt = playback_started_at.elapsed().as_secs_f64();
                                        bg_pool.submit_coalesced("watchtime", move || {
                                            let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", false);
                                        });
                                    }
                                }
                                last_watchtime_pos = pos_secs;
                                last_watchtime_sent = Instant::now();
                            }
                        }
                        continue;
                    }
                    RemoteKey::Play => { let _ = player.play(); continue; }
                    RemoteKey::Pause => {
                        let _ = player.pause();
                        let pos_secs = player.position_secs();
                        if store.auth_tokens.is_some() && pos_secs > 2.0 {
                            if let Some(ref w) = active_watch {
                                if let Some(ref url) = w.watchtime_url {
                                    let it = innertube.clone();
                                    let url = url.clone();
                                    let vid_id = w.video_id.clone();
                                    let cpn = current_cpn.clone();
                                    let st = last_watchtime_pos;
                                    let len = w.length_secs;
                                    let rt = playback_started_at.elapsed().as_secs_f64();
                                    bg_pool.submit_coalesced("watchtime", move || {
                                        let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", false);
                                    });
                                }
                            }
                            last_watchtime_pos = pos_secs;
                            last_watchtime_sent = Instant::now();
                        }
                        continue;
                    }
                    RemoteKey::Rewind => {
                        if let Some(ref info) = active_watch {
                            if !info.is_live && info.length_secs > 1.0 {
                                let base = seek_preview_secs.unwrap_or_else(|| player.position_secs());
                                seek_preview_secs = Some((base - 10.0).clamp(0.0, info.length_secs));
                                seek_preview_last_input = Some(Instant::now());
                                nav.focus = FocusZone::PlayerSeekbar;
                                osd_force_hidden = false;
                                last_osd_activity = Instant::now();
                                continue;
                            }
                        }
                        let _ = player.seek_relative(-10.0);
                        continue;
                    }
                    RemoteKey::FastForward => {
                        if let Some(ref info) = active_watch {
                            if !info.is_live && info.length_secs > 1.0 {
                                let base = seek_preview_secs.unwrap_or_else(|| player.position_secs());
                                seek_preview_secs = Some((base + 10.0).clamp(0.0, info.length_secs));
                                seek_preview_last_input = Some(Instant::now());
                                nav.focus = FocusZone::PlayerSeekbar;
                                osd_force_hidden = false;
                                last_osd_activity = Instant::now();
                                continue;
                            }
                        }
                        let _ = player.seek_relative(10.0);
                        continue;
                    }
                    RemoteKey::Digit(d) => {
                        if let Some(ref info) = active_watch {
                            if !info.is_live && info.length_secs > 1.0 {
                                let target = info.length_secs * (d as f64) / 10.0;
                                let _ = player.seek_absolute(target); last_seek_at = Instant::now();
                                sb_toast = Some((format!("Перемотка: {}0%", d), Instant::now()));
                            }
                        }
                        continue;
                    }
                    RemoteKey::Up | RemoteKey::Down if !was_osd_visible => {
                        osd_force_hidden = false;
                        last_osd_activity = Instant::now();
                        nav.focus = FocusZone::PlayerControls { button: 4 };
                        continue;
                    }
                    RemoteKey::Left if !was_osd_visible || matches!(nav.focus, FocusZone::PlayerSeekbar) => {
                        osd_force_hidden = false;
                        last_osd_activity = Instant::now();
                        nav.focus = FocusZone::PlayerSeekbar;
                        if let Some(ref info) = active_watch {
                            if !info.is_live && info.length_secs > 1.0 {
                                let base = seek_preview_secs.unwrap_or_else(|| player.position_secs());
                                seek_preview_secs = Some((base - 10.0).clamp(0.0, info.length_secs));
                                seek_preview_last_input = Some(Instant::now());
                                continue;
                            }
                        }
                        let _ = player.seek_relative(-10.0);
                        continue;
                    }
                    RemoteKey::Right if !was_osd_visible || matches!(nav.focus, FocusZone::PlayerSeekbar) => {
                        osd_force_hidden = false;
                        last_osd_activity = Instant::now();
                        nav.focus = FocusZone::PlayerSeekbar;
                        if let Some(ref info) = active_watch {
                            if !info.is_live && info.length_secs > 1.0 {
                                let base = seek_preview_secs.unwrap_or_else(|| player.position_secs());
                                seek_preview_secs = Some((base + 10.0).clamp(0.0, info.length_secs));
                                seek_preview_last_input = Some(Instant::now());
                                continue;
                            }
                        }
                        let _ = player.seek_relative(10.0);
                        continue;
                    }
                    RemoteKey::Select if seek_preview_secs.is_some() => {
                        if let Some(target) = seek_preview_secs.take() {
                            seek_preview_last_input = None;
                            let _ = player.seek_absolute(target); last_seek_at = Instant::now();
                        }
                        continue;
                    }
                    RemoteKey::Back if seek_preview_secs.is_some() => {
                        seek_preview_secs = None;
                        seek_preview_last_input = None;
                        continue;
                    }
                    RemoteKey::Up | RemoteKey::Select if matches!(nav.focus, FocusZone::PlayerSeekbar) => {
                        if let Some(ref info) = active_watch {
                            if !info.chapters.is_empty() {
                                let pos_secs = player.position_secs();
                                active_panel = PlayerPanel::Chapters;
                                panel_idx = info.chapters.iter().rposition(|c| pos_secs >= c.start_secs).unwrap_or(0);
                                continue;
                            }
                        }
                    }
                    RemoteKey::Down if matches!(nav.focus, FocusZone::PlayerControls { .. }) => {
                        let has_related = active_watch
                            .as_ref()
                            .map(|w| !w.related_videos.is_empty())
                            .unwrap_or(false)
                            || !watch_queue.is_empty();
                        if has_related {
                            show_up_next = true;
                            up_next_idx = 0;
                            continue;
                        }
                    }
                    RemoteKey::Blue | RemoteKey::Info => {
                        active_panel = PlayerPanel::Description;
                        panel_idx = 0;
                        continue;
                    }
                    RemoteKey::Menu => {
                        active_panel = PlayerPanel::Quality;
                        panel_idx = QUALITIES.iter().position(|&h| h == cfg.max_video_height).unwrap_or(0);
                        continue;
                    }
                    RemoteKey::Red => {
                        active_panel = PlayerPanel::AudioTrack;
                        panel_idx = active_watch
                            .as_ref()
                            .and_then(|pb| {
                                rusttube_player::selector::compatible_audio_indices(pb)
                                    .iter()
                                    .position(|&i| i == active_audio_idx)
                            })
                            .unwrap_or(0);
                        continue;
                    }
                    RemoteKey::Yellow => {
                        loop_mode = loop_mode.next();
                        sb_toast = Some((format!("Режим повтора: {}", loop_mode.label_ru()), Instant::now()));
                        continue;
                    } RemoteKey::ChannelUp => { if let Some(ref info) = active_watch { if !info.chapters.is_empty() { let pos_secs = player.position_secs(); let total = info.chapters.len(); if let Some((idx, ch)) = info.chapters.iter().enumerate().find(|(_, c)| c.start_secs > pos_secs + 1.0) { let _ = player.seek_absolute(ch.start_secs); last_osd_activity = Instant::now(); osd_force_hidden = false; sb_toast = Some((format!("Глава {}/{}: {}", idx + 1, total, ch.title), Instant::now())); } } } continue; } RemoteKey::ChannelDown => { if let Some(ref info) = active_watch { if !info.chapters.is_empty() { let pos_secs = player.position_secs(); let chapters = &info.chapters; let total = chapters.len(); let cur = chapters.iter().rposition(|c| pos_secs >= c.start_secs).unwrap_or(0); let target = if pos_secs - chapters[cur].start_secs > 3.0 { cur } else { cur.saturating_sub(1) }; let ch = &chapters[target]; let _ = player.seek_absolute(ch.start_secs); last_osd_activity = Instant::now(); osd_force_hidden = false; sb_toast = Some((format!("Глава {}/{}: {}", target + 1, total, ch.title), Instant::now())); } } continue; }
                    #[cfg(feature = "sponsorblock")]
                    RemoteKey::Green => {
                        if let Some(prev_pos) = last_sb_skip_from.take() {
                            let _ = player.seek_absolute(prev_pos);
                            sb_toast = Some(("SponsorBlock: пропуск отменён".into(), Instant::now()));
                        }
                        continue;
                    }
                    RemoteKey::Back if was_osd_visible => {
                        osd_force_hidden = true;
                        last_osd_activity = Instant::now()
                            .checked_sub(Duration::from_secs(10))
                            .unwrap_or_else(Instant::now);
                        continue;
                    }
                    RemoteKey::Back | RemoteKey::Stop => {
                        osd_force_hidden = false;
                        seek_preview_secs = None;
                        seek_preview_last_input = None;
                        save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                        apply_watched_progress(&store, &mut feed);
                        if let Some(ref mut ch) = active_channel {
                            for sh in &mut ch.shelves {
                                apply_progress_to_items(&store, &mut sh.items);
                            }
                        }
                        if let Some(ref mut pl) = active_playlist {
                            apply_progress_to_items(&store, &mut pl.items);
                        }
                        let pos_secs = player.position_secs();
                        if store.auth_tokens.is_some() && pos_secs > 2.0 {
                            if let Some(ref w) = active_watch {
                                if let Some(ref url) = w.watchtime_url {
                                    let it = innertube.clone();
                                    let url = url.clone();
                                    let vid_id = w.video_id.clone();
                                    let cpn = current_cpn.clone();
                                    let st = last_watchtime_pos;
                                    let len = w.length_secs;
                                    let rt = playback_started_at.elapsed().as_secs_f64();
                                    bg_pool.submit_coalesced("watchtime", move || {
                                        let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", true);
                                    });
                                }
                            }
                        }
                        let _ = player.stop();
                        audio_only = false;
                        player.set_audio_only(false);
                        let _ = player.set_video_area(0, 0, 1920, 1080);
                        active_watch = None;
                        active_video_id.clear();
                        active_panel = PlayerPanel::None;
                        show_up_next = false;
                        autoplay_started = None;
                        #[cfg(feature = "sponsorblock")]
                        {
                            sb_prompt_seg = None;
                            sb_prompt_shown_at = None;
                            sb_prompt_dismissed_uuid = None;
                            if sb_muted_active {
                                let _ = player.set_muted(false);
                                sb_muted_active = false;
                            }
                        }
                        nav.pop_screen();
                        continue;
                    }
                    RemoteKey::Select => {
                        if let FocusZone::PlayerControls { button } = nav.focus {
                            match button {
                            0 => {
                                if let Some(cid) = active_watch.as_ref().and_then(|w| w.channel_id.clone()) {
                                    save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                    let _ = player.stop();
                                    active_watch = None;
                                    active_video_id.clear();
                                    audio_only = false;
                                    player.set_audio_only(false);
                                    let _ = player.set_video_area(0, 0, 1920, 1080);
                                    sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                    channel_req_gen = channel_req_gen.wrapping_add(1);
                                    let req_gen = channel_req_gen;
                                    let it = innertube.clone();
                                    let tx = msg_tx.clone();
                                    std::thread::spawn(move || {
                                        let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                        let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                    });
                                } else {
                                    sb_toast = Some(("ID канала недоступен".into(), Instant::now()));
                                }
                            }
                            1 => { active_panel = PlayerPanel::Description; panel_idx = 0; }
                            2 => {
                                if let Some(cid) = active_watch.as_ref().and_then(|w| w.channel_id.clone()) {
                                    let ch_name = active_watch.as_ref().map(|w| w.channel_name.clone()).unwrap_or_default();
                                    let subbed = store.toggle_subscribe(&cid, &ch_name);
                                    let it = innertube.clone();
                                    let cid_clone = cid.clone();
                                    std::thread::spawn(move || { let _ = it.toggle_subscribe(&cid_clone, subbed); });
                                    sb_toast = Some((if subbed { "Вы подписались на канал" } else { "Подписка отменена" }.into(), Instant::now()));
                                } else {
                                    sb_toast = Some(("ID канала недоступен".into(), Instant::now()));
                                }
                            }
                            3 => {
                                if let Some(prev_entry) = store.history.get(1).cloned() {
                                    save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                    start_video_watch(
                                        &prev_entry.video, true, &mut nav, &mut active_video_id,
                                        &mut active_video_item, &mut active_watch, &mut player,
                                        &mut subtitles_data, &mut comments, &mut live_chat,
                                        &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                        #[cfg(feature = "sponsorblock")] &sb_client,
                                        #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                        #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                    );
                                }
                            }
                            4 => { let _ = player.toggle_play_pause(); }
                            5 => {
                                if let Some(next_item) = advance_queue(&watch_queue, &mut watch_queue_idx, loop_mode) {
                                    save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                    start_video_watch(
                                        &next_item, true, &mut nav, &mut active_video_id,
                                        &mut active_video_item, &mut active_watch, &mut player,
                                        &mut subtitles_data, &mut comments, &mut live_chat,
                                        &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                        #[cfg(feature = "sponsorblock")] &sb_client,
                                        #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                        #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                    );
                                }
                            }
                            6 => {
                                if store.auth_tokens.is_none() {
                                    sb_toast = Some(("Войдите в аккаунт Google для оценки видео".into(), Instant::now()));
                                } else if let Some(item) = active_video_item.clone() {
                                    let liked = store.toggle_like(item.clone());
                                    if liked {
                                        is_disliked = false;
                                    }
                                    spawn_rate(&innertube, item.video_id, if liked { "like" } else { "none" });
                                    sb_toast = Some((if liked { "Отмечено «Нравится»" } else { "Отметка «Нравится» снята" }.into(), Instant::now()));
                                }
                            }
                            7 => {
                                if store.auth_tokens.is_none() {
                                    sb_toast = Some(("Войдите в аккаунт Google для оценки видео".into(), Instant::now()));
                                } else if let Some(item) = active_video_item.clone() {
                                    is_disliked = !is_disliked;
                                    if is_disliked && store.is_liked(&item.video_id) {
                                        let _ = store.toggle_like(item.clone());
                                    }
                                    spawn_rate(&innertube, item.video_id, if is_disliked { "dislike" } else { "none" });
                                    sb_toast = Some((if is_disliked { "Отмечено «Не нравится»" } else { "Оценка снята" }.into(), Instant::now()));
                                }
                            }
                            8 => {
                                let is_live = active_watch.as_ref().map(|w| w.is_live).unwrap_or(false);
                                active_panel = if is_live { PlayerPanel::LiveChat } else { PlayerPanel::Comments };
                                panel_idx = 0;
                            }
                            9 => {
                                subtitles_enabled = !subtitles_enabled;
                                if subtitles_enabled {
                                    if let Some(ref info) = active_watch {
                                        if info.captions.is_empty() {
                                            subtitles_enabled = false;
                                            sb_toast = Some(("Субтитры недоступны".into(), Instant::now()));
                                        } else {
                                            if active_caption_idx.is_none() {
                                                let ci = info.captions.iter().position(|c| c.language_code.starts_with("ru"))
                                                    .or_else(|| info.captions.iter().position(|c| c.language_code.starts_with("en")))
                                                    .unwrap_or(0);
                                                active_caption_idx = Some(ci);
                                            }
                                            if subtitles_data.is_none() {
                                                if let Some(ci) = active_caption_idx {
                                                    if let Some(track) = info.captions.get(ci) {
                                                        spawn_fetch_subtitles(&http, track, &track.language_code, &active_video_id, &msg_tx);
                                                    }
                                                }
                                            }
                                        }
                                    } else {
                                        subtitles_enabled = false;
                                        sb_toast = Some(("Субтитры недоступны".into(), Instant::now()));
                                    }
                                }
                            }
                            10 => {
                                if let Some(item) = active_video_item.clone() {
                                    let added = store.toggle_watch_later(item.clone());
                                    let it = innertube.clone();
                                    let vid = item.video_id.clone();
                                    std::thread::spawn(move || {
                                        if added { let _ = it.add_to_watch_later(&vid); } else { let _ = it.remove_from_watch_later(&vid); }
                                    });
                                    sb_toast = Some((if added { "Добавлено в «Смотреть позже»" } else { "Удалено из «Смотреть позже»" }.into(), Instant::now()));
                                }
                            }
                            11 => { active_panel = PlayerPanel::Settings; panel_idx = 0; }
                            _ => {}
                     
                            }
                            continue;
                        }
                    }
                    _ => {}
                }
            }

            if nav.screen == ActiveScreen::Browse(NavSection::Search) && key == RemoteKey::Yellow {
                let pos = SearchFilter::ALL.iter().position(|&f| f == search_filter).unwrap_or(0);
                search_filter = SearchFilter::ALL[(pos + 1) % SearchFilter::ALL.len()];
                if !search_query.trim().is_empty() {
                    feed_loading = true;
                    spawn_search(&innertube, search_query.trim().to_string(), search_filter, &msg_tx);
                }
                continue;
            }

            if key == RemoteKey::Select {
                if feed.shelves.is_empty()
                    && feed_error.is_some()
                    && matches!(nav.screen, ActiveScreen::Browse(_))
                    && matches!(nav.focus, FocusZone::ShelfCard { .. })
                {
                    feed_loading = true;
                    feed_error = None;
                    spawn_browse_section(&innertube, nav.active_section, None, &msg_tx);
                    continue;
                }
                match nav.focus {
                    FocusZone::ShelfCard { shelf, card } => {
                        if let Some(item) = feed.shelves.get(shelf).and_then(|s| s.items.get(card)).cloned() {
                            if item.video_id.starts_with("ch:") {
                                if let Some(cid) = item.channel_id.clone().or_else(|| item.video_id.strip_prefix("ch:").map(str::to_string)) {
                                    channel_req_gen = channel_req_gen.wrapping_add(1);
                                    let req_gen = channel_req_gen;
                                    let it = innertube.clone();
                                    let tx = msg_tx.clone();
                                    std::thread::spawn(move || {
                                        let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                        let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                    });
                                    sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                }
                                continue;
                            }
                            if item.is_mix || item.playlist_id.is_some() {
                                if let Some(pid) = item.playlist_id.clone() {
                                    let seed_vid = if item.video_id.len() == 11 { Some(item.video_id.clone()) } else { None };
                                    let it = innertube.clone();
                                    let tx = msg_tx.clone();
                                    std::thread::spawn(move || {
                                        let res = it.browse_playlist_with_seed(&pid, seed_vid.as_deref()).map_err(|e| e.to_string());
                                        let _ = tx.send(AsyncMsg::PlaylistLoaded(seed_vid, res));
                                    });
                                    continue;
                                }
                            }
                            if item.is_short || nav.active_section == NavSection::Shorts {
                                if shorts_items.is_empty() {
                                    shorts_items = feed.shelves.get(shelf).map(|s| s.items.clone()).unwrap_or_else(|| vec![item.clone()]);
                                }
                                shorts_idx = shorts_items.iter().position(|x| x.video_id == item.video_id).unwrap_or(0);
                                let _ = player.set_video_area(656, 0, 608, 1080);
                                nav.push_screen(ActiveScreen::ShortsPlayer);
                                nav.focus = FocusZone::PlayerControls { button: 0 };
                                start_video_watch(
                                    &item, false, &mut nav, &mut active_video_id,
                                    &mut active_video_item, &mut active_watch, &mut player,
                                    &mut subtitles_data, &mut comments, &mut live_chat,
                                    &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                    #[cfg(feature = "sponsorblock")] &sb_client,
                                    #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                    #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                );
                                continue;
                            }
                            watch_queue.clear();
                            watch_queue_idx = 0;
                            start_video_watch(
                                &item, true, &mut nav, &mut active_video_id,
                                &mut active_video_item, &mut active_watch, &mut player,
                                &mut subtitles_data, &mut comments, &mut live_chat,
                                &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                #[cfg(feature = "sponsorblock")] &sb_client,
                                #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                            );
                            continue;
                        }
                    }
                    FocusZone::SearchResult { index } => {
                        if let Some(item) = feed.shelves.first().and_then(|s| s.items.get(index)).cloned() {
                            if item.video_id.starts_with("ch:") {
                                if let Some(cid) = item.channel_id.clone().or_else(|| item.video_id.strip_prefix("ch:").map(str::to_string)) {
                                    channel_req_gen = channel_req_gen.wrapping_add(1);
                                    let req_gen = channel_req_gen;
                                    let it = innertube.clone();
                                    let tx = msg_tx.clone();
                                    std::thread::spawn(move || {
                                        let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                        let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                    });
                                    sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                }
                                continue;
                            }
                            if item.is_mix || item.playlist_id.is_some() {
                                if let Some(pid) = item.playlist_id.clone() {
                                    let seed_vid = if item.video_id.len() == 11 { Some(item.video_id.clone()) } else { None };
                                    let it = innertube.clone();
                                    let tx = msg_tx.clone();
                                    std::thread::spawn(move || {
                                        let res = it.browse_playlist_with_seed(&pid, seed_vid.as_deref()).map_err(|e| e.to_string());
                                        let _ = tx.send(AsyncMsg::PlaylistLoaded(seed_vid, res));
                                    });
                                    continue;
                                }
                            }
                            watch_queue.clear();
                            watch_queue_idx = 0;
                            start_video_watch(
                                &item, true, &mut nav, &mut active_video_id,
                                &mut active_video_item, &mut active_watch, &mut player,
                                &mut subtitles_data, &mut comments, &mut live_chat,
                                &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                #[cfg(feature = "sponsorblock")] &sb_client,
                                #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                            );
                            continue;
                        }
                    }
                    FocusZone::CategoryChips { index } => {
                        nav.selected_chip = index;
                        nav.reset_feed_scroll();
                        if let Some(chip) = feed.chips.get(index).cloned() {
                            feed_loading = true;
                            feed_error = None;
                            if let Some(params) = chip.browse_params {
                                spawn_browse_section(&innertube, nav.active_section, Some(params), &msg_tx);
                            } else if index == 0 {
                                spawn_browse_section(&innertube, nav.active_section, None, &msg_tx);
                            } else {
                                spawn_search(&innertube, chip.title, SearchFilter::All, &msg_tx);
                            }
                        }
                        continue;
                    }
                    FocusZone::SearchKeyboard { row, col } => {
                        handle_keyboard_select(
                            &mut nav, &mut search_query, search_filter, row, col,
                            &mut store, &innertube, &bg_pool, &msg_tx,
                        );
                        continue;
                    }
                    FocusZone::SearchFilter { index } => {
                        if let Some(&f) = SearchFilter::ALL.get(index) {
                            search_filter = f;
                            if !search_query.trim().is_empty() {
                                feed_loading = true;
                                feed_error = None;
                                spawn_search(&innertube, search_query.trim().to_string(), search_filter, &msg_tx);
                            }
                            sb_toast = Some((format!("Фильтр поиска: {}", f.label_ru()), Instant::now()));
                        }
                        continue;
                    }
                    FocusZone::SearchSuggestion { index } => {
                        if let Some(sug) = search_suggestions.get(index).cloned() {
                            search_query = sug.clone();
                            store.record_search(&sug);
                            feed_loading = true;
                            feed_error = None;
                            spawn_search(&innertube, sug, search_filter, &msg_tx);
                            nav.focus = FocusZone::SearchResult { index: 0 };
                        }
                        continue;
                    }
                    FocusZone::SettingsList { index } => {
                        if nav.settings_tab == 1 {
                            match index {
                                0 => cfg.anim_ui = !cfg.anim_ui,
                                1 => cfg.anim_player_osd = !cfg.anim_player_osd,
                                2 => cfg.anim_subtitles = !cfg.anim_subtitles,
                                3 => cfg.anim_panels = !cfg.anim_panels,
                                4 => cfg.anim_focus = !cfg.anim_focus,
                                _ => {}
                            }
                            let _ = cfg.save(&cfg_path);
                            continue;
                        }
                        if nav.settings_tab == 2 {
                            if index == 0 {
                                cfg.sponsorblock.enabled = !cfg.sponsorblock.enabled;
                                let st = if cfg.sponsorblock.enabled { "Включён" } else { "Выключен" };
                                rusttube_core::rt_info!("sponsorblock", "settings enabled={}", cfg.sponsorblock.enabled);
                                sb_toast = Some((format!("SponsorBlock: {}", st), Instant::now()));
                            } else if index == 1 {
                                cfg.sponsorblock.show_seekbar_markers = !cfg.sponsorblock.show_seekbar_markers;
                                let st = if cfg.sponsorblock.show_seekbar_markers { "Вкл" } else { "Выкл" };
                                sb_toast = Some((format!("Маркеры SponsorBlock: {}", st), Instant::now()));
                            } else if index == 2 {
                                cfg.sponsorblock.show_skip_toast = !cfg.sponsorblock.show_skip_toast;
                                let st = if cfg.sponsorblock.show_skip_toast { "Вкл" } else { "Выкл" };
                                sb_toast = Some((format!("Уведомления SponsorBlock: {}", st), Instant::now()));
                            } else if let Some(&(cat, label, _)) = SB_CATS.get(index - 3) {
                                let cur = cfg.sponsorblock.categories.get(cat).copied().unwrap_or(rusttube_core::config::SponsorAction::Off);
                                let next = cur.next();
                                cfg.sponsorblock.categories.insert(cat.to_string(), next);
                                rusttube_core::rt_info!("sponsorblock", "settings category {} -> {}", cat, next.as_str());
                                sb_toast = Some((format!("{}: {}", label, next.label_ru()), Instant::now()));
                            }
                            let _ = cfg.save(&cfg_path);
                            continue;
                        }
                        match index {
                            0 => {
                                nav.push_screen(ActiveScreen::AccountPicker);
                            }
                            1 => {
                                cfg.sponsorblock.enabled = !cfg.sponsorblock.enabled;
                                let _ = cfg.save(&cfg_path);
                            }
                            2 => {
                                sb_toast = Some((
                                    "Блокировка рекламы в InnerTube всегда активна".into(),
                                    Instant::now(),
                                ));
                            }
                            3 => {
                                let pos = QUALITIES.iter().position(|&h| h == cfg.max_video_height).unwrap_or(0);
                                cfg.max_video_height = QUALITIES[(pos + 1) % QUALITIES.len()];
                                player.set_playback_profile(cfg.playback_profile());
                                let _ = cfg.save(&cfg_path);
                                let lbl = if cfg.max_video_height == 0 { "Авто".to_string() } else { format!("{}p", cfg.max_video_height) };
                                sb_toast = Some((format!("Качество видео: {}", lbl), Instant::now()));
                            }
                            4 => {
                                cfg.subtitles.enabled_by_default = !cfg.subtitles.enabled_by_default;
                                subtitles_enabled = cfg.subtitles.enabled_by_default;
                                let _ = cfg.save(&cfg_path);
                            }
                            5 => {
                                cfg.language = if cfg.language == Language::Ru { Language::En } else { Language::Ru };
                                cfg.region_code = if cfg.language == Language::Ru { "RU".into() } else { "US".into() };
                                innertube.set_locale(cfg.language, &cfg.region_code);
                                let _ = cfg.save(&cfg_path);
                                spawn_browse_section(&innertube, NavSection::Home, None, &msg_tx);
                                sb_toast = Some(("Язык обновлён".into(), Instant::now()));
                            }
                            6 => {
                                cfg.autoplay_next = !cfg.autoplay_next;
                                let _ = cfg.save(&cfg_path);
                            }
                            7 => {
                                store.clear_history();
                                sb_toast = Some(("История просмотра очищена".into(), Instant::now()));
                            }
                            8 => {
                                if store.auth_tokens.is_some() {
                                    store.sign_out();
                                    innertube.set_access_token(None);
                                    innertube.set_refresh_token(None);
                                    sb_toast = Some(("Выход из аккаунта выполнен".into(), Instant::now()));
                                }
                            }
                            9 => {
                                if web_remote_server.is_none() {
                                    let tx_rem = msg_tx.clone();
                                    if let Ok(srv) = devmode::LocalPairingServer::start_with_remote(move |cmd| {
                                        let _ = tx_rem.send(AsyncMsg::RemoteCmd(cmd));
                                    }) {
                                        web_remote_server = Some(srv);
                                    }
                                }
                                if let Some(ref srv) = web_remote_server {
                                    let status_text = if cfg.devmode_renew_url.is_empty() {
                                        "Ожидание ссылки с телефона...".into()
                                    } else {
                                        "Ссылка уже сохранена — продлеваем...".into()
                                    };
                                    devmode_modal_info = Some(DevModeModalInfo {
                                        local_url: srv.local_url.clone(),
                                        status_text,
                                        is_web_remote: false,
                                    });
                                    if !cfg.devmode_renew_url.is_empty() {
                                        let http_dm = http.clone();
                                        let url_dm = cfg.devmode_renew_url.clone();
                                        let tx_r = msg_tx.clone();
                                        std::thread::spawn(move || {
                                            let res = devmode::renew_session(&http_dm, &url_dm);
                                            let _ = tx_r.send(AsyncMsg::DevModeRenewed(res));
                                        });
                                    }
                                } else {
                                    sb_toast = Some(("Не удалось запустить локальный HTTP-сервер".into(), Instant::now()));
                                }
                            }
                            10 => {
                                lounge_modal_info = Some(LoungeModalInfo {
                                    formatted_code: String::new(),
                                    status_text: "Запрос ТВ-кода у YouTube...".into(),
                                });
                                let http_lg = http.clone();
                                let sid_lg = cfg.lounge_screen_id.clone();
                                let tx_lg = msg_tx.clone();
                                std::thread::spawn(move || {
                                    let res = lounge::request_pairing(&http_lg, &sid_lg, "RustTube (webOS)")
                                        .map_err(|e| e.to_string());
                                    let _ = tx_lg.send(AsyncMsg::LoungePairingReady(res));
                                });
                            }
                            11 => {
                                cfg.web_remote_enabled = !cfg.web_remote_enabled;
                                let _ = cfg.save(&cfg_path);
                                if !cfg.web_remote_enabled {
                                    web_remote_server = None;
                                    devmode_modal_info = None;
                                    sb_toast = Some(("Веб-пульт выключен".into(), Instant::now()));
                                } else {
                                    if web_remote_server.is_none() {
                                        let tx_rem = msg_tx.clone();
                                        if let Ok(srv) = devmode::LocalPairingServer::start_with_remote(move |cmd| {
                                            let _ = tx_rem.send(AsyncMsg::RemoteCmd(cmd));
                                        }) {
                                            web_remote_server = Some(srv);
                                        }
                                    }
                                    if let Some(ref srv) = web_remote_server {
                                        devmode_modal_info = Some(DevModeModalInfo {
                                            local_url: srv.local_url.clone(),
                                            status_text: "Откройте адрес на телефоне в той же Wi-Fi сети".into(),
                                            is_web_remote: true,
                                        });
                                    } else {
                                        sb_toast = Some(("Не удалось запустить веб-пульт".into(), Instant::now()));
                                    }
                                }
                            }
                            12 => {
                                cfg.abr_enabled = !cfg.abr_enabled;
                                let _ = cfg.save(&cfg_path);
                                sb_toast = Some((format!("Адаптивное качество (ABR): {}", if cfg.abr_enabled { "Вкл" } else { "Выкл" }), Instant::now()));
                            }
                            13 => {
                                cfg.ryd_enabled = !cfg.ryd_enabled;
                                let _ = cfg.save(&cfg_path);
                                sb_toast = Some((format!("Return YouTube Dislike: {}", if cfg.ryd_enabled { "Вкл" } else { "Выкл" }), Instant::now()));
                            }
                            14 => {
                                cfg.dearrow_enabled = !cfg.dearrow_enabled;
                                let _ = cfg.save(&cfg_path);
                                sb_toast = Some((format!("DeArrow: {}", if cfg.dearrow_enabled { "Вкл" } else { "Выкл" }), Instant::now()));
                            }
                            15 => {
                                cfg.preferred_codec = cfg.preferred_codec.next();
                                player.set_playback_profile(cfg.playback_profile());
                                let _ = cfg.save(&cfg_path);
                                sb_toast = Some((format!("Кодек видео: {}", cfg.preferred_codec.label_ru()), Instant::now()));
                            }
                            16 => {
                                cfg.max_video_fps = if cfg.max_video_fps <= 30 { 60 } else { 30 };
                                player.set_playback_profile(cfg.playback_profile());
                                let _ = cfg.save(&cfg_path);
                                sb_toast = Some((format!("Макс. частота кадров: {} fps", cfg.max_video_fps), Instant::now()));
                            }
                            17 => {
                                let pos = SPEEDS.iter().position(|&s| (s - cfg.default_playback_speed).abs() < 0.01).unwrap_or(3);
                                cfg.default_playback_speed = SPEEDS[(pos + 1) % SPEEDS.len()];
                                let _ = player.set_speed(cfg.default_playback_speed);
                                let _ = cfg.save(&cfg_path);
                                sb_toast = Some((format!("Скорость по умолчанию: {}x", cfg.default_playback_speed), Instant::now()));
                            }
                            18 => {
                                const SUB_LANGS: [&str; 7] = ["ru", "en", "uk", "de", "es", "fr", "ja"];
                                let pos = SUB_LANGS.iter().position(|&l| l.eq_ignore_ascii_case(&cfg.subtitles.preferred_language)).unwrap_or(0);
                                cfg.subtitles.preferred_language = SUB_LANGS[(pos + 1) % SUB_LANGS.len()].to_string();
                                let _ = cfg.save(&cfg_path);
                                sb_toast = Some((format!("Язык субтитров: {}", cfg.subtitles.preferred_language.to_uppercase()), Instant::now()));
                            }
                            _ => {}
                        }
                        continue;
                    }
                    _ => {}
                }
            }

            let counts: Vec<usize> = feed.shelves.iter().map(|s| s.items.len()).collect();
            let prev = nav.active_section;
            let chip_or_sug_count = if nav.screen == ActiveScreen::Browse(NavSection::Search) {
                search_suggestions.len().min(5)
            } else {
                feed.chips.len()
            };
            nav.handle_key(key, chip_or_sug_count, &counts, 9);
            if nav.active_section != prev && nav.active_section != NavSection::Search && nav.active_section != NavSection::Settings {
                thumb_loader.clear_pending(&mut queued_thumbs);
                feed.shelves.clear();
                feed.chips.clear();
                feed.continuation_token = None;
                shelf_continuation_inflight.clear();
                feed_loading = true;
                feed_error = None;
                spawn_browse_section(&innertube, nav.active_section, None, &msg_tx);
            }
            if let FocusZone::ShelfCard { shelf, card } = nav.focus {
                if !shelf_continuation_inflight.contains(&shelf) {
                    if let Some(s) = feed.shelves.get_mut(shelf) {
                        if card + 4 >= s.items.len() {
                            if let Some(tok) = s.continuation_token.take() {
                                shelf_continuation_inflight.insert(shelf);
                                let it = innertube.clone();
                                let tx = msg_tx.clone();
                                std::thread::spawn(move || {
                                    let res = it.browse_continuation(&tok).map_err(|e| e.to_string());
                                    let _ = tx.send(AsyncMsg::ShelfContinuationLoaded(shelf, res));
                                });
                            }
                        }
                    }
                }
                if !continuation_inflight && shelf + 2 >= feed.shelves.len() {
                    if let Some(tok) = feed.continuation_token.take() {
                        continuation_inflight = true;
                        let it = innertube.clone();
                        let tx = msg_tx.clone();
                        std::thread::spawn(move || {
                            let res = it.browse_continuation(&tok).map_err(|e| e.to_string());
                            let _ = tx.send(AsyncMsg::ContinuationLoaded(res));
                        });
                    }
                }
            }
        }

        // Long-press OK timer tick (opens card context menu after 550ms hold even without OS key-repeat)
        if let Some(t0) = select_hold_start {
            if !select_long_press_fired && t0.elapsed() >= Duration::from_millis(550) {
                if context_menu.is_none()
                    && devmode_modal_info.is_none()
                    && lounge_modal_info.is_none()
                    && device_code_prompt.is_none()
                {
                    if let Some(item) = focused_video_card(
                        &nav,
                        &feed,
                        active_channel.as_ref(),
                        active_playlist.as_ref(),
                        playlist_idx,
                        show_up_next,
                        active_watch.as_ref(),
                        &watch_queue,
                        up_next_idx,
                    ) {
                        let is_wl = store.is_watch_later(&item.video_id);
                        let is_lk = store.is_liked(&item.video_id);
                        context_menu = Some(ContextMenuState::new(item, is_wl, is_lk));
                        select_long_press_fired = true;
                        select_hold_start = None;
                        needs_redraw = true;
                    }
                }
            }
        }

        // Auto-commit storyboard scrub preview after 850ms of inactivity
        if let (Some(target), Some(last_in)) = (seek_preview_secs, seek_preview_last_input) {
            if last_in.elapsed() >= Duration::from_millis(850) {
                seek_preview_secs = None;
                seek_preview_last_input = None;
                let _ = player.seek_absolute(target); last_seek_at = Instant::now();
                needs_redraw = true;
            }
        }

        // Live SponsorBlock evaluation (AutoSkip, PromptSkip, MuteAudio + unmute restore)
        #[cfg(feature = "sponsorblock")]
        if nav.screen == ActiveScreen::Watch && player.state() == PlaybackState::Playing {
            let cur_pos = player.position_secs();
            const SB_PROMPT_AUTO_HIDE_SECS: f32 = 6.0;
            match sb_engine.evaluate(cur_pos, &cfg.sponsorblock) {
                SkipDirective::AutoSkip { target_secs, segment, .. } => {
                    if sb_muted_active {
                        let _ = player.set_muted(false);
                        sb_muted_active = false;
                    }
                    last_sb_skip_from = Some(cur_pos);
                    sb_prompt_dismissed_uuid = Some(segment.uuid.clone());
                    sb_prompt_seg = None;
                    sb_prompt_shown_at = None;
                    let _ = player.seek_absolute(target_secs); last_seek_at = Instant::now();
                    let lbl = rusttube_ui::panels::sponsor_category_label_ru(&segment.category);
                    sb_toast = Some((
                        format!("Пропущено: {} (Зелёная — отмена)", lbl),
                        Instant::now(),
                    ));
                }
                SkipDirective::PromptSkip(seg) => {
                    if sb_muted_active {
                        let _ = player.set_muted(false);
                        sb_muted_active = false;
                    }
                    if sb_prompt_dismissed_uuid.as_deref() == Some(seg.uuid.as_str()) {
                        sb_prompt_seg = None;
                        sb_prompt_shown_at = None;
                    } else {
                        let is_new = sb_prompt_seg.as_ref().map(|s| s.uuid.as_str()) != Some(seg.uuid.as_str());
                        if is_new {
                            sb_prompt_seg = Some(seg);
                            sb_prompt_shown_at = Some(Instant::now());
                        } else if let Some(shown) = sb_prompt_shown_at {
                            if shown.elapsed().as_secs_f32() >= SB_PROMPT_AUTO_HIDE_SECS {
                                sb_prompt_dismissed_uuid = Some(seg.uuid);
                                sb_prompt_seg = None;
                                sb_prompt_shown_at = None;
                            }
                        }
                    }
                }
                SkipDirective::MuteAudio(m) => {
                    if m != sb_muted_active {
                        let _ = player.set_muted(m);
                        sb_muted_active = m;
                    }
                }
                SkipDirective::None => {
                    sb_prompt_seg = None;
                    sb_prompt_shown_at = None;
                    if sb_muted_active {
                        let _ = player.set_muted(false);
                        sb_muted_active = false;
                    }
                }
            }
        }

        // Prevent LG webOS screensaver during active video playback
        let is_actively_playing = matches!(nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer)
            && player.state() == PlaybackState::Playing;
        if is_actively_playing && !screensaver_disabled {
            window.set_screensaver_enabled(false);
            screensaver_disabled = true;
        } else if !is_actively_playing && screensaver_disabled {
            window.set_screensaver_enabled(true);
            screensaver_disabled = false;
        }

        // End-of-video Loop, Shorts auto-loop & Autoplay Next countdown
        let pos_secs = player.position_secs();
        let pstate = player.state();
        if matches!(nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer)
            && pstate == PlaybackState::Playing
            && pos_secs > 5.0
            && !last_animating
            && last_progress_save.elapsed() >= Duration::from_secs(45)
        {
            save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
            last_progress_save = Instant::now();
        }
        if matches!(nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer)
            && pstate == PlaybackState::Playing
        {
            if pos_secs + 1.0 < last_watchtime_pos || pos_secs > last_watchtime_pos + 45.0 {
                last_watchtime_pos = pos_secs;
                last_watchtime_sent = Instant::now();
            }
            let interval = if !first_watchtime_sent {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(30)
            };
            if store.auth_tokens.is_some() && last_watchtime_sent.elapsed() >= interval && pos_secs > last_watchtime_pos + 1.0 {
                if let Some(ref w) = active_watch {
                    if let Some(ref url) = w.watchtime_url {
                        let it = innertube.clone();
                        let url = url.clone();
                        let vid_id = w.video_id.clone();
                        let cpn = current_cpn.clone();
                        let st = last_watchtime_pos;
                        let len = w.length_secs;
                        let rt = playback_started_at.elapsed().as_secs_f64();
                        bg_pool.submit_coalesced("watchtime", move || {
                            let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "playing", false);
                        });
                    }
                }
                last_watchtime_pos = pos_secs;
                last_watchtime_sent = Instant::now();
                first_watchtime_sent = true;
            }
        }
        if nav.screen == ActiveScreen::ShortsPlayer {
            if let Some(ref info) = active_watch {
                let near_end = !info.is_live && info.length_secs > 2.0 && pos_secs >= info.length_secs - 0.4;
                if pstate == PlaybackState::Ended || near_end {
                    let _ = player.seek_absolute(0.0);
                    let _ = player.play();
                }
            }
        } else if nav.screen == ActiveScreen::Watch {
            if let Some(ref info) = active_watch {
                // Ultra-optimized background Up-Next pre-resolve (~20s before video end, zero media bytes)
                if cfg.autoplay_next
                    && loop_mode != LoopMode::SingleVideo
                    && pstate == PlaybackState::Playing
                    && !info.is_live
                    && info.length_secs > 30.0
                    && (info.length_secs - pos_secs) <= 22.0
                    && (info.length_secs - pos_secs) > 1.0
                {
                    if let Some(next_v) = resolve_next_video(
                        &active_video_id,
                        &watch_queue,
                        watch_queue_idx,
                        loop_mode,
                        active_watch.as_ref(),
                    ) {
                        let already_ready = preloaded_watch
                            .as_ref()
                            .map(|p| p.is_fresh_for(&next_v.video_id))
                            .unwrap_or(false);
                        let already_inflight = preload_inflight_vid.as_deref() == Some(next_v.video_id.as_str());
                        if !already_ready && !already_inflight {
                            let my_gen = preload_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                            preload_inflight_vid = Some(next_v.video_id.clone());
                            thumb_loader.enqueue_video_items(std::slice::from_ref(&next_v), &mut queued_thumbs);
                            let it = innertube.clone();
                            let tx = msg_tx.clone();
                            let vid = next_v.video_id.clone();
                            let gen_arc = preload_gen.clone();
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
                    if pos_secs > 2.0 && pos_secs > last_watchtime_pos {
                        save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                        if store.auth_tokens.is_some() {
                        if let Some(ref url) = info.watchtime_url {
                            let it = innertube.clone();
                            let url = url.clone();
                            let vid_id = info.video_id.clone();
                            let cpn = current_cpn.clone();
                            let st = last_watchtime_pos;
                            let len = info.length_secs;
                            let rt = playback_started_at.elapsed().as_secs_f64();
                            bg_pool.submit_coalesced("watchtime", move || {
                                let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", true);
                            });
                        }
                        }
                        last_watchtime_pos = pos_secs;
                        last_watchtime_sent = Instant::now();
                    }
                    if loop_mode == LoopMode::SingleVideo {
                        let _ = player.seek_absolute(0.0);
                        let _ = player.play();
                    } else if cfg.autoplay_next && autoplay_dismissed_for_vid.as_deref() != Some(active_video_id.as_str()) {
                        if autoplay_started.is_none() {
                            // Resolve single canonical next video (displayed in UI AND played on OK/timer)
                            let candidate: Option<VideoItem> = {
                                let q_next = if watch_queue_idx + 1 < watch_queue.len() {
                                    watch_queue.get(watch_queue_idx + 1).cloned()
                                } else if loop_mode == LoopMode::Playlist && !watch_queue.is_empty() {
                                    watch_queue.first().cloned()
                                } else {
                                    None
                                };
                                q_next
                                    .filter(|v| v.video_id != active_video_id)
                                    .or_else(|| {
                                        active_watch
                                            .as_ref()
                                            .and_then(|w| w.related_videos.iter().find(|v| v.video_id != active_video_id).cloned())
                                    })
                            };
                            if let Some(next_v) = candidate {
                                rusttube_core::rt_info!("autoplay", "countdown started for next video_id={} title={}", next_v.video_id, next_v.title);
                                thumb_loader.enqueue_video_items(std::slice::from_ref(&next_v), &mut queued_thumbs);
                                autoplay_next_item = Some(next_v);
                                autoplay_focus_btn = 0;
                                autoplay_started = Some(Instant::now());
                            }
                        }
                        if let Some(started) = autoplay_started {
                            if started.elapsed() >= Duration::from_secs(5) {
                                autoplay_started = None;
                                autoplay_dismissed_for_vid = None;
                                autoplay_focus_btn = 0;
                                if let Some(next_item) = autoplay_next_item.take() {
                                    rusttube_core::rt_info!("autoplay", "timer expired — playing video_id={}", next_item.video_id);
                                    if let Some(pos) = watch_queue.iter().position(|v| v.video_id == next_item.video_id) {
                                        watch_queue_idx = pos;
                                    }
                                    save_current_watch_progress(&mut store, &active_video_item, &active_watch, &player);
                                    start_video_watch(
                                        &next_item, true, &mut nav, &mut active_video_id,
                                        &mut active_video_item, &mut active_watch, &mut player,
                                        &mut subtitles_data, &mut comments, &mut live_chat,
                                        &mut live_chat_token, &innertube, &msg_tx,
                                    &mut preloaded_watch, &preload_gen,
                                        #[cfg(feature = "sponsorblock")] &sb_client,
                                        #[cfg(feature = "sponsorblock")] &mut sb_segments,
                                        #[cfg(feature = "sponsorblock")] &cfg.sponsorblock,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        // Track active video changes & SmartTube-style HTTP 403/410 client rotation
        if active_video_id != last_tracked_vid {
            last_tracked_vid = active_video_id.clone();
            stream_403_retries = 0;
            failed_403_profiles.clear();
            stream_403_resume_secs = None;
            stream_403_refresh_inflight = false;
            stream_playing_since = None;
            autoplay_started = None;
            autoplay_next_item = None;
            autoplay_dismissed_for_vid = None;
            autoplay_focus_btn = 0;
        }
        let on_video_screen = matches!(nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer);
        if on_video_screen && pstate == PlaybackState::Playing {
            let since = stream_playing_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(15) {
                stream_403_retries = 0;
                failed_403_profiles.clear();
            }
        } else {
            stream_playing_since = None;
        }
        if on_video_screen
            && pstate == PlaybackState::Error
            && !stream_403_refresh_inflight
            && !active_video_id.is_empty()
            && stream_403_retries < 2
        {
            if let Some(err_str) = player.last_error() {
                if err_str.contains("403") || err_str.contains("410") {
                    if let Some(prof) = active_watch.as_ref().map(|w| w.stream_profile.clone()) {
                        if !prof.is_empty() && !failed_403_profiles.contains(&prof) {
                            failed_403_profiles.push(prof);
                        }
                    }
                    stream_403_retries += 1;
                    stream_403_refresh_inflight = true;
                    stream_403_resume_secs = Some(pos_secs);
                    let _ = player.stop();
                    let next_prof = innertube.switch_next_playback_profile();
                    innertube.clear_visitor_data();
                    rusttube_core::rt_warn!(
                        "playback",
                        "HTTP 403/410 retry #{} for video_id={} (excluded={:?}, rotating -> {})",
                        stream_403_retries,
                        active_video_id,
                        failed_403_profiles,
                        next_prof.profile_key()
                    );
                    sb_toast = Some((
                        format!("Переключение клиента YouTube ({})...", next_prof.profile_key()),
                        Instant::now(),
                    ));
                    let vid = active_video_id.clone();
                    let excl = failed_403_profiles.clone();
                    let it = innertube.clone();
                    let tx = msg_tx.clone();
                    std::thread::spawn(move || {
                        let excl_refs: Vec<&str> = excl.iter().map(|s| s.as_str()).collect();
                        let res = it.fetch_playback_excluding(&vid, &excl_refs).map_err(|e| e.to_string());
                        let _ = tx.send(AsyncMsg::PlaybackReady(vid, res));
                    });
                    needs_redraw = true;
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
        let active_sub_lines: Vec<&str> = if subtitles_enabled {
            subtitles_data
                .as_ref()
                .map(|d| d.active_lines(sub_pos_ms))
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let show_osd = !osd_force_hidden
            && (active_panel != PlayerPanel::None
                || show_up_next
                || autoplay_started.is_some()
                || pstate != PlaybackState::Playing
                || last_osd_activity.elapsed() < Duration::from_secs(5));
        let watch_show_osd = active_watch.is_some() && show_osd;
        let has_panel = active_panel != PlayerPanel::None;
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
        if cfg.anim_ui && cfg.anim_subtitles {
            ui_anim.notify_subtitle_hash(sub_hash);
        } else {
            ui_anim.sub_slide_y = 0.0;
        }
        let up_next_len = active_watch
            .as_ref()
            .map(|w| w.related_videos.len())
            .unwrap_or(0);
        #[cfg(feature = "sponsorblock")]
        let (sb_prompt_visible, sb_prompt_prog) = if !has_panel && !show_up_next && autoplay_started.is_none() {
            if sb_prompt_seg.is_some() {
                let elapsed = sb_prompt_shown_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0);
                (true, (1.0 - elapsed / 6.0).clamp(0.0, 1.0))
            } else {
                (false, 0.0)
            }
        } else {
            (false, 0.0)
        };
        #[cfg(not(feature = "sponsorblock"))]
        let (sb_prompt_visible, sb_prompt_prog) = (false, 0.0);
        ui_anim.notify_watch_ui(show_up_next, up_next_idx, up_next_len, panel_idx, sb_prompt_visible, sb_prompt_prog);
        let animating = !ui_anim.is_settled(&nav, watch_show_osd, show_up_next, has_panel);
        last_animating = animating;
        let splash_active = nav.screen == ActiveScreen::Splash;
        let buffered_secs = player.buffered_secs().max(pos_secs);
        let pos_q = (pos_secs * 4.0) as u64;
        let buf_q = (buffered_secs * 2.0) as u64;
        let has_toast = sb_toast.is_some();
        #[cfg(feature = "sponsorblock")]
        let has_prompt = sb_prompt_seg.is_some();
        #[cfg(not(feature = "sponsorblock"))]
        let has_prompt = false;
        let watch_dirty = on_video_screen
            && (watch_show_osd != last_rendered_osd
                || pstate != last_rendered_pstate
                || sub_hash != last_rendered_sub_hash
                || has_toast != last_rendered_toast
                || has_prompt != last_rendered_prompt
                || ((watch_show_osd || has_panel || autoplay_started.is_some())
                    && (pos_q != last_rendered_pos_q || buf_q != last_rendered_buf_q)));

        let fading_textures = gles.as_ref().map(|gl| gl.has_fading_textures()).unwrap_or(false);
        let is_playing = on_video_screen && pstate == PlaybackState::Playing;
        let has_active_work = animating
            || splash_active
            || fading_textures
            || feed_loading
            || has_toast
            || has_prompt
            || seek_preview_secs.is_some()
            || select_hold_start.is_some()
            || (is_playing && (watch_show_osd || has_panel || autoplay_started.is_some()));
        // Fast idle exit BEFORE allocating strings or building FrameExtra/PanelData
        if !needs_redraw && !watch_dirty && !animating && !splash_active && !fading_textures && seek_preview_secs.is_none() && select_hold_start.is_none() {
            let wait_ms = if has_active_work {
                16
            } else if is_playing && subtitles_enabled {
                subtitles_data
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
                needs_redraw = true;
            }
            continue;
        }

        let now_frame = Instant::now();
        let frame_dt = now_frame.saturating_duration_since(last_frame_time).as_secs_f32().clamp(0.001, 0.10);
        last_frame_time = now_frame;
        needs_redraw = animating || splash_active || fading_textures;
        last_rendered_pos_q = pos_q;
        last_rendered_buf_q = buf_q;
        last_rendered_sub_hash = sub_hash;
        last_rendered_osd = watch_show_osd;
        last_rendered_pstate = pstate;
        last_rendered_toast = has_toast;
        last_rendered_prompt = has_prompt;
        ui_anim.step_with_config(frame_dt, &nav, watch_show_osd, show_up_next, has_panel, &cfg);

        let status_msg: Option<String> = match pstate {
            PlaybackState::Error => Some(
                player
                    .last_error()
                    .unwrap_or_else(|| "Ошибка воспроизведения потока".into()),
            ),
            _ => None,
        };
        let q_label = if cfg.max_video_height == 0 {
            "Авто".to_string()
        } else {
            format!("{}p", cfg.max_video_height)
        };
        #[cfg(feature = "sponsorblock")]
        let sb_prompt_txt = sb_prompt_seg.as_ref().map(|s| s.category.clone());
        #[cfg(not(feature = "sponsorblock"))]
        let sb_prompt_txt: Option<String> = None;

        if last_decipher_gc_check.elapsed() >= Duration::from_secs(30) {
            last_decipher_gc_check = Instant::now();
            let _ = innertube.evict_idle_decipherer();
        }

        // 2. ABR evaluation (once per second during active Watch playback)
        if nav.screen == ActiveScreen::Watch
            && cfg.abr_enabled
            && !audio_only
            && pstate == PlaybackState::Playing
            && playback_started_at.elapsed() >= Duration::from_secs(5)
            && last_seek_at.elapsed() >= Duration::from_secs(5)
            && player.since_last_seek() >= Duration::from_secs(5)
            && last_abr_tick.elapsed() >= Duration::from_secs(1)
        {
            let dt_abr = last_abr_tick.elapsed().as_secs_f64();
            last_abr_tick = Instant::now();
            if let Some(ref info) = active_watch {
                if !info.is_live {
                    let (stalls, kbps) = player.abr_metrics();
                    let cur_br_kbps = info
                        .video_streams
                        .iter()
                        .filter(|vs| vs.height <= abr_ctrl.current_height)
                        .max_by_key(|vs| vs.height)
                        .map(|vs| (vs.bitrate / 1000) as u32)
                        .unwrap_or(0);
                    let elapsed_play = playback_started_at.elapsed().as_secs_f64();
                    match abr_ctrl.evaluate(elapsed_play, dt_abr, stalls, kbps, cur_br_kbps) {
                        AbrDecision::StepDown(new_h) => {
                            let pos = player.position_secs();
                            let start = if pos > 1.0 { pos } else { 0.0 };
                            let _ = player.open_playback_at(info.clone(), new_h, Some(active_audio_idx), start);
                            last_seek_at = Instant::now();
                            sb_toast = Some((format!("Автокачество: понижено до {}p (слабая сеть)", new_h), Instant::now()));
                        }
                        AbrDecision::StepUp(new_h) => {
                            let pos = player.position_secs();
                            let start = if pos > 1.0 { pos } else { 0.0 };
                            let _ = player.open_playback_at(info.clone(), new_h, Some(active_audio_idx), start);
                            last_seek_at = Instant::now();
                            sb_toast = Some((format!("Автокачество: повышено до {}p", new_h), Instant::now()));
                        }
                        AbrDecision::Hold => {}
                    }
                }
            }
        }

        // 3. Rewritten Storyboard seek preview: scrub target, trimmed sheet crop, replace_image, backoff & adjacent prefetch
        if nav.screen == ActiveScreen::Watch && (seek_preview_secs.is_some() || matches!(nav.focus, FocusZone::PlayerSeekbar)) {
            if let Some(ref info) = active_watch {
                if !info.is_live {
                    if let Some(ref sb_spec) = info.storyboard {
                        let target_secs = seek_preview_secs.unwrap_or(pos_secs);
                        if let Some(frame) = sb_spec.frame_at(target_secs, info.length_secs) {
                            let key_tuple = (frame.sheet_url.clone(), frame.col, frame.row);
                            if let Some(sheet) = storyboard_sheets.get(&frame.sheet_url) {
                                if last_storyboard_key.as_ref() != Some(&key_tuple) {
                                    let fw = frame.frame_width.max(1);
                                    let fh = frame.frame_height.max(1);
                                    let sx = frame.col.saturating_mul(fw);
                                    let sy = frame.row.saturating_mul(fh);
                                    let cw = fw.min(sheet.width.saturating_sub(sx));
                                    let ch = fh.min(sheet.height.saturating_sub(sy));
                                    if cw > 0 && ch > 0 {
                                        if let Some(cropped) = rusttube_core::jpeg::crop_rgba(sheet, sx, sy, cw, ch) {
                                            if let Some(ref mut gl) = gles {
                                                let _ = gl.replace_image("__storyboard_preview", &cropped);
                                            }
                                            last_storyboard_key = Some(key_tuple);
                                            storyboard_preview_ready = true;
                                            needs_redraw = true;
                                        }
                                    }
                                }
                                // Prefetch adjacent sheets (+1, -1) for seamless continuous scrubbing
                                for delta in [1i32, -1i32] {
                                    if let Some(adj_url) = sb_spec.adjacent_sheet_url(frame.sheet_idx, delta) {
                                        let in_backoff = storyboard_failed
                                            .get(&adj_url)
                                            .map(|t| t.elapsed() < Duration::from_secs(30))
                                            .unwrap_or(false);
                                        if !storyboard_sheets.contains_key(&adj_url)
                                            && !storyboard_inflight.contains(&adj_url)
                                            && !in_backoff
                                        {
                                            storyboard_inflight.insert(adj_url.clone());
                                            let http_sb = http.clone();
                                            let tx_sb = msg_tx.clone();
                                            let sb_key = format!("sb:{}", adj_url);
                                            bg_pool.submit_coalesced(&sb_key, move || {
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
                                let in_backoff = storyboard_failed
                                    .get(&frame.sheet_url)
                                    .map(|t| t.elapsed() < Duration::from_secs(30))
                                    .unwrap_or(false);
                                if !storyboard_inflight.contains(&frame.sheet_url) && !in_backoff {
                                    storyboard_inflight.insert(frame.sheet_url.clone());
                                    let http_sb = http.clone();
                                    let url_sb = frame.sheet_url.clone();
                                    let tx_sb = msg_tx.clone();
                                    let sb_key = format!("sb:{}", url_sb);
                                    bg_pool.submit_coalesced(&sb_key, move || {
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

        let watch_state = active_watch.as_ref().map(|info| WatchOverlayState {
            info,
            position_secs: pos_secs,
            buffered_secs,
            is_paused: pstate == PlaybackState::Paused,
            speed: player.speed,
            subtitles_enabled,
            sponsorblock_enabled: cfg.sponsorblock.enabled,
            quality_label: &q_label,
            status_message: status_msg.as_deref(),
            active_subtitle_lines: &active_sub_lines,
            #[cfg(feature = "sponsorblock")]
            sponsor_segments: if cfg.sponsorblock.enabled && cfg.sponsorblock.show_seekbar_markers { &sb_segments } else { &[] },
            #[cfg(not(feature = "sponsorblock"))]
            sponsor_segments: &[],
            sponsor_toast: sb_toast.as_ref().map(|(s, _)| s.as_str()),
            sponsor_prompt: sb_prompt_txt.as_deref(),
            show_osd,
            seek_preview_secs,
        });

        let autoplay_cd = autoplay_started.map(|t| 5u8.saturating_sub(t.elapsed().as_secs() as u8));
        let autoplay_prog = autoplay_started
            .map(|t| (t.elapsed().as_secs_f32() / 5.0).clamp(0.0, 1.0))
            .unwrap_or(0.0);
        let is_liked = store.is_liked(&active_video_id);
        let is_wl = store.is_watch_later(&active_video_id);
        let is_sub = active_watch
            .as_ref()
            .and_then(|w| w.channel_id.as_deref())
            .map(|cid| store.is_subscribed(cid))
            .unwrap_or(false);
        let is_ch_sub = active_channel
            .as_ref()
            .map(|c| c.is_subscribed || store.is_subscribed(&c.channel_id))
            .unwrap_or(false);
        let shorts_liked = shorts_items
            .get(shorts_idx)
            .map(|s| store.is_liked(&s.video_id))
            .unwrap_or(false);


        let panel_data = PanelData {
            panel: active_panel,
            selected_idx: panel_idx,
            speed: player.speed,
            loop_mode,
            active_caption_idx,
            active_quality_height: cfg.max_video_height,
            active_audio_idx,
            subtitles_enabled,
            audio_quality_idx,
            comments: &comments,
            live_chat: &live_chat,
            show_up_next,
            up_next_idx,
            autoplay_countdown: autoplay_cd,
            backend_name: player.backend_name(),
            buffered_secs,
            is_liked,
            is_disliked,
            is_watch_later: is_wl,
            is_subscribed: is_sub,
            position_secs: pos_secs,
            audio_only,
            ryd_dislikes_text: ryd_dislikes_text.as_deref(),
            autoplay_next_video: autoplay_next_item.as_ref(),
            autoplay_focus_btn,
            autoplay_progress: autoplay_prog,
            abr_kbps: player.abr_metrics().1,
        };

        let extra = FrameExtra {
            feed_loading,
            feed_error: feed_error.as_deref(),
            device_code: device_code_prompt.as_ref(),
            account_name: store
                .auth_tokens
                .as_ref()
                .and_then(|t| t.account_name.as_deref())
                .or_else(|| store.auth_tokens.as_ref().map(|_| "Аккаунт Google")),
            active_account_idx: store.active_account_idx,
            accounts: &store.accounts,
            toast_message: sb_toast.as_ref().map(|(s, _)| s.as_str()),
            backend_name: player.backend_name(),
            panel_data: Some(panel_data),
            channel: active_channel.as_ref(),
            channel_tab,
            is_channel_subscribed: if nav.screen == ActiveScreen::Watch { is_sub } else { is_ch_sub },
            playlist: active_playlist.as_ref(),
            playlist_idx,
            playlist_action_focus,
            shorts_items: &shorts_items,
            shorts_idx,
            shorts_liked,
            search_suggestions: &search_suggestions,
            search_filter,
            anim: Some(&ui_anim),
            devmode_modal: devmode_modal_info.as_ref(),
            lounge_modal: lounge_modal_info.as_ref(),
            storyboard_preview_key: if storyboard_preview_ready { Some("__storyboard_preview") } else { None },
            ryd_dislikes_text: ryd_dislikes_text.as_deref(),
            audio_only,
            context_menu: context_menu.as_ref(),
        };

        build_frame(&mut dl, &nav, &cfg, &feed, &search_query, watch_state.as_ref(), &extra);
        let bg = match nav.screen {
            ActiveScreen::Splash => BG_SPLASH,
            ActiveScreen::Watch | ActiveScreen::ShortsPlayer => BG_TRANSPARENT,
            _ => BG_CANVAS,
        };
        if let Some(ref mut gl) = gles {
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

fn advance_queue(queue: &[VideoItem], idx: &mut usize, loop_mode: LoopMode) -> Option<VideoItem> {
    if queue.is_empty() {
        return None;
    }
    if *idx + 1 < queue.len() {
        *idx += 1;
        return queue.get(*idx).cloned();
    }
    if loop_mode == LoopMode::Playlist {
        *idx = 0;
        return queue.first().cloned();
    }
    None
}

fn focused_video_card(
    nav: &NavigationState,
    feed: &FeedPage,
    channel: Option<&ChannelPage>,
    playlist: Option<&Playlist>,
    playlist_idx: usize,
    show_up_next: bool,
    active_watch: Option<&PlaybackInfo>,
    watch_queue: &[VideoItem],
    up_next_idx: usize,
) -> Option<VideoItem> {
    match nav.screen {
        ActiveScreen::Browse(_) => match nav.focus {
            FocusZone::ShelfCard { shelf, card } => {
                feed.shelves.get(shelf).and_then(|s| s.items.get(card)).cloned()
            }
            FocusZone::SearchResult { index } => {
                feed.shelves.first().and_then(|s| s.items.get(index)).cloned()
            }
            _ => None,
        },
        ActiveScreen::Channel => match nav.focus {
            FocusZone::ShelfCard { shelf, card } => {
                channel.and_then(|c| c.shelves.get(shelf)).and_then(|s| s.items.get(card)).cloned()
            }
            _ => None,
        },
        ActiveScreen::PlaylistMix => playlist.and_then(|p| p.items.get(playlist_idx)).cloned(),
        ActiveScreen::Watch if show_up_next => active_watch
            .and_then(|w| w.related_videos.get(up_next_idx).cloned())
            .or_else(|| watch_queue.get(up_next_idx).cloned()),
        _ => None,
    }
}
