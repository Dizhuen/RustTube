use crate::*;

pub(crate) fn save_current_watch_progress(
    store: &mut UserStore,
    item: &Option<VideoItem>,
    watch: &Option<PlaybackInfo>,
    player: &PlayerController,
) {
    if let Some(v) = item {
        let dur = watch.as_ref().map(|w| w.length_secs).unwrap_or(0.0);
        store.record_watch(v.clone(), player.position_secs(), dur);
    }
}

pub(crate) fn prepend_local_library_shelves(store: &UserStore, feed: &mut FeedPage) {
    let mut local = Vec::new();
    if !store.history.is_empty() {
        local.push(Shelf {
            id: "local_history".into(),
            title: "История просмотра".into(),
            subtitle: None,
            items: store.history.iter().map(|h| h.video.clone()).collect(),
            continuation_token: None,
        });
    }
    if !store.watch_later.is_empty() {
        local.push(Shelf {
            id: "local_watch_later".into(),
            title: "Смотреть позже".into(),
            subtitle: None,
            items: store.watch_later.clone(),
            continuation_token: None,
        });
    }
    if !store.liked_videos.is_empty() {
        local.push(Shelf {
            id: "local_liked".into(),
            title: "Понравившиеся видео".into(),
            subtitle: None,
            items: store.liked_videos.clone(),
            continuation_token: None,
        });
    }
    local.append(&mut feed.shelves);
    feed.shelves = local;
}


pub(crate) const PRELOAD_TTL_SECS: u64 = 300;

pub(crate) struct PreloadedWatch {
    pub video_id: String,
    pub info: PlaybackInfo,
    pub fetched_at: Instant,
}

impl PreloadedWatch {
    pub fn is_fresh_for(&self, video_id: &str) -> bool {
        self.video_id == video_id
            && self.fetched_at.elapsed() < Duration::from_secs(PRELOAD_TTL_SECS)
    }
}

pub(crate) fn resolve_next_video(
    active_video_id: &str,
    watch_queue: &[VideoItem],
    watch_queue_idx: usize,
    loop_mode: LoopMode,
    active_watch: Option<&PlaybackInfo>,
) -> Option<VideoItem> {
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
            active_watch.and_then(|w| {
                w.related_videos
                    .iter()
                    .find(|v| v.video_id != active_video_id)
                    .cloned()
            })
        })
}

pub(crate) fn apply_progress_to_items(store: &UserStore, items: &mut [VideoItem]) {
    for item in items {
        let p = store.watched_progress(&item.video_id);
        if p > 0.0 {
            item.watched_progress = item.watched_progress.max(p);
            continue;
        }
        let pos = store.resume_position(&item.video_id);
        if pos > 5.0 {
            let duration = item
                .duration_secs
                .or_else(|| {
                    store
                        .history
                        .iter()
                        .find(|h| h.video.video_id == item.video_id)
                        .and_then(|h| h.video.duration_secs)
                })
                .map(|d| d as f64)
                .unwrap_or(0.0);
            if duration > 0.0 {
                let est = (pos / duration).clamp(0.02, 1.0) as f32;
                item.watched_progress = item.watched_progress.max(est);
            }
        }
    }
}

pub(crate) fn filter_hidden_items(store: &UserStore, items: &mut Vec<VideoItem>) {
    if !store.hidden_video_ids.is_empty() {
        items.retain(|v| !store.is_hidden(&v.video_id));
    }
}

pub(crate) fn filter_hidden_feed(store: &UserStore, feed: &mut FeedPage) {
    if !store.hidden_video_ids.is_empty() {
        for shelf in &mut feed.shelves {
            shelf.items.retain(|v| !store.is_hidden(&v.video_id));
        }
    }
}

pub(crate) fn apply_watched_progress(store: &UserStore, feed: &mut FeedPage) {
    for shelf in &mut feed.shelves {
        apply_progress_to_items(store, &mut shelf.items);
    }
}

