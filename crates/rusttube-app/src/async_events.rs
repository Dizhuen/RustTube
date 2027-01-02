use crate::*;

pub(crate) fn process_async_msg(app: &mut AppState, msg: AsyncMsg) {
    app.needs_redraw = true;
    match msg {
        AsyncMsg::FeedLoaded(sec, res) => {
            let is_initial_home = sec == NavSection::Home
                && matches!(app.nav.screen, ActiveScreen::Splash | ActiveScreen::AccountPicker);
            if sec != app.nav.active_section && !is_initial_home {
                return;
            }
            app.feed_loading = false;
            app.continuation_inflight = false;
            app.shelf_continuation_inflight.clear();
            match res {
                Ok(mut loaded) => {
                    if sec == NavSection::Library
                        && should_prepend_local_library(
                            app.store.auth_tokens.is_some(),
                            loaded.shelves.is_empty(),
                        )
                    {
                        prepend_local_library_shelves(&app.store, &mut loaded);
                    }
                    if sec == NavSection::Subscriptions {
                        merge_subscribed_channels(&app.store, &mut loaded);
                    }
                    filter_hidden_feed(&app.store, &mut loaded);
                    apply_watched_progress(&app.store, &mut loaded);
                    if !loaded.shelves.is_empty() {
                        if sec == NavSection::Shorts {
                            app.shorts_items = loaded
                                .shelves
                                .iter()
                                .flat_map(|s| s.items.iter().cloned())
                                .collect();
                            app.shorts_continuation = loaded.continuation_token.clone();
                            app.shorts_cont_inflight = false;
                        }
                        app.feed = loaded;
                        app.feed_error = None;
                        app.thumb_loader.enqueue_thumbnails(&app.feed, &mut app.queued_thumbs);
                    } else if matches!(sec, NavSection::Subscriptions | NavSection::Library) && app.store.auth_tokens.is_none() {
                        app.feed = loaded;
                        app.feed_error = None;
                    } else {
                        app.feed_error = Some("YouTube вернул пустую ленту".into());
                    }
                }
                Err(e) => {
                    if sec == NavSection::Library {
                        let mut local = FeedPage {
                            chips: Vec::new(),
                            shelves: Vec::new(),
                            subscribed_channels: Vec::new(),
                            continuation_token: None,
                        };
                        prepend_local_library_shelves(&app.store, &mut local);
                        if !local.shelves.is_empty() {
                            app.feed = local;
                                app.feed_error = None;
                            app.thumb_loader.enqueue_thumbnails(&app.feed, &mut app.queued_thumbs);
                        } else {
                            app.feed_error = Some(e);
                        }
                    } else {
                        app.feed_error = Some(e);
                    }
                }
            }
        }
        AsyncMsg::ContinuationLoaded(res) => {
            app.continuation_inflight = false;
            if let Ok(mut more) = res {
                filter_hidden_feed(&app.store, &mut more);
                apply_watched_progress(&app.store, &mut more);
                app.feed.continuation_token = more.continuation_token.take();
                if !more.shelves.is_empty() {
                    app.thumb_loader.enqueue_thumbnails(&more, &mut app.queued_thumbs);
                    if app.nav.active_section == NavSection::Search && !app.feed.shelves.is_empty() {
                        let target = &mut app.feed.shelves[0].items;
                        let mut seen: HashSet<String> =
                            target.iter().map(|v| v.video_id.clone()).collect();
                        for s in more.shelves {
                            for item in s.items {
                                if seen.insert(item.video_id.clone()) {
                                    target.push(item);
                                }
                            }
                        }
                    } else {
                        app.feed.shelves.extend(more.shelves);
                    }
                }
            }
        }
        AsyncMsg::ShelfContinuationLoaded(shelf_idx, res) => {
            app.shelf_continuation_inflight.remove(&shelf_idx);
            if let Ok(mut more) = res {
                filter_hidden_feed(&app.store, &mut more);
                apply_watched_progress(&app.store, &mut more);
                app.thumb_loader.enqueue_thumbnails(&more, &mut app.queued_thumbs);
                if let Some(target_shelf) = app.feed.shelves.get_mut(shelf_idx) {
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
            if vid == app.active_video_id {
                app.stream_403_refresh_inflight = false;
                match res {
                    Ok(mut info) => {
                        filter_hidden_items(&app.store, &mut info.related_videos);
                        apply_progress_to_items(&app.store, &mut info.related_videos);
                        if !info.related_videos.is_empty() {
                            app.thumb_loader.enqueue_video_items(&info.related_videos, &mut app.queued_thumbs);
                            if app.watch_queue.is_empty() {
                                app.watch_queue = info.related_videos.clone();
                                app.watch_queue_idx = 0;
                            }
                        }
                        for (i, ch) in info.chapters.iter().enumerate() {
                            if let Some(ref url) = ch.thumbnail_url {
                                app.thumb_loader.enqueue_image_url(
                                    format!("ch:{}:{}", info.video_id, i),
                                    url.clone(),
                                    160,
                                    90,
                                    &mut app.queued_thumbs,
                                );
                            }
                        }
                        if let Some((idx, track)) =
                            pick_subtitle_track(&info, &app.cfg.subtitles.preferred_language)
                        {
                            app.active_caption_idx = Some(idx);
                            spawn_fetch_subtitles(
                                &app.http,
                                track,
                                &app.cfg.subtitles.preferred_language,
                                &vid,
                                &app.msg_tx,
                            );
                        } else {
                            app.active_caption_idx = None;
                        }
                        app.comments_next_token = None;
                        app.comments_inflight = false;
                        if let Some(ref ctok) = info.comments_continuation {
                            app.comments_inflight = true;
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            let tok = ctok.clone();
                            let v = vid.clone();
                            std::thread::spawn(move || {
                                if let Ok((items, next_tok)) = it.fetch_comments(&tok) {
                                    let _ = tx.send(AsyncMsg::CommentsLoaded(v, items, next_tok, false));
                                } else {
                                    let _ = tx.send(AsyncMsg::CommentsLoaded(v, Vec::new(), None, true));
                                }
                            });
                        }
                        if let Some(ref li) = info.live_info {
                            app.live_chat_token = li.live_chat_continuation.clone();
                        }
                        app.active_audio_idx = rusttube_player::selector::default_audio_index(&info).unwrap_or(0);
                        app.is_disliked = false;
                app.abr_ctrl.reset(app.cfg.max_video_height);
                app.storyboard_sheets.clear();
                app.storyboard_inflight.clear();
                app.storyboard_failed.clear();
                app.last_storyboard_key = None;
                app.storyboard_preview_ready = false;
                app.seek_preview_secs = None;
                app.seek_preview_last_input = None;
                if let Some(ref mut gl) = app.gles {
                    gl.remove_image("__storyboard_preview");
                }
                app.ryd_dislikes_text = None;
                #[cfg(feature = "sponsorblock")]
                if app.cfg.ryd_enabled {
                    let http_ryd = app.http.clone();
                    let vid_ryd = info.video_id.clone();
                    let tx_ryd = app.msg_tx.clone();
                    app.bg_pool.submit_coalesced("ryd_votes", move || {
                        if let Ok(v) = rusttube_sponsorblock::ryd_dearrow::fetch_ryd_votes(&http_ryd, &vid_ryd) {
                            let txt = rusttube_sponsorblock::ryd_dearrow::format_compact_count_ru(v.dislikes);
                            let _ = tx_ryd.send(AsyncMsg::RydLoaded(vid_ryd, txt));
                        }
                    });
                }
                #[cfg(feature = "sponsorblock")]
                if app.cfg.dearrow_enabled {
                    let http_da = app.http.clone();
                    let vid_da = info.video_id.clone();
                    let tx_da = app.msg_tx.clone();
                    app.bg_pool.submit_coalesced("dearrow_branding", move || {
                        if let Some(b) = rusttube_sponsorblock::ryd_dearrow::fetch_dearrow_branding(&http_da, &vid_da) {
                            if let Some(title) = b.title {
                                let _ = tx_da.send(AsyncMsg::DeArrowLoaded(vid_da, title));
                            }
                        }
                    });
                }
                        app.current_cpn = if !info.tracking_cpn.is_empty() {
                            info.tracking_cpn.clone()
                        } else {
                            rusttube_innertube::actions::generate_cpn(&vid)
                        };
                        let local_resume = app.store.resume_position(&vid);
                        let server_resume = app.active_video_item
                            .as_ref()
                            .and_then(|item| {
                                if item.watched_progress > 0.01 && item.watched_progress < 0.96 && info.length_secs > 15.0 {
                                    Some((item.watched_progress as f64) * info.length_secs)
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(0.0);
                        let refresh_resume = app.stream_403_resume_secs.take().unwrap_or(0.0);
                        let lounge_resume = app.pending_lounge_start
                            .as_ref()
                            .and_then(|(lvid, ls)| if lvid == &vid { Some(*ls) } else { None })
                            .unwrap_or(0.0);
                        if lounge_resume > 0.0 {
                            app.pending_lounge_start = None;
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
                        app.player.set_playback_profile(app.cfg.playback_profile());
                        let _ = app.player.open_playback_at(
                            info.clone(),
                            app.cfg.max_video_height,
                            Some(app.active_audio_idx),
                            start_pos,
                        );
                        app.last_watchtime_pos = start_pos;
                        app.last_watchtime_sent = Instant::now();
                        app.playback_started_at = Instant::now();
                        app.first_watchtime_sent = false;
                        if let Some(ref card) = app.active_video_item {
                            if (info.title.is_empty() || info.title == vid) && !card.title.is_empty() {
                                info.title = card.title.clone();
                            }
                            if info.channel_name.is_empty() && !card.channel_name.is_empty() {
                                info.channel_name = card.channel_name.clone();
                            }
                        }
                        if let (Some(cid), Some(av)) = (info.channel_id.as_ref(), info.channel_avatar_url.as_ref()) {
                            app.thumb_loader.enqueue_image_url(format!("av:{}", cid), av.clone(), 160, 160, &mut app.queued_thumbs);
                        }
                        app.active_watch = Some(info);
                        save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                        if app.store.auth_tokens.is_some() {
                        if let Some(ref w) = app.active_watch {
                            if let Some(ref url) = w.playback_url {
                                let it = app.innertube.clone();
                                let url = url.clone();
                                let vid_id = w.video_id.clone();
                                let cpn = app.current_cpn.clone();
                                let len = w.length_secs;
                                std::thread::spawn(move || {
                                    let _ = it.report_playback_start(&url, &vid_id, &cpn, len);
                                });
                            }
                        }
                        }
                        if let Some(ref w) = app.active_watch {
                            let has_tracking = w.playback_url.is_some() && w.watchtime_url.is_some();
                            spawn_watch_details_hydration(
                                &app.innertube,
                                &w.video_id,
                                &app.current_cpn,
                                &w.stream_profile,
                                has_tracking,
                                &app.msg_tx,
                            );
                        }
                        if app.nav.screen == ActiveScreen::ShortsPlayer {
                            if let Some(next_sh) = app.shorts_items.get(app.shorts_idx + 1).cloned() {
                                let already_ready = app
                                    .preloaded_watch
                                    .as_ref()
                                    .map(|pw| pw.is_fresh_for(&next_sh.video_id))
                                    .unwrap_or(false);
                                let already_inflight = app.preload_inflight_vid.as_deref()
                                    == Some(next_sh.video_id.as_str());
                                if !already_ready && !already_inflight {
                                    app.preload_inflight_vid = Some(next_sh.video_id.clone());
                                    let gen_id = app.preload_gen.load(Ordering::Acquire);
                                    let gen_arc = app.preload_gen.clone();
                                    let it_p = app.innertube.clone();
                                    let tx_p = app.msg_tx.clone();
                                    let next_vid = next_sh.video_id.clone();
                                    app.bg_pool.submit_coalesced("shorts_preload", move || {
                                        let res = it_p
                                            .fetch_playback_cancellable(&next_vid, &gen_arc, gen_id)
                                            .map_err(|e| e.to_string());
                                        let _ = tx_p.send(AsyncMsg::PreloadReady(gen_id, next_vid, res));
                                    });
                                }
                            }
                            if !app.shorts_cont_inflight
                                && app.shorts_idx + 3 >= app.shorts_items.len()
                            {
                                if let Some(ref tok) = app.shorts_continuation {
                                    app.shorts_cont_inflight = true;
                                    spawn_shorts_continuation(&app.innertube, tok, &app.msg_tx);
                                }
                            }
                        }
                        app.autoplay_started = None;
                        app.osd_force_hidden = false;
                        app.last_osd_activity = Instant::now();
                        app.last_progress_save = Instant::now();
                    }
                    Err(e) => {
                        app.sb_toast = Some((format!("Ошибка видео: {}", e), Instant::now()));
                    }
                }
            }
        }
        #[cfg(feature = "sponsorblock")]
        AsyncMsg::SponsorSegments(vid, segs) => {
            if vid == app.active_video_id {
                app.sb_engine.load_segments(segs.clone());
                app.sb_segments = segs;
                app.sb_prompt_seg = None;
                app.sb_prompt_shown_at = None;
                app.sb_prompt_dismissed_uuid = None;
            }
        }
        AsyncMsg::SubtitlesLoaded(vid, track) => {
            if vid == app.active_video_id {
                app.subtitles_data = Some(track);
            }
        }
        AsyncMsg::PlaylistLoaded(seed_vid, res) => {
            app.playlist_cont_inflight = false;
            match res {
                Ok(mut pl) if !pl.items.is_empty() => {
                    filter_hidden_items(&app.store, &mut pl.items);
                    if pl.items.is_empty() {
                        app.sb_toast = Some(("Плейлист пуст".into(), Instant::now()));
                        return;
                    }
                    apply_progress_to_items(&app.store, &mut pl.items);
                    app.thumb_loader.enqueue_video_items(&pl.items, &mut app.queued_thumbs);
                    let is_mix = pl.is_mix || pl.playlist_id.starts_with("RD");
                    if is_mix {
                        let start_idx = seed_vid
                            .as_deref()
                            .and_then(|sv| pl.items.iter().position(|it| it.video_id == sv))
                            .unwrap_or(0);
                        app.watch_queue = pl.items.clone();
                        app.watch_queue_idx = start_idx;
                        let first_item = pl.items[start_idx].clone();
                        app.active_playlist = Some(pl);
                        app.playlist_idx = start_idx;
                        app.playlist_action_focus = None;
                        start_video_watch(
                            &first_item, true, &mut app.nav, &mut app.active_video_id,
                            &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                            &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                            &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                            &mut app.preloaded_watch, &app.preload_gen,
                            #[cfg(feature = "sponsorblock")] &app.sb_client,
                            #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                            #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                        );
                        app.sb_toast = Some(("Джем запущен".into(), Instant::now()));
                    } else {
                        app.watch_queue = pl.items.clone();
                        app.watch_queue_idx = 0;
                        app.active_playlist = Some(pl);
                        app.playlist_idx = 0;
                        app.playlist_action_focus = None;
                        app.nav.push_screen(ActiveScreen::PlaylistMix);
                        app.sb_toast = Some(("Плейлист загружен".into(), Instant::now()));
                    }
                }
                Ok(_) => app.sb_toast = Some(("Плейлист пуст".into(), Instant::now())),
                Err(e) => app.sb_toast = Some((format!("Плейлист: {}", e), Instant::now())),
            }
        }
        AsyncMsg::PlaylistContinuationLoaded(pid, res) => {
            app.playlist_cont_inflight = false;
            if let Ok((mut more, next_tok)) = res {
                filter_hidden_items(&app.store, &mut more);
                apply_progress_to_items(&app.store, &mut more);
                app.thumb_loader.enqueue_video_items(&more, &mut app.queued_thumbs);
                if let Some(ref mut pl) = app.active_playlist {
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
            if req_gen != app.channel_req_gen {
                return;
            }
            app.channel_cont_inflight = false;
            match res {
                Ok(mut ch) => {
                    if let Some(ref bn) = ch.banner_url {
                        app.thumb_loader.enqueue_image_url(format!("bn:{}", ch.channel_id), bn.clone(), 1280, 240, &mut app.queued_thumbs);
                    }
                    if let Some(ref av) = ch.avatar_url {
                        app.thumb_loader.enqueue_image_url(format!("av:{}", ch.channel_id), av.clone(), 160, 160, &mut app.queued_thumbs);
                    }
                    if ch.is_subscribed {
                        if !app.store.is_subscribed(&ch.channel_id) {
                            app.store.subscribed_channels.insert(ch.channel_id.clone(), ch.title.clone());
                            app.store.save();
                        }
                    } else if app.store.auth_tokens.is_some() {
                        // Server explicitly confirmed not subscribed on signed-in account: sync removal.
                        if app.store.subscribed_channels.remove(&ch.channel_id).is_some() {
                            app.store.save();
                        }
                    } else if app.store.is_subscribed(&ch.channel_id) {
                        ch.is_subscribed = true;
                    }
                    for sh in &mut ch.shelves {
                        filter_hidden_items(&app.store, &mut sh.items);
                        apply_progress_to_items(&app.store, &mut sh.items);
                        app.thumb_loader.enqueue_video_items(&sh.items, &mut app.queued_thumbs);
                    }
                    app.active_channel = Some(ch);
                    if app.sb_toast.as_ref().map(|(m, _)| m == "Открытие канала...").unwrap_or(false) {
                        app.sb_toast = None;
                    }
                    if app.nav.screen != ActiveScreen::Channel {
                        app.channel_tab = 0;
                        app.nav.push_screen(ActiveScreen::Channel);
                    } else {
                        app.nav.reset_feed_scroll();
                    }
                }
                Err(e) => app.sb_toast = Some((format!("Канал: {}", e), Instant::now())),
            }
        }
        AsyncMsg::ChannelContinuationLoaded(cid, res) => {
            app.channel_cont_inflight = false;
            if let Ok((mut more, next_tok)) = res {
                filter_hidden_items(&app.store, &mut more);
                apply_progress_to_items(&app.store, &mut more);
                app.thumb_loader.enqueue_video_items(&more, &mut app.queued_thumbs);
                if let Some(ref mut ch) = app.active_channel {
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
        AsyncMsg::CommentsLoaded(vid, items, next_tok, append) => {
            if vid == app.active_video_id {
                app.comments_inflight = false;
                app.comments_next_token = next_tok;
                if append {
                    let mut seen: HashSet<(String, String)> = app.comments
                        .iter()
                        .map(|c| (c.author.clone(), c.text.clone()))
                        .collect();
                    for c in items {
                        if seen.insert((c.author.clone(), c.text.clone())) {
                            app.comments.push(c);
                        }
                    }
                } else {
                    app.comments = items;
                }
            }
        }
        AsyncMsg::LiveChatLoaded(vid, msgs, next_tok) => {
            if vid == app.active_video_id {
                app.live_chat.extend(msgs);
                if app.live_chat.len() > 80 {
                    let drop_n = app.live_chat.len() - 80;
                    app.live_chat.drain(0..drop_n);
                }
                if next_tok.is_some() {
                    app.live_chat_token = next_tok;
                }
            }
        }
        AsyncMsg::SearchSuggestions(q, sugs) => {
            if q == app.search_query {
                app.search_suggestions = sugs;
            }
        }
        AsyncMsg::DeviceCode(res) => {
            app.device_code_inflight = false;
            if let Some(prev) = app.device_code_cancel.take() {
                prev.store(true, Ordering::Relaxed);
            }
            match res {
                Ok((dc, cid, csec)) => {
                    let cancel = Arc::new(AtomicBool::new(false));
                    app.device_code_cancel = Some(cancel.clone());
                    let it = app.innertube.clone();
                    let tx = app.msg_tx.clone();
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
                    app.device_code_prompt = Some(dc);
                }
                Err(e) => app.sb_toast = Some((format!("OAuth2: {}", e), Instant::now())),
            }
        }
        AsyncMsg::AuthFailed(err) => {
            app.device_code_inflight = false;
            if let Some(prev) = app.device_code_cancel.take() {
                prev.store(true, Ordering::Relaxed);
            }
            app.device_code_prompt = None;
            app.sb_toast = Some((err, Instant::now()));
        }
        AsyncMsg::AuthCompleted(tokens) => {
            app.innertube.set_access_token(Some(tokens.access_token.clone()));
            app.innertube.set_refresh_token(tokens.refresh_token.clone());
            app.store.add_or_update_account(tokens);
            for (i, acc) in app.store.accounts.iter().enumerate() {
                if let Some(ref url) = acc.account_avatar_url {
                    app.thumb_loader.enqueue_image_url(format!("acc:{}", i), url.clone(), 220, 220, &mut app.queued_thumbs);
                }
            }
            app.device_code_inflight = false;
            if let Some(prev) = app.device_code_cancel.take() {
                prev.store(true, Ordering::Relaxed);
            }
            app.device_code_prompt = None;
            app.nav.active_section = NavSection::Home;
            app.nav.screen = ActiveScreen::Browse(NavSection::Home);
            app.nav.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
            app.feed_loading = true;
            app.feed_error = None;
            spawn_browse_section(&app.innertube, NavSection::Home, None, &app.msg_tx);
            spawn_account_sync(&app.innertube, &app.msg_tx);
            app.sb_toast = Some(("Вход в аккаунт Google выполнен".into(), Instant::now()));
        }
        AsyncMsg::DevModeUrlReceived(url) => {
            app.cfg.devmode_renew_url = url.clone();
            let _ = app.cfg.save(&app.cfg_path);
            app.devmode_modal_info = None;
            app.last_devmode_renew = Instant::now();
            let http_dm = app.http.clone();
            let tx_dm = app.msg_tx.clone();
            std::thread::spawn(move || {
                let res = devmode::renew_session(&http_dm, &url);
                let _ = tx_dm.send(AsyncMsg::DevModeRenewed(res));
            });
            app.sb_toast = Some(("Ссылка DevMode сохранена, продлеваем...".into(), Instant::now()));
        }
        AsyncMsg::DevModeRenewed(res) => match res {
            Ok(msg) => app.sb_toast = Some((msg, Instant::now())),
            Err(e) => app.sb_toast = Some((e, Instant::now())),
        }
        AsyncMsg::RemoteCmd(cmd) => {
            match cmd {
                devmode::RemoteCommand::DevModeUrl(url) => {
                    let _ = app.msg_tx.send(AsyncMsg::DevModeUrlReceived(url));
                }
                devmode::RemoteCommand::Search(q) => {
                    app.search_query = q.clone();
                    if app.nav.screen != ActiveScreen::Browse(NavSection::Search) {
                        app.nav.push_screen(ActiveScreen::Browse(NavSection::Search));
                    }
                    app.feed_loading = true;
                    spawn_search(&app.innertube, q.clone(), app.search_filter, &app.msg_tx);
                    app.sb_toast = Some((format!("Поиск с телефона: {}", q), Instant::now()));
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
                    save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                    start_video_watch(
                        &item, app.nav.screen != ActiveScreen::Watch, &mut app.nav, &mut app.active_video_id,
                        &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                        &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                        &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                            &mut app.preloaded_watch, &app.preload_gen,
                        #[cfg(feature = "sponsorblock")] &app.sb_client,
                        #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                        #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                    );
                    app.sb_toast = Some(("Открыто видео с веб-пульта".into(), Instant::now()));
                }
                devmode::RemoteCommand::QueueVideo(vid) => {
                    app.watch_queue.push(VideoItem {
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
                    app.sb_toast = Some(("Видео добавлено в очередь".into(), Instant::now()));
                }
                devmode::RemoteCommand::PlayPause => {
                    if app.nav.screen == ActiveScreen::Watch {
                        let _ = app.player.toggle_play_pause();
                        app.osd_force_hidden = false;
                        app.last_osd_activity = Instant::now();
                    }
                }
                devmode::RemoteCommand::SeekDelta(delta) => {
                    if app.nav.screen == ActiveScreen::Watch {
                        let _ = app.player.seek_relative(delta);
                        app.osd_force_hidden = false;
                        app.last_osd_activity = Instant::now();
                    }
                }
                devmode::RemoteCommand::Next => {
                    if app.nav.screen == ActiveScreen::Watch {
                        if let Some(next_item) = advance_queue(&app.watch_queue, &mut app.watch_queue_idx, app.loop_mode) {
                            save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                            start_video_watch(
                                &next_item, false, &mut app.nav, &mut app.active_video_id,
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
                devmode::RemoteCommand::Previous => {
                    if app.nav.screen == ActiveScreen::Watch {
                        let _ = app.player.seek_absolute(0.0);
                    }
                }
                devmode::RemoteCommand::Back => {
                    if app.nav.screen == ActiveScreen::Watch {
                        save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                        let _ = app.player.stop();
                        app.nav.pop_screen();
                    }
                }
            }
        }
        AsyncMsg::LoungePairingReady(res) => match res {
            Ok(info_lg) => {
                if app.cfg.lounge_screen_id != info_lg.screen_id {
                    app.cfg.lounge_screen_id = info_lg.screen_id.clone();
                    let _ = app.cfg.save(&app.cfg_path);
                }
                if !info_lg.formatted_code.is_empty() {
                    app.lounge_modal_info = Some(LoungeModalInfo {
                        formatted_code: info_lg.formatted_code.clone(),
                        status_text: "Ожидание подключения телефона по ТВ-коду...".into(),
                    });
                }
                let tx_lg = app.msg_tx.clone();
                app._lounge_listener = Some(LoungeListener::start(
                    app.http.clone(),
                    info_lg.screen_id,
                    info_lg.lounge_token,
                    "RustTube (webOS)".into(),
                    move |cmd| {
                        let _ = tx_lg.send(AsyncMsg::LoungeCmd(cmd));
                    },
                ));
            }
            Err(e) => {
                if let Some(ref mut lm) = app.lounge_modal_info {
                    lm.status_text = format!("Ошибка ТВ-кода: {}", e);
                }
                app.sb_toast = Some((format!("YouTube Cast: {}", e), Instant::now()));
            }
        },
        AsyncMsg::LoungeCmd(cmd) => match cmd {
            LoungeCommand::Connected(dev) => {
                if let Some(ref mut lm) = app.lounge_modal_info {
                    lm.status_text = format!("Подключено устройство: {}", dev);
                }
                app.sb_toast = Some((format!("YouTube Cast: подключено ({})", dev), Instant::now()));
            }
            LoungeCommand::PlayVideo { video_id, start_secs, .. } => {
                app.lounge_modal_info = None;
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
                save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                start_video_watch(
                    &item, app.nav.screen != ActiveScreen::Watch, &mut app.nav, &mut app.active_video_id,
                    &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                    &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                    &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                            &mut app.preloaded_watch, &app.preload_gen,
                    #[cfg(feature = "sponsorblock")] &app.sb_client,
                    #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                    #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                );
                app.pending_lounge_start = if start_secs > 1.0 {
                    Some((video_id.clone(), start_secs))
                } else {
                    None
                };
                app.sb_toast = Some(("YouTube Cast: запуск видео с телефона".into(), Instant::now()));
            }
            LoungeCommand::QueueVideo(vid) => {
                let _ = app.msg_tx.send(AsyncMsg::RemoteCmd(devmode::RemoteCommand::QueueVideo(vid)));
            }
            LoungeCommand::Play => {
                if app.nav.screen == ActiveScreen::Watch { let _ = app.player.play(); }
            }
            LoungeCommand::Pause => {
                if app.nav.screen == ActiveScreen::Watch { let _ = app.player.pause(); }
            }
            LoungeCommand::SeekTo(t) => {
                if app.nav.screen == ActiveScreen::Watch {
                    let _ = app.player.seek_absolute(t); app.last_seek_at = Instant::now();
                    app.osd_force_hidden = false;
                    app.last_osd_activity = Instant::now();
                }
            }
            LoungeCommand::Next => {
                let _ = app.msg_tx.send(AsyncMsg::RemoteCmd(devmode::RemoteCommand::Next));
            }
            LoungeCommand::Previous => {
                let _ = app.msg_tx.send(AsyncMsg::RemoteCmd(devmode::RemoteCommand::Previous));
            }
            LoungeCommand::Stop => {
                let _ = app.msg_tx.send(AsyncMsg::RemoteCmd(devmode::RemoteCommand::Back));
            }
        },
        AsyncMsg::StoryboardSheetReady(url, img) => {
            app.storyboard_inflight.remove(&url);
            app.storyboard_failed.remove(&url);
            if app.storyboard_sheets.len() >= 2 {
                if let Some(first_k) = app.storyboard_sheets.keys().next().cloned() {
                    app.storyboard_sheets.remove(&first_k);
                }
            }
            app.storyboard_sheets.insert(url, img);
        }
        AsyncMsg::StoryboardSheetFailed(url) => {
            app.storyboard_inflight.remove(&url);
            app.storyboard_failed.insert(url, Instant::now());
        }
        AsyncMsg::PreloadReady(gen_id, vid, res) => {
            if gen_id == app.preload_gen.load(Ordering::Acquire)
                && app.preload_inflight_vid.as_deref() == Some(vid.as_str())
            {
                app.preload_inflight_vid = None;
                if let Ok(info) = res {
                    rusttube_core::rt_info!("preload", "pre-resolved next video_id={}", vid);
                    app.preloaded_watch = Some(PreloadedWatch {
                        video_id: vid,
                        info,
                        fetched_at: Instant::now(),
                    });
                }
            }
        }
        AsyncMsg::UserPlaylistsLoaded(res) => {
            if let Some(ref mut cm) = app.context_menu {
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
                app.sb_toast = Some((format!("Добавлено в плейлист «{}»", title), Instant::now()));
            }
            Err(e) => {
                app.sb_toast = Some((format!("Ошибка плейлиста: {}", e), Instant::now()));
            }
        },
        AsyncMsg::RydLoaded(vid, txt) => {
            if vid == app.active_video_id {
                app.ryd_dislikes_text = Some(txt);
            }
        }
        AsyncMsg::DeArrowLoaded(vid, clean_title) => {
            if vid == app.active_video_id {
                if let Some(ref mut w) = app.active_watch {
                    w.title = clean_title.clone();
                }
                if let Some(ref mut item) = app.active_video_item {
                    item.title = clean_title;
                }
            }
        }
        AsyncMsg::WatchDetailsReady(vid, mut details, tv_pb_url, tv_wt_url) => {
            if vid != app.active_video_id {
                return;
            }
            filter_hidden_items(&app.store, &mut details.related);
            apply_progress_to_items(&app.store, &mut details.related);
            if !details.related.is_empty() {
                app.thumb_loader.enqueue_video_items(&details.related, &mut app.queued_thumbs);
                if app.watch_queue.is_empty() {
                    app.watch_queue = details.related.clone();
                    app.watch_queue_idx = 0;
                }
            }
            for (i, ch) in details.chapters.iter().enumerate() {
                if let Some(ref url) = ch.thumbnail_url {
                    app.thumb_loader.enqueue_image_url(
                        format!("ch:{}:{}", vid, i),
                        url.clone(),
                        160,
                        90,
                        &mut app.queued_thumbs,
                    );
                }
            }
            if let Some(ref ctok) = details.comments_token {
                if !app.comments_inflight && app.comments.is_empty() {
                    app.comments_inflight = true;
                    let it = app.innertube.clone();
                    let tx = app.msg_tx.clone();
                    let tok = ctok.clone();
                    let v = vid.clone();
                    std::thread::spawn(move || {
                        if let Ok((items, next_tok)) = it.fetch_comments(&tok) {
                            let _ = tx.send(AsyncMsg::CommentsLoaded(v, items, next_tok, false));
                        } else {
                            let _ = tx.send(AsyncMsg::CommentsLoaded(v, Vec::new(), None, true));
                        }
                    });
                }
            }
            if app.live_chat_token.is_none() && details.live_chat_token.is_some() {
                app.live_chat_token = details.live_chat_token.clone();
            }
            // Sync two-way like / dislike / subscribe state from server
            if let Some(liked) = details.is_liked {
                if liked {
                    app.store.liked_ids.insert(vid.clone());
                } else {
                    app.store.liked_ids.remove(&vid);
                }
            }
            if let Some(disliked) = details.is_disliked {
                app.is_disliked = disliked;
            }
            let mut need_report_start: Option<(String, String, f64)> = None;
            if let Some(ref mut w) = app.active_watch {
                if w.related_videos.is_empty() {
                    w.related_videos = details.related;
                }
                if w.chapters.is_empty() {
                    w.chapters = details.chapters;
                }
                if w.comments_continuation.is_none() {
                    w.comments_continuation = details.comments_token;
                }
                if w.description.is_empty() {
                    if let Some(desc) = details.description {
                        w.description = desc;
                    }
                }
                if w.view_count.is_none() {
                    w.view_count = details.view_count;
                }
                if w.like_count_text.is_none() {
                    w.like_count_text = details.like_count_text;
                }
                if w.publish_date.is_none() {
                    w.publish_date = details.publish_date;
                }
                if w.channel_avatar_url.is_none() {
                    if let Some(av) = details.channel_avatar_url {
                        if let Some(ref cid) = w.channel_id {
                            app.thumb_loader.enqueue_image_url(
                                format!("av:{}", cid),
                                av.clone(),
                                160,
                                160,
                                &mut app.queued_thumbs,
                            );
                        }
                        w.channel_avatar_url = Some(av);
                    }
                }
                if let Some(ref mut li) = w.live_info {
                    if li.live_chat_continuation.is_none() {
                        li.live_chat_continuation = details.live_chat_token;
                    }
                }
                w.is_liked = details.is_liked;
                w.is_disliked = details.is_disliked;
                w.is_subscribed = details.is_subscribed;
                if let (Some(sub), Some(ref cid)) = (details.is_subscribed, &w.channel_id) {
                    if sub {
                        app.store.subscribed_channels.insert(cid.clone(), w.channel_name.clone());
                    } else if app.store.auth_tokens.is_some() {
                        app.store.subscribed_channels.remove(cid);
                    }
                }
                let had_pb_url = w.playback_url.is_some();
                if let Some(pb_url) = tv_pb_url {
                    w.playback_url = Some(pb_url.clone());
                    if app.store.auth_tokens.is_some() && !had_pb_url {
                        need_report_start = Some((pb_url, w.video_id.clone(), w.length_secs));
                    }
                }
                if let Some(wt_url) = tv_wt_url {
                    w.watchtime_url = Some(wt_url);
                }
            }
            if let Some((pb_url, vid_id, len)) = need_report_start {
                let it = app.innertube.clone();
                let cpn = app.current_cpn.clone();
                std::thread::spawn(move || {
                    let _ = it.report_playback_start(&pb_url, &vid_id, &cpn, len);
                });
            }
        }
        AsyncMsg::AccountSynced(subs, wl_ids) => {
            let mut changed = false;
            if !subs.is_empty() {
                app.store.subscribed_channels = subs;
                changed = true;
            }
            if !wl_ids.is_empty() {
                let existing: HashSet<String> = app
                    .store
                    .watch_later
                    .iter()
                    .map(|v| v.video_id.clone())
                    .collect();
                for vid in wl_ids {
                    if !existing.contains(&vid) {
                        app.store.watch_later.push(VideoItem {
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
                        changed = true;
                    }
                }
            }
            if changed {
                app.store.save();
            }
            rusttube_core::rt_info!(
                "sync",
                "account state applied: subs={} watch_later={}",
                app.store.subscribed_channels.len(),
                app.store.watch_later.len()
            );
        }
        AsyncMsg::ShortsContinuationLoaded(res) => {
            app.shorts_cont_inflight = false;
            if let Ok((mut more, next_tok)) = res {
                filter_hidden_items(&app.store, &mut more);
                apply_progress_to_items(&app.store, &mut more);
                app.thumb_loader.enqueue_video_items(&more, &mut app.queued_thumbs);
                app.shorts_continuation = next_tok;
                let mut existing: HashSet<String> = app
                    .shorts_items
                    .iter()
                    .map(|v| v.video_id.clone())
                    .collect();
                for it in more {
                    if existing.insert(it.video_id.clone()) {
                        if app.nav.active_section == NavSection::Shorts {
                            if let Some(sh) = app.feed.shelves.first_mut() {
                                if !sh.items.iter().any(|x| x.video_id == it.video_id) {
                                    sh.items.push(it.clone());
                                }
                            }
                        }
                        app.shorts_items.push(it);
                    }
                }
            }
        }
    }
}