pub(crate) fn panel_row_count(panel: PlayerPanel, info: Option<&PlaybackInfo>, comments_len: usize, live_chat_len: usize) -> usize {
    match panel {
        PlayerPanel::Quality => QUALITIES.len(),
        PlayerPanel::Speed => SPEEDS.len(),
        PlayerPanel::Captions => 1 + info.map(|i| i.captions.len().min(6)).unwrap_or(0) + 6,
        PlayerPanel::AudioTrack => info.map(|i| rusttube_player::selector::compatible_audio_indices(i).len().clamp(1, 10)).unwrap_or(1),
        PlayerPanel::Chapters => info.map(|i| i.chapters.len().max(1)).unwrap_or(1),
        PlayerPanel::Comments => comments_len.max(1),
        PlayerPanel::LiveChat => live_chat_len.saturating_sub(10).max(1),
        PlayerPanel::SponsorBlock => 3 + SB_CATS.len(),
        PlayerPanel::Description => info
            .map(|i| rusttube_ui::panels::description_scroll_rows(&i.description))
            .unwrap_or(1),
        PlayerPanel::Settings => 10,
        PlayerPanel::AudioQuality => 3,
        PlayerPanel::Loop => 2,
        _ => 1,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_panel_selection(
    active_panel: &mut PlayerPanel,
    idx: usize,
    cfg: &mut AppConfig,
    cfg_path: &PathBuf,
    info: Option<&PlaybackInfo>,
    player: &mut PlayerController,
    http: &Arc<dyn HttpClient>,
    tx: &mpsc::Sender<AsyncMsg>,
    vid: &str,
    subtitles_enabled: &mut bool,
    active_caption_idx: &mut Option<usize>,
    active_audio_idx: &mut usize,
    audio_quality_idx: &mut usize,
    loop_mode: &mut LoopMode,
    toast: &mut Option<(String, Instant)>,
) {
    match *active_panel {
        PlayerPanel::Quality => {
            if let Some(&h) = QUALITIES.get(idx) {
                cfg.max_video_height = h;
                let _ = cfg.save(cfg_path);
                if let Some(pb) = info {
                    let pos = player.position_secs();
                    let start = if pos > 1.0 { pos } else { 0.0 };
                    let _ = player.open_playback_at(pb.clone(), h, Some(*active_audio_idx), start);
                }
                let lbl = if h == 0 { "Авто".into() } else { format!("{}p", h) };
                *toast = Some((format!("Качество: {}", lbl), Instant::now()));
            }
        }
        PlayerPanel::Speed => {
            if let Some(&sp) = SPEEDS.get(idx) {
                let _ = player.set_speed(sp);
                cfg.default_playback_speed = sp;
                let _ = cfg.save(cfg_path);
                *toast = Some((format!("Скорость: {}x", sp), Instant::now()));
            }
        }
        PlayerPanel::Captions => {
            let track_n = info.map(|i| i.captions.len().min(6)).unwrap_or(0);
            if idx == 0 {
                *subtitles_enabled = false;
                *active_caption_idx = None;
                cfg.subtitles.enabled_by_default = false;
                let _ = cfg.save(cfg_path);
                *toast = Some(("Субтитры выключены".into(), Instant::now()));
            } else if idx <= track_n {
                if let Some(track) = info.and_then(|i| i.captions.get(idx - 1)) {
                    *subtitles_enabled = true;
                    *active_caption_idx = Some(idx - 1);
                    cfg.subtitles.enabled_by_default = true;
                    cfg.subtitles.preferred_language = track.language_code.clone();
                    let _ = cfg.save(cfg_path);
                    spawn_fetch_subtitles(http, track, &track.language_code, vid, tx);
                    *toast = Some((format!("Субтитры: {}", track.name), Instant::now()));
                }
            } else {
                match idx - track_n - 1 {
                    0 => cfg.subtitles.cycle_font_scale(),
                    1 => cfg.subtitles.text_color = (cfg.subtitles.text_color + 1) % 4,
                    2 => cfg.subtitles.cycle_text_opacity(),
                    3 => cfg.subtitles.bg_color = (cfg.subtitles.bg_color + 1) % 3,
                    4 => cfg.subtitles.cycle_bg_opacity(),
                    5 => cfg.subtitles.edge_style = (cfg.subtitles.edge_style + 1) % 3,
                    _ => {}
                }
                let _ = cfg.save(cfg_path);
            }
        }
        PlayerPanel::AudioTrack => {
            if let Some(pb) = info {
                let compat = rusttube_player::selector::compatible_audio_indices(pb);
                let real_idx = compat.get(idx).copied().unwrap_or(0);
                *active_audio_idx = real_idx;
                let pos = player.position_secs();
                let start = if pos > 1.0 { pos } else { 0.0 };
                let _ = player.open_playback_at(pb.clone(), cfg.max_video_height, Some(real_idx), start);
                let lang = pb
                    .audio_streams
                    .get(real_idx)
                    .and_then(|a| a.language.as_deref())
                    .unwrap_or("оригинал");
                *toast = Some((format!("Аудиодорожка #{}: {}", idx + 1, lang), Instant::now()));
            }
        }
        PlayerPanel::Chapters => {
            if let Some(ch) = info.and_then(|i| i.chapters.get(idx)) {
                let _ = player.seek_absolute(ch.start_secs);
                *toast = Some((format!("Глава: {}", ch.title), Instant::now()));
            }
        }
        PlayerPanel::SponsorBlock => {
            if idx == 0 {
                cfg.sponsorblock.enabled = !cfg.sponsorblock.enabled;
                let st = if cfg.sponsorblock.enabled { "Вкл" } else { "Выкл" };
                rusttube_core::rt_info!("sponsorblock", "toggle enabled={}", cfg.sponsorblock.enabled);
                *toast = Some((format!("SponsorBlock: {}", st), Instant::now()));
                let _ = cfg.save(cfg_path);
            } else if idx == 1 {
                cfg.sponsorblock.show_seekbar_markers = !cfg.sponsorblock.show_seekbar_markers;
                let st = if cfg.sponsorblock.show_seekbar_markers { "Вкл" } else { "Выкл" };
                *toast = Some((format!("Маркеры SponsorBlock: {}", st), Instant::now()));
                let _ = cfg.save(cfg_path);
            } else if idx == 2 {
                cfg.sponsorblock.show_skip_toast = !cfg.sponsorblock.show_skip_toast;
                let st = if cfg.sponsorblock.show_skip_toast { "Вкл" } else { "Выкл" };
                *toast = Some((format!("Уведомления SponsorBlock: {}", st), Instant::now()));
                let _ = cfg.save(cfg_path);
            } else if let Some(&(cat, label, _)) = SB_CATS.get(idx - 3) {
                let cur = cfg.sponsorblock.categories.get(cat).copied().unwrap_or(SponsorAction::Off);
                let next = cur.next();
                cfg.sponsorblock.categories.insert(cat.to_string(), next);
                rusttube_core::rt_info!("sponsorblock", "category {} -> {}", cat, next.as_str());
                *toast = Some((format!("SponsorBlock: {} — {}", label, next.label_ru()), Instant::now()));
                let _ = cfg.save(cfg_path);
            }
        }
        PlayerPanel::Settings => {}
        PlayerPanel::AudioQuality => {
            *audio_quality_idx = idx.min(2);
            if let Some(pb) = info {
                let compat = rusttube_player::selector::compatible_audio_indices(pb);
                if !compat.is_empty() {
                    let chosen = if *audio_quality_idx == 2 {
                        compat
                            .iter()
                            .copied()
                            .min_by_key(|&i| pb.audio_streams[i].bitrate)
                    } else {
                        compat
                            .iter()
                            .copied()
                            .max_by_key(|&i| pb.audio_streams[i].bitrate)
                    };
                    if let Some(target_idx) = chosen {
                        if target_idx != *active_audio_idx {
                            *active_audio_idx = target_idx;
                            let pos = player.position_secs();
                            let start = if pos > 1.0 { pos } else { 0.0 };
                            let _ = player.open_playback_at(
                                pb.clone(),
                                cfg.max_video_height,
                                Some(*active_audio_idx),
                                start,
                            );
                        }
                    }
                }
            }
            let mode_label = match *audio_quality_idx {
                0 => "Авто",
                1 => "Высокое",
                _ => "Стандартное",
            };
            *toast = Some((format!("Качество звука: {}", mode_label), Instant::now()));
            *active_panel = PlayerPanel::Settings;
        }
        PlayerPanel::Loop => {
            *loop_mode = if idx == 0 {
                LoopMode::Off
            } else {
                LoopMode::SingleVideo
            };
            *toast = Some((format!("Режим повтора: {}", loop_mode.label_ru()), Instant::now()));
            *active_panel = PlayerPanel::Settings;
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn start_video_watch(
    item: &VideoItem,
    push_watch_screen: bool,
    nav: &mut NavigationState,
    active_video_id: &mut String,
    active_video_item: &mut Option<VideoItem>,
    active_watch: &mut Option<PlaybackInfo>,
    player: &mut PlayerController,
    subtitles_data: &mut Option<SubtitleTrackData>,
    comments: &mut Vec<CommentItem>,
    live_chat: &mut Vec<LiveChatMessage>,
    live_chat_token: &mut Option<String>,
    innertube: &Arc<InnerTubeClient>,
    msg_tx: &mpsc::Sender<AsyncMsg>,
    preloaded: &mut Option<PreloadedWatch>,
    preload_gen: &Arc<std::sync::atomic::AtomicU32>,
    #[cfg(feature = "sponsorblock")] sb_client: &Arc<SponsorBlockClient>,
    #[cfg(feature = "sponsorblock")] sb_segments: &mut Vec<SponsorSegment>,
    #[cfg(feature = "sponsorblock")] sb_cfg: &rusttube_core::config::SponsorBlockConfig,
) {
    let _ = player.stop();
    rusttube_core::rt_info!("watch", "start_video_watch video_id={} title={}", item.video_id, item.title);
    *active_video_id = item.video_id.clone();
    *active_video_item = Some(item.clone());
    *subtitles_data = None;
    comments.clear();
    live_chat.clear();
    *live_chat_token = None;
    #[cfg(feature = "sponsorblock")]
    sb_segments.clear();

    *active_watch = Some(PlaybackInfo {
        video_id: item.video_id.clone(),
        title: item.title.clone(),
        channel_name: item.channel_name.clone(),
        channel_id: item.channel_id.clone(),
        channel_avatar_url: item.channel_avatar_url.clone(),
        description: String::new(),
        length_secs: item.duration_secs.unwrap_or(0) as f64,
        view_count: None,
        like_count_text: None,
        publish_date: None,
        is_live: item.is_live,
        live_info: None,
        video_streams: vec![],
        audio_streams: vec![],
        captions: vec![],
        chapters: vec![],
        related_videos: vec![],
        mix_playlist_id: item.playlist_id.clone(),
        comments_continuation: None,
        stream_user_agent: String::new(),
        stream_profile: String::new(),
        playback_url: None,
        watchtime_url: None,
        tracking_cpn: String::new(), storyboard: None,
            is_liked: None,
            is_disliked: None,
            is_subscribed: None,
    });
    if push_watch_screen && nav.screen != ActiveScreen::Watch {
        nav.push_screen(ActiveScreen::Watch);
    }

    let preloaded_hit = match preloaded.take() {
        Some(pw) if pw.is_fresh_for(&item.video_id) => Some(pw.info),
        _ => None,
    };
    preload_gen.fetch_add(1, std::sync::atomic::Ordering::AcqRel);

    let vid = item.video_id.clone();
    if let Some(info) = preloaded_hit {
        rusttube_core::rt_info!("watch", "preload HIT video_id={} (0ms handoff)", vid);
        let _ = msg_tx.send(AsyncMsg::PlaybackReady(vid, Ok(info)));
    } else {
        let it = innertube.clone();
        let tx = msg_tx.clone();
        std::thread::spawn(move || {
            let res = it.fetch_playback(&vid).map_err(|e| e.to_string());
            let _ = tx.send(AsyncMsg::PlaybackReady(vid, res));
        });
    }

    #[cfg(feature = "sponsorblock")]
    {
        let vid_sb = item.video_id.clone();
        let sbc = sb_client.clone();
        let cfg_sb = sb_cfg.clone();
        let tx_sb = msg_tx.clone();
        std::thread::spawn(move || {
            if let Ok(segs) = sbc.fetch_segments(&vid_sb, &cfg_sb) {
                let _ = tx_sb.send(AsyncMsg::SponsorSegments(vid_sb, segs));
            }
        });
    }
}

pub(crate) fn spawn_browse_section(
    innertube: &Arc<InnerTubeClient>,
    section: NavSection,
    params: Option<String>,
    tx: &mpsc::Sender<AsyncMsg>,
) {
    let it = innertube.clone();
    let tx = tx.clone();
    std::thread::spawn(move || {
        let res = it.browse_section(section, params.as_deref()).map_err(|e| e.to_string());
        let _ = tx.send(AsyncMsg::FeedLoaded(section, res));
    });
}

pub(crate) fn spawn_search(
    innertube: &Arc<InnerTubeClient>,
    query: String,
    filter: SearchFilter,
    tx: &mpsc::Sender<AsyncMsg>,
) {
    let it = innertube.clone();
    let tx = tx.clone();
    std::thread::spawn(move || {
        let res = it.search_filtered(&query, filter).map_err(|e| e.to_string());
        let _ = tx.send(AsyncMsg::FeedLoaded(NavSection::Search, res));
    });
}

pub(crate) fn spawn_suggestions(
    bg_pool: &BgTaskPool,
    innertube: &Arc<InnerTubeClient>,
    query: String,
    tx: &mpsc::Sender<AsyncMsg>,
) {
    let it = innertube.clone();
    let tx = tx.clone();
    bg_pool.submit_coalesced("search_suggestions", move || {
        let sugs = it.fetch_search_suggestions(&query);
        let _ = tx.send(AsyncMsg::SearchSuggestions(query, sugs));
    });
}

pub(crate) fn spawn_rate(innertube: &Arc<InnerTubeClient>, video_id: String, action: &'static str) {
    let it = innertube.clone();
    std::thread::spawn(move || {
        let _ = it.rate_video(&video_id, action);
    });
}

pub(crate) fn spawn_fetch_subtitles(
    http: &Arc<dyn HttpClient>,
    track: &rusttube_core::models::CaptionTrack,
    preferred_lang: &str,
    vid: &str,
    tx: &mpsc::Sender<AsyncMsg>,
) {
    let url = timedtext_json3_url(track, Some(preferred_lang));
    let lang = track.language_code.clone();
    let http_c = http.clone();
    let tx_c = tx.clone();
    let vid_c = vid.to_string();
    std::thread::spawn(move || {
        if let Ok(r) = http_c.execute(&HttpRequest::get(url)) {
            if let Ok(txt) = r.text() {
                if let Ok(parsed) = SubtitleTrackData::parse_json3(lang, &txt) {
                    let _ = tx_c.send(AsyncMsg::SubtitlesLoaded(vid_c, parsed));
                }
            }
        }
    });
}

pub(crate) fn pick_subtitle_track<'a>(
    info: &'a PlaybackInfo,
    preferred: &str,
) -> Option<(usize, &'a rusttube_core::models::CaptionTrack)> {
    info.captions
        .iter()
        .enumerate()
        .find(|(_, c)| c.language_code.eq_ignore_ascii_case(preferred) && !c.is_auto_generated)
        .or_else(|| info.captions.iter().enumerate().find(|(_, c)| c.language_code.eq_ignore_ascii_case(preferred)))
        .or_else(|| info.captions.iter().enumerate().find(|(_, c)| c.language_code.starts_with("en")))
        .or_else(|| info.captions.iter().enumerate().next())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_keyboard_select(
    nav: &mut NavigationState,
    query: &mut String,
    filter: SearchFilter,
    row: usize,
    col: usize,
    store: &mut UserStore,
    innertube: &Arc<InnerTubeClient>,
    bg_pool: &BgTaskPool,
    tx: &mpsc::Sender<AsyncMsg>,
) {
    if row == rusttube_ui::navigation::SEARCH_KB_ACTION_ROW {
        match col {
            0 => query.push(' '),
            1 => query.clear(),
            2 => {
                if !query.trim().is_empty() {
                    store.record_search(query);
                    spawn_search(innertube, query.trim().to_string(), filter, tx);
                }
            }
            _ => {}
        }
        if !query.trim().is_empty() {
            spawn_suggestions(bg_pool, innertube, query.clone(), tx);
        }
        return;
    }
    let rows = rusttube_ui::navigation::search_key_rows(nav.search_layout, nav.search_cyrillic);
    let key = match rows.get(row).and_then(|r| r.get(col)) {
        Some(&k) => k,
        None => return,
    };
    match key {
        "BS" => { query.pop(); }
        "RU" => { nav.search_cyrillic = true; nav.search_layout = 0; }
        "EN" => { nav.search_cyrillic = false; nav.search_layout = 1; }
        "123" => { nav.search_layout = 2; }
        "OK" => {
            if !query.trim().is_empty() {
                store.record_search(query);
                spawn_search(innertube, query.trim().to_string(), filter, tx);
            }
        }
        ch => query.push_str(&ch.to_lowercase()),
    }
    if !query.trim().is_empty() {
        spawn_suggestions(bg_pool, innertube, query.clone(), tx);
    }
}

fn optimize_thumb_url(url: &str) -> String {
    if url.contains("i.ytimg.com/vi") {
        for big in ["maxresdefault.jpg", "sddefault.jpg", "hq720.jpg", "hqdefault.jpg"] {
            if url.contains(big) {
                return url.replace(big, "mqdefault.jpg");
            }
        }
    }
    url.to_string()
}

fn round_image_corners(img: &mut RgbaImage, radius: f32) {
    let w = img.width as usize;
    let h = img.height as usize;
    let r = radius.min(w as f32 * 0.5).min(h as f32 * 0.5);
    let ri = r.ceil() as usize;
    if ri == 0 || img.data.len() < w * h * 4 { return; }
    for y in 0..ri {
        for x in 0..ri {
            let dx = r - (x as f32 + 0.5);
            let dy = r - (y as f32 + 0.5);
            let d = (dx * dx + dy * dy).sqrt() - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov < 0.999 {
                let coords = [
                    (x, y),
                    (w - 1 - x, y),
                    (x, h - 1 - y),
                    (w - 1 - x, h - 1 - y),
                ];
                for (px, py) in coords {
                    let idx = (py * w + px) * 4 + 3;
                    img.data[idx] = ((img.data[idx] as f32) * cov).round() as u8;
                }
            }
        }
    }
}

struct ThumbJob {
    key: String,
    url: String,
    max_w: u32,
    max_h: u32,
    corner_radius: Option<f32>,
}

/// Persistent 2-worker thumbnail & avatar decoder pool (Invariant #3: max 2 decoder workers).
/// Eliminates per-batch OS thread spawning and supports priority ordering & pending cancellation.
pub(crate) struct ThumbnailLoader {
    state: Arc<(std::sync::Mutex<std::collections::VecDeque<ThumbJob>>, std::sync::Condvar)>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

impl ThumbnailLoader {
    pub(crate) fn new(
        http: Arc<dyn HttpClient>,
        tx: mpsc::Sender<(String, RgbaImage, bool)>,
        cache_dir: PathBuf,
    ) -> Self {
        let state = Arc::new((
            std::sync::Mutex::new(std::collections::VecDeque::<ThumbJob>::new()),
            std::sync::Condvar::new(),
        ));
        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let disk_cache: Arc<std::sync::Mutex<Option<rusttube_core::cache::DiskLruCache>>> =
            Arc::new(std::sync::Mutex::new(None));
        let cache_dir_shared = Arc::new(cache_dir);
        let mut workers = Vec::with_capacity(2);
        for _ in 0..2 {
            let st = state.clone();
            let sd = shutdown.clone();
            let http_c = http.clone();
            let tx_c = tx.clone();
            let dc = disk_cache.clone();
            let cdir = cache_dir_shared.clone();
            workers.push(std::thread::spawn(move || loop {
                let job = {
                    let mut q = match st.0.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    while q.is_empty() && !sd.load(std::sync::atomic::Ordering::Relaxed) {
                        q = match st.1.wait(q) {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                    }
                    if sd.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    q.pop_front()
                };
                if let Some(j) = job {
                    // Lazy background-thread open of 24 MB disk LRU cache (zero UI-thread I/O)
                    let cached_bytes = if let Ok(mut guard) = dc.lock() {
                        if guard.is_none() {
                            *guard = Some(rusttube_core::cache::DiskLruCache::open(
                                (*cdir).clone(),
                                24 * 1024 * 1024,
                            ));
                        }
                        guard.as_mut().and_then(|c| c.get(&j.url))
                    } else {
                        None
                    };
                    let raw_bytes = if let Some(b) = cached_bytes {
                        Some(b)
                    } else if let Ok(resp) = http_c.execute(&HttpRequest::get(&j.url).with_timeout_ms(6000)) {
                        if resp.status == 200 && !resp.body.is_empty() {
                            if let Ok(mut guard) = dc.lock() {
                                if let Some(c) = guard.as_mut() {
                                    c.put(&j.url, &resp.body);
                                }
                            }
                            Some(resp.body)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(body) = raw_bytes {
                        if let Some(mut img) = decode_image_rgba(&body, j.max_w, j.max_h) {
                            let prerounded = if let Some(r) = j.corner_radius {
                                round_image_corners(&mut img, r);
                                true
                            } else {
                                false
                            };
                            let _ = tx_c.send((j.key, img, prerounded));
                        }
                    }
                }
            }));
        }
        Self { state, shutdown, workers }
    }

    pub(crate) fn clear_pending(&self, queued: &mut HashSet<String>) {
        if let Ok(mut q) = self.state.0.lock() {
            while let Some(job) = q.pop_front() {
                queued.remove(&job.key);
            }
        }
    }

    pub(crate) fn enqueue_video_items(&self, items: &[VideoItem], queued: &mut HashSet<String>) {
        let mut jobs = Vec::new();
        for (idx, item) in items.iter().enumerate() {
            if jobs.len() >= 96 {
                break;
            }
            if !item.thumbnail_url.is_empty() && queued.insert(item.video_id.clone()) {
                jobs.push(ThumbJob {
                    key: item.video_id.clone(),
                    url: optimize_thumb_url(&item.thumbnail_url),
                    max_w: 320,
                    max_h: 180,
                    corner_radius: Some(10.0),
                });
            }
            if idx < 12 && jobs.len() < 96 {
                if let (Some(ref cid), Some(ref av_url)) = (&item.channel_id, &item.channel_avatar_url) {
                    let av_key = format!("av:{}", cid);
                    if !av_url.is_empty() && queued.insert(av_key.clone()) {
                        jobs.push(ThumbJob {
                            key: av_key,
                            url: av_url.clone(),
                            max_w: 64,
                            max_h: 64,
                            corner_radius: Some(32.0),
                        });
                    }
                }
            }
        }
        if jobs.is_empty() {
            return;
        }
        if let Ok(mut q) = self.state.0.lock() {
            for j in jobs {
                if q.len() >= 96 {
                    queued.remove(&j.key);
                    break;
                }
                q.push_back(j);
            }
            self.state.1.notify_all();
        }
    }

    pub(crate) fn enqueue_thumbnails(&self, feed: &FeedPage, queued: &mut HashSet<String>) {
        // Prioritize first 6 cards of top 2 visible shelves so the initial screen populates immediately.
        let mut ordered: Vec<&VideoItem> = Vec::new();
        for shelf in feed.shelves.iter().take(2) {
            for item in shelf.items.iter().take(6) {
                ordered.push(item);
            }
        }
        for (si, shelf) in feed.shelves.iter().enumerate() {
            let skip = if si < 2 { 6 } else { 0 };
            for item in shelf.items.iter().skip(skip) {
                ordered.push(item);
            }
        }
        let mut jobs = Vec::with_capacity(ordered.len().min(96));
        for ch in feed.subscribed_channels.iter().take(16) {
            if jobs.len() >= 96 {
                break;
            }
            if let Some(ref av_url) = ch.avatar_url {
                let av_key = format!("av:{}", ch.channel_id);
                if !av_url.is_empty() && queued.insert(av_key.clone()) {
                    jobs.push(ThumbJob {
                        key: av_key,
                        url: av_url.clone(),
                        max_w: 64,
                        max_h: 64,
                        corner_radius: Some(32.0),
                    });
                }
            }
        }
        for (idx, item) in ordered.into_iter().enumerate() {
            if jobs.len() >= 96 {
                break;
            }
            if !item.thumbnail_url.is_empty() && queued.insert(item.video_id.clone()) {
                jobs.push(ThumbJob {
                    key: item.video_id.clone(),
                    url: optimize_thumb_url(&item.thumbnail_url),
                    max_w: 320,
                    max_h: 180,
                    corner_radius: Some(10.0),
                });
            }
            if idx < 12 && jobs.len() < 96 {
                if let (Some(ref cid), Some(ref av_url)) = (&item.channel_id, &item.channel_avatar_url) {
                    let av_key = format!("av:{}", cid);
                    if !av_url.is_empty() && queued.insert(av_key.clone()) {
                        jobs.push(ThumbJob {
                            key: av_key,
                            url: av_url.clone(),
                            max_w: 64,
                            max_h: 64,
                            corner_radius: Some(32.0),
                        });
                    }
                }
            }
        }
        if jobs.is_empty() {
            return;
        }
        if let Ok(mut q) = self.state.0.lock() {
            for j in jobs {
                if q.len() >= 96 {
                    queued.remove(&j.key);
                    break;
                }
                q.push_back(j);
            }
            self.state.1.notify_all();
        }
    }

    pub(crate) fn enqueue_image_url(
        &self,
        key: String,
        url: String,
        max_w: u32,
        max_h: u32,
        queued: &mut HashSet<String>,
    ) {
        if url.is_empty() || !queued.insert(key.clone()) {
            return;
        }
        let corner_radius = if key.starts_with("acc:") || key.starts_with("av:") {
            Some((max_w.min(max_h) as f32) * 0.5)
        } else {
            None
        };
        if let Ok(mut q) = self.state.0.lock() {
            q.push_front(ThumbJob {
                key,
                url,
                max_w,
                max_h,
                corner_radius,
            });
            self.state.1.notify_all();
        }
    }
}

impl Drop for ThumbnailLoader {
    fn drop(&mut self) {
        self.shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut q) = self.state.0.lock() {
            q.clear();
        }
        self.state.1.notify_all();
        while let Some(h) = self.workers.pop() {
            let _ = h.join();
        }
    }
}


type BgJob = (Option<String>, Box<dyn FnOnce() + Send + 'static>);

/// Bounded 2-worker background task pool with key-based coalescing for lightweight
/// fire-and-forget network tasks (search suggestions, storyboard sheets, watchtime,
/// RYD/DeArrow, LiveChat polling) so the app never spams OS threads on webOS 3.5.
pub(crate) struct BgTaskPool {
    state: Arc<(std::sync::Mutex<std::collections::VecDeque<BgJob>>, std::sync::Condvar)>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    workers: Vec<std::thread::JoinHandle<()>>,
}

impl BgTaskPool {
    pub(crate) fn new() -> Self {
        let state = Arc::new((
            std::sync::Mutex::new(std::collections::VecDeque::<BgJob>::new()),
            std::sync::Condvar::new(),
        ));
        let shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut workers = Vec::with_capacity(2);
        for i in 0..2 {
            let st = Arc::clone(&state);
            let sd = Arc::clone(&shutdown);
            let handle = std::thread::Builder::new()
                .name(format!("rt-bg-pool-{}", i))
                .spawn(move || loop {
                    let task = {
                        let mut q = match st.0.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while q.is_empty() && !sd.load(std::sync::atomic::Ordering::Relaxed) {
                            q = match st.1.wait(q) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if sd.load(std::sync::atomic::Ordering::Relaxed) && q.is_empty() {
                            break;
                        }
                        q.pop_front()
                    };
                    if let Some((_k, f)) = task {
                        f();
                    }
                })
                .expect("spawn bg worker");
            workers.push(handle);
        }
        Self { state, shutdown, workers }
    }

    pub(crate) fn submit<F: FnOnce() + Send + 'static>(&self, f: F) {
        if let Ok(mut q) = self.state.0.lock() {
            if q.len() >= 32 {
                let _ = q.pop_front();
            }
            q.push_back((None, Box::new(f)));
            self.state.1.notify_one();
        }
    }

    pub(crate) fn submit_coalesced<F: FnOnce() + Send + 'static>(&self, key: &str, f: F) {
        if let Ok(mut q) = self.state.0.lock() {
            q.retain(|(k, _)| k.as_deref() != Some(key));
            if q.len() >= 32 {
                let _ = q.pop_front();
            }
            q.push_back((Some(key.to_string()), Box::new(f)));
            self.state.1.notify_one();
        }
    }
}

impl Drop for BgTaskPool {
    fn drop(&mut self) {
        self.shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut q) = self.state.0.lock() {
            q.clear();
        }
        self.state.1.notify_all();
        while let Some(h) = self.workers.pop() {
            let _ = h.join();
        }
    }
}

pub(crate) fn spawn_watch_details_hydration(
    innertube: &Arc<InnerTubeClient>,
    vid: &str,
    cpn: &str,
    stream_profile: &str,
    has_tracking_urls: bool,
    msg_tx: &mpsc::Sender<AsyncMsg>,
) {
    let it = innertube.clone();
    let v = vid.to_string();
    let c = cpn.to_string();
    let need_tv_tracking = it.is_signed_in() && (stream_profile != "TVHTML5" || !has_tracking_urls);
    let tx = msg_tx.clone();
    std::thread::spawn(move || {
        let details = it.fetch_next_details(&v, None).ok().unwrap_or_default();
        let (tv_pb, tv_wt) = if need_tv_tracking {
            it.fetch_tv_tracking_urls(&v, &c)
        } else {
            (None, None)
        };
        let _ = tx.send(AsyncMsg::WatchDetailsReady(v, details, tv_pb, tv_wt));
    });
}

pub(crate) fn spawn_account_sync(
    innertube: &Arc<InnerTubeClient>,
    msg_tx: &mpsc::Sender<AsyncMsg>,
) {
    if !innertube.is_signed_in() {
        return;
    }
    let it = innertube.clone();
    let tx = msg_tx.clone();
    std::thread::spawn(move || {
        let (subs, wl_items) = it.sync_account_state();
        if !subs.is_empty() || !wl_items.is_empty() {
            let _ = tx.send(AsyncMsg::AccountSynced(subs, wl_items));
        }
    });
}

pub(crate) fn spawn_shorts_continuation(
    innertube: &Arc<InnerTubeClient>,
    token: &str,
    msg_tx: &mpsc::Sender<AsyncMsg>,
) {
    let it = innertube.clone();
    let tok = token.to_string();
    let tx = msg_tx.clone();
    std::thread::spawn(move || {
        let res = it.fetch_shorts_continuation(&tok).map_err(|e| e.to_string());
        let _ = tx.send(AsyncMsg::ShortsContinuationLoaded(res));
    });
}
