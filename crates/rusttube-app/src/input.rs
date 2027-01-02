use crate::*;

/// Handles one platform/remote event. Returns `false` when the app should exit.
pub(crate) fn handle_platform_event(app: &mut AppState, ev: PlatformEvent) -> bool {
    app.needs_redraw = true;
    let key = match ev {
        PlatformEvent::Quit => {
            save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
            let pos_secs = app.player.position_secs();
            if app.store.auth_tokens.is_some() && pos_secs > 2.0 {
                if let Some(ref w) = app.active_watch {
                    if let Some(ref url) = w.watchtime_url {
                        let (done_tx, done_rx) = mpsc::channel::<()>();
                        let it = app.innertube.clone();
                        let url = url.clone();
                        let vid_id = w.video_id.clone();
                        let cpn = app.current_cpn.clone();
                        let st = app.last_watchtime_pos;
                        let len = w.length_secs;
                        let rt = app.playback_started_at.elapsed().as_secs_f64();
                        app.bg_pool.submit(move || {
                            let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", true);
                            let _ = done_tx.send(());
                        });
                        let _ = done_rx.recv_timeout(Duration::from_millis(350));
                    }
                }
            }
            apply_watched_progress(&app.store, &mut app.feed);
            let _ = app.player.stop();
            return false;
        }
        PlatformEvent::Background => {
            save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
            let pos_secs = app.player.position_secs();
            if app.store.auth_tokens.is_some() && pos_secs > 2.0 {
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
                            let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", false);
                        });
                    }
                }
                app.last_watchtime_pos = pos_secs;
                app.last_watchtime_sent = Instant::now();
            }
            let _ = app.player.pause();
            return true;
        }
        PlatformEvent::Foreground => {
            return true;
        }
        PlatformEvent::Wheel { dy } => {
            if dy > 0 { RemoteKey::Up } else { RemoteKey::Down }
        }
        PlatformEvent::PointerClick { .. } => RemoteKey::Select,
        PlatformEvent::KeyRepeat(RemoteKey::Select) => return true,
        PlatformEvent::KeyRepeat(k) => k,
        PlatformEvent::KeyUp(_) => return true,
        PlatformEvent::Key(k) => k,
    };

    let was_osd_visible = !app.osd_force_hidden
        && (app.active_panel != PlayerPanel::None
            || app.show_up_next
            || app.autoplay_started.is_some()
            || app.player.state() != PlaybackState::Playing
            || app.last_osd_activity.elapsed() < Duration::from_secs(5));
    if key != RemoteKey::Back {
        app.osd_force_hidden = false;
        app.last_osd_activity = Instant::now();
    }

    if app.devmode_modal_info.is_some() {
        if key == RemoteKey::Back {
            app.devmode_modal_info = None;
        }
        return true;
    }
    if app.lounge_modal_info.is_some() {
        if key == RemoteKey::Back {
            app.lounge_modal_info = None;
        }
        return true;
    }

    // --- CARD CONTEXT MENU MODAL ---
    if app.context_menu.is_some() {
        let mut close_menu = false;
        let mut pending_action: Option<(VideoItem, ContextMenuAction)> = None;
        let mut pending_playlist_pick: Option<(VideoItem, String, String)> = None;
        if let Some(ref mut cm) = app.context_menu {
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
            let it = app.innertube.clone();
            let vid = item.video_id.clone();
            let tx = app.msg_tx.clone();
            let title_c = title.clone();
            std::thread::spawn(move || {
                let res = it.add_to_playlist(&pid, &vid).map_err(|e| e.to_string());
                let _ = tx.send(AsyncMsg::PlaylistAddResult(title_c, res));
            });
            app.sb_toast = Some((format!("Сохранение в «{}»...", title), Instant::now()));
            close_menu = true;
        }
        if let Some((item, act)) = pending_action {
            match act {
                ContextMenuAction::GoToChannel => {
                    if let Some(cid) = item.channel_id.clone() {
                        if matches!(app.nav.screen, ActiveScreen::Watch | ActiveScreen::ShortsPlayer) {
                            save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                            let _ = app.player.stop();
                            app.active_watch = None;
                            app.active_video_id.clear();
                            app.audio_only = false;
                            app.player.set_audio_only(false);
                            let _ = app.player.set_video_area(0, 0, 1920, 1080);
                        }
                        app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                        let req_gen = app.channel_req_gen;
                        let it = app.innertube.clone();
                        let tx = app.msg_tx.clone();
                        std::thread::spawn(move || {
                            let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                            let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                        });
                        app.sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                        close_menu = true;
                    } else {
                        app.sb_toast = Some(("ID канала недоступен".into(), Instant::now()));
                    }
                }
                ContextMenuAction::WatchLater => {
                    let added = app.store.toggle_watch_later(item.clone());
                    let it = app.innertube.clone();
                    let vid = item.video_id.clone();
                    std::thread::spawn(move || {
                        if added { let _ = it.add_to_watch_later(&vid); } else { let _ = it.remove_from_watch_later(&vid); }
                    });
                    app.sb_toast = Some((if added { "Добавлено в «Смотреть позже»" } else { "Удалено из «Смотреть позже»" }.into(), Instant::now()));
                    close_menu = true;
                }
                ContextMenuAction::AddToPlaylist => {
                    if app.store.auth_tokens.is_none() {
                        app.sb_toast = Some(("Войдите в аккаунт Google для работы с плейлистами".into(), Instant::now()));
                    } else if let Some(ref mut cm) = app.context_menu {
                        cm.selected_idx = 0;
                        cm.mode = ContextMenuMode::PlaylistPicker {
                            playlists: Vec::new(),
                            loading: true,
                            error: None,
                        };
                        let it = app.innertube.clone();
                        let tx = app.msg_tx.clone();
                        let vid = item.video_id.clone();
                        std::thread::spawn(move || {
                            let res = it.fetch_user_playlists(&vid).map_err(|e| e.to_string());
                            let _ = tx.send(AsyncMsg::UserPlaylistsLoaded(res));
                        });
                    }
                }
                ContextMenuAction::AddToQueue => {
                    let dup_tail = app.watch_queue.last().map(|v| v.video_id == item.video_id).unwrap_or(false);
                    if !dup_tail {
                        app.watch_queue.push(item);
                    }
                    app.sb_toast = Some(("Добавлено в очередь воспроизведения".into(), Instant::now()));
                    close_menu = true;
                }
                ContextMenuAction::ToggleLike => {
                    let liked = app.store.toggle_like(item.clone());
                    spawn_rate(&app.innertube, item.video_id, if liked { "like" } else { "none" });
                    app.sb_toast = Some((if liked { "Отмечено «Нравится»" } else { "Отметка «Нравится» снята" }.into(), Instant::now()));
                    close_menu = true;
                }
                ContextMenuAction::NotInterested => {
                    app.store.hide_video(&item.video_id);
                    filter_hidden_feed(&app.store, &mut app.feed);
                    filter_hidden_items(&app.store, &mut app.watch_queue);
                    if let Some(ref mut w) = app.active_watch {
                        filter_hidden_items(&app.store, &mut w.related_videos);
                    }
                    if let Some(ref mut ch) = app.active_channel {
                        for sh in &mut ch.shelves {
                            filter_hidden_items(&app.store, &mut sh.items);
                        }
                    }
                    if let Some(ref mut pl) = app.active_playlist {
                        filter_hidden_items(&app.store, &mut pl.items);
                        if app.playlist_idx >= pl.items.len() && !pl.items.is_empty() {
                            app.playlist_idx = pl.items.len() - 1;
                        }
                    }
                    if let Some(tok) = item.feedback_token.clone() {
                        let it = app.innertube.clone();
                        std::thread::spawn(move || {
                            let _ = it.send_feedback(&tok);
                        });
                    }
                    app.sb_toast = Some(("Видео скрыто из рекомендаций".into(), Instant::now()));
                    close_menu = true;
                }
            }
        }
        if close_menu {
            app.context_menu = None;
        }
        return true;
    }

    // Dedicated context-menu shortcut keys (Menu / Info / Green outside Watch, Yellow outside Channel/Search/Watch)
    let is_context_shortcut = (matches!(key, RemoteKey::Menu | RemoteKey::Info | RemoteKey::Green)
        && app.nav.screen != ActiveScreen::Watch)
        || (key == RemoteKey::Yellow
            && !matches!(
                app.nav.screen,
                ActiveScreen::Channel | ActiveScreen::Watch | ActiveScreen::Browse(NavSection::Search)
            ));
    if is_context_shortcut {
        if let Some(item) = focused_video_card(
            &app.nav,
            &app.feed,
            app.active_channel.as_ref(),
            app.active_playlist.as_ref(),
            app.playlist_idx,
            app.show_up_next,
            app.active_watch.as_ref(),
            &app.watch_queue,
            app.up_next_idx,
        ) {
            let is_wl = app.store.is_watch_later(&item.video_id);
            let is_lk = app.store.is_liked(&item.video_id);
            app.context_menu = Some(ContextMenuState::new(item, is_wl, is_lk));
            return true;
        }
    }

    // --- ACCOUNT PICKER («Кто смотрит?») ---
    if app.nav.screen == ActiveScreen::AccountPicker {
        if app.device_code_prompt.is_some() {
            if key == RemoteKey::Back {
                app.device_code_prompt = None;
                app.device_code_inflight = false;
                if let Some(prev) = app.device_code_cancel.take() {
                    prev.store(true, Ordering::Relaxed);
                }
            }
            return true;
        }
        match key {
            RemoteKey::Back => {
                if !app.nav.pop_screen() {
                    app.nav.active_section = NavSection::Home;
                    app.nav.screen = ActiveScreen::Browse(NavSection::Home);
                    app.nav.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
                }
            }
            RemoteKey::Select => match app.nav.focus {
                FocusZone::AccountPickerAvatar { index } if index < app.store.accounts.len() => {
                    app.store.select_account(Some(index));
                    if let Some(ref tok) = app.store.auth_tokens {
                        app.innertube.set_access_token(Some(tok.access_token.clone()));
                        app.innertube.set_refresh_token(tok.refresh_token.clone());
                        // Background token refresh if refresh_token is available
                        if let Some(ref rtok) = tok.refresh_token {
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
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
                    app.nav.active_section = NavSection::Home;
                    app.nav.screen = ActiveScreen::Browse(NavSection::Home);
                    app.nav.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
                    app.feed_loading = true;
                    app.feed_error = None;
                    spawn_browse_section(&app.innertube, NavSection::Home, None, &app.msg_tx);
                }
                FocusZone::AccountPickerAvatar { index } if index == app.store.accounts.len() => {
                    if app.device_code_inflight || app.device_code_prompt.is_some() {
                        return true;
                    }
                    if let Some(prev) = app.device_code_cancel.take() {
                        prev.store(true, Ordering::Relaxed);
                    }
                    app.device_code_inflight = true;
                    let it = app.innertube.clone();
                    let tx = app.msg_tx.clone();
                    std::thread::spawn(move || {
                        let res = it.request_device_code_auto().map_err(|e| e.to_string());
                        let _ = tx.send(AsyncMsg::DeviceCode(res));
                    });
                    app.sb_toast = Some(("Запрос кода активации YouTube...".into(), Instant::now()));
                }
                FocusZone::AccountPickerGear { index } => {
                    app.store.remove_account(index);
                    app.innertube.set_access_token(app.store.auth_tokens.as_ref().map(|t| t.access_token.clone()));
                    app.innertube.set_refresh_token(app.store.auth_tokens.as_ref().and_then(|t| t.refresh_token.clone()));
                    app.nav.focus = FocusZone::AccountPickerAvatar { index: 0 };
                    app.sb_toast = Some(("Аккаунт удалён".into(), Instant::now()));
                }
                FocusZone::AccountPickerGuest => {
                    app.store.select_account(None);
                    app.innertube.set_access_token(None);
                    app.innertube.set_refresh_token(None);
                    app.nav.active_section = NavSection::Home;
                    app.nav.screen = ActiveScreen::Browse(NavSection::Home);
                    app.nav.focus = FocusZone::ShelfCard { shelf: 0, card: 0 };
                    if app.feed.shelves.is_empty() {
                        app.feed_loading = true;
                        app.feed_error = None;
                        spawn_browse_section(&app.innertube, NavSection::Home, None, &app.msg_tx);
                    }
                }
                _ => {}
            },
            _ => {
                app.nav.handle_account_picker_key(key, app.store.accounts.len());
            }
        }
        return true;
                                }

    // --- SHORTS VERTICAL PLAYER ---
    if app.nav.screen == ActiveScreen::ShortsPlayer {
        if app.active_panel != PlayerPanel::None {
            let max_rows = panel_row_count(app.active_panel, app.active_watch.as_ref(), app.comments.len(), app.live_chat.len());
            match key {
                RemoteKey::Back | RemoteKey::Left => {
                    app.active_panel = PlayerPanel::None;
                }
                RemoteKey::Up if app.panel_idx > 0 => {
                    app.panel_idx -= 1;
                }
                RemoteKey::Down if app.panel_idx + 1 < max_rows => {
                    app.panel_idx += 1;
                    if app.active_panel == PlayerPanel::Comments
                        && !app.comments_inflight
                        && app.panel_idx + 4 >= app.comments.len()
                    {
                        if let Some(tok) = app.comments_next_token.take() {
                            app.comments_inflight = true;
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            let v = app.active_video_id.clone();
                            std::thread::spawn(move || {
                                if let Ok((items, next_tok)) = it.fetch_comments(&tok) {
                                    let _ = tx.send(AsyncMsg::CommentsLoaded(v, items, next_tok, true));
                                } else {
                                    let _ = tx.send(AsyncMsg::CommentsLoaded(v, Vec::new(), None, true));
                                }
                            });
                        }
                    }
                }
                _ => {}
            }
            return true;
        }
        let in_rail = match app.nav.focus {
            FocusZone::ShortsRail { index } => Some(index),
            _ => None,
        };
        match key {
            RemoteKey::Right => {
                if in_rail.is_none() {
                    app.nav.focus = FocusZone::ShortsRail { index: 0 };
                }
            }
            RemoteKey::Left => {
                if in_rail.is_some() {
                    app.nav.focus = FocusZone::PlayerControls { button: 0 };
                }
            }
            RemoteKey::Down | RemoteKey::ChannelDown => {
                if let Some(i) = in_rail {
                    app.nav.focus = FocusZone::ShortsRail { index: (i + 1).min(4) };
                } else if app.shorts_idx + 1 < app.shorts_items.len() {
                    app.shorts_idx += 1;
                    let item = app.shorts_items[app.shorts_idx].clone();
                    start_video_watch(
                        &item, false, &mut app.nav, &mut app.active_video_id,
                        &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                        &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                        &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                            &mut app.preloaded_watch, &app.preload_gen,
                        #[cfg(feature = "sponsorblock")] &app.sb_client,
                        #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                        #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                    );
                    if !app.shorts_cont_inflight && app.shorts_idx + 3 >= app.shorts_items.len() {
                        if let Some(ref tok) = app.shorts_continuation {
                            app.shorts_cont_inflight = true;
                            spawn_shorts_continuation(&app.innertube, tok, &app.msg_tx);
                        }
                    }
                }
            }
            RemoteKey::Up | RemoteKey::ChannelUp => {
                if let Some(i) = in_rail {
                    app.nav.focus = FocusZone::ShortsRail { index: i.saturating_sub(1) };
                } else if app.shorts_idx > 0 {
                    app.shorts_idx -= 1;
                    let item = app.shorts_items[app.shorts_idx].clone();
                    start_video_watch(
                        &item, false, &mut app.nav, &mut app.active_video_id,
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
            RemoteKey::PlayPause => {
                let _ = app.player.toggle_play_pause();
            }
            RemoteKey::Select => {
                if let Some(i) = in_rail {
                    if let Some(item) = app.shorts_items.get(app.shorts_idx).cloned() {
                        match i {
                            0 => {
                                if app.store.auth_tokens.is_none() {
                                    app.sb_toast = Some(("Войдите в аккаунт Google для оценки видео".into(), Instant::now()));
                                } else {
                                    let liked = app.store.toggle_like(item.clone());
                                    if liked { app.is_disliked = false; }
                                    spawn_rate(&app.innertube, item.video_id, if liked { "like" } else { "none" });
                                    app.sb_toast = Some((if liked { "Shorts: Нравится" } else { "Лайк снят" }.into(), Instant::now()));
                                }
                            }
                            1 => {
                                if app.store.auth_tokens.is_none() {
                                    app.sb_toast = Some(("Войдите в аккаунт Google для оценки видео".into(), Instant::now()));
                                } else {
                                    app.is_disliked = !app.is_disliked;
                                    if app.is_disliked && app.store.is_liked(&item.video_id) {
                                        let _ = app.store.toggle_like(item.clone());
                                    }
                                    spawn_rate(&app.innertube, item.video_id, if app.is_disliked { "dislike" } else { "none" });
                                    app.sb_toast = Some((if app.is_disliked { "Отмечено «Не нравится»" } else { "Оценка снята" }.into(), Instant::now()));
                                }
                            }
                            2 => {
                                app.active_panel = PlayerPanel::Comments;
                                app.panel_idx = 0;
                                if app.comments.is_empty() && !app.comments_inflight {
                                    if let Some(tok) = app.comments_next_token.take().or_else(|| {
                                        app.active_watch.as_ref().and_then(|w| w.comments_continuation.clone())
                                    }) {
                                        app.comments_inflight = true;
                                        let it = app.innertube.clone();
                                        let tx = app.msg_tx.clone();
                                        let v = app.active_video_id.clone();
                                        std::thread::spawn(move || {
                                            if let Ok((items, next_tok)) = it.fetch_comments(&tok) {
                                                let _ = tx.send(AsyncMsg::CommentsLoaded(v, items, next_tok, false));
                                            } else {
                                                let _ = tx.send(AsyncMsg::CommentsLoaded(v, Vec::new(), None, true));
                                            }
                                        });
                                    }
                                }
                            }
                            3 => {
                                app.subtitles_enabled = !app.subtitles_enabled;
                                let mut unavailable = false;
                                if app.subtitles_enabled {
                                    if let Some(ref info) = app.active_watch {
                                        if info.captions.is_empty() {
                                            app.subtitles_enabled = false;
                                            unavailable = true;
                                        } else {
                                            if app.active_caption_idx.is_none() {
                                                let ci = info.captions.iter().position(|c| c.language_code.starts_with("ru"))
                                                    .or_else(|| info.captions.iter().position(|c| c.language_code.starts_with("en")))
                                                    .unwrap_or(0);
                                                app.active_caption_idx = Some(ci);
                                            }
                                            if app.subtitles_data.is_none() {
                                                if let Some(ci) = app.active_caption_idx {
                                                    if let Some(track) = info.captions.get(ci) {
                                                        spawn_fetch_subtitles(&app.http, track, &track.language_code, &app.active_video_id, &app.msg_tx);
                                                    }
                                                }
                                            }
                                        }
                                    } else {
                                        app.subtitles_enabled = false;
                                        unavailable = true;
                                    }
                                }
                                let msg = if unavailable {
                                    "Субтитры недоступны"
                                } else if app.subtitles_enabled {
                                    "Субтитры: Вкл"
                                } else {
                                    "Субтитры: Выкл"
                                };
                                app.sb_toast = Some((msg.into(), Instant::now()));
                            }
                            4 => {
                                if let Some(cid) = item.channel_id.clone() {
                                    save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                                    let _ = app.player.stop();
                                    app.active_watch = None;
                                    app.active_video_id.clear();
                                    app.audio_only = false;
                                    app.player.set_audio_only(false);
                                    let _ = app.player.set_video_area(0, 0, 1920, 1080);
                                    app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                                    let req_gen = app.channel_req_gen;
                                    let it = app.innertube.clone();
                                    let tx = app.msg_tx.clone();
                                    std::thread::spawn(move || {
                                        let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                        let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                    });
                                    app.sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                } else {
                                    app.sb_toast = Some(("ID канала недоступен".into(), Instant::now()));
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    let _ = app.player.toggle_play_pause();
                }
            }
            RemoteKey::Back | RemoteKey::Stop => {
                save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                let pos_secs = app.player.position_secs();
                if app.store.auth_tokens.is_some() && pos_secs > 2.0 {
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
                                let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", true);
                            });
                        }
                    }
                }
                let _ = app.player.stop();
                app.audio_only = false;
                app.player.set_audio_only(false);
                let _ = app.player.set_video_area(0, 0, 1920, 1080);
                app.active_watch = None;
                app.active_video_id.clear();
                app.nav.pop_screen();
            }
            _ => {}
        }
        return true;
    }

    // --- CHANNEL PAGE ---
    if app.nav.screen == ActiveScreen::Channel {
        if app.nav.rail_expanded {
            match key {
                RemoteKey::Right | RemoteKey::Back => {
                    app.nav.rail_expanded = false;
                    let has_shelves = app.active_channel
                        .as_ref()
                        .map(|c| !c.shelves.is_empty() && c.shelves.iter().any(|s| !s.items.is_empty()))
                        .unwrap_or(false);
                    app.nav.focus = if has_shelves {
                        FocusZone::ShelfCard { shelf: 0, card: 0 }
                    } else {
                        FocusZone::CategoryChips { index: 1 + app.channel_tab }
                    };
                    return true;
                }
                RemoteKey::Select => {
                    app.nav.handle_key(key, 0, &[], 0);
                    if let ActiveScreen::Browse(sec) = app.nav.screen {
                        if !matches!(sec, NavSection::Search | NavSection::Settings) {
                            app.feed_loading = true;
                            app.feed_error = None;
                            spawn_browse_section(&app.innertube, sec, None, &app.msg_tx);
                        }
                    }
                    return true;
                }
                _ => {
                    app.nav.handle_key(key, 0, &[], 0);
                    return true;
                }
            }
        }
        let chip_count = app.active_channel.as_ref().map(|c| 1 + c.tabs.len()).unwrap_or(1);
        let is_shorts_tab = app.active_channel
            .as_ref()
            .map(|ch| {
                let tab_t = ch.tabs.get(app.channel_tab).map(|(t, _)| t.to_lowercase()).unwrap_or_default();
                tab_t.contains("short")
                    || (ch.shelves.len() == 1
                        && !ch.shelves[0].items.is_empty()
                        && ch.shelves[0].items.iter().all(|v| v.is_short))
            })
            .unwrap_or(false);
        let is_grid_tab = app.active_channel
            .as_ref()
            .map(|ch| ch.is_grid || (ch.shelves.len() == 1 && (app.channel_tab > 0 || is_shorts_tab)))
            .unwrap_or(false);
        match key {
            RemoteKey::Back => { app.nav.pop_screen(); return true; }
            RemoteKey::Red => {
                if let Some(ref mut ch) = app.active_channel {
                    let sub = app.store.toggle_subscribe(&ch.channel_id, &ch.title);
                    ch.is_subscribed = Some(sub);
                    let it = app.innertube.clone();
                    let cid = ch.channel_id.clone();
                    std::thread::spawn(move || { let _ = it.toggle_subscribe(&cid, sub); });
                    app.sb_toast = Some((if sub { "Вы подписались на канал" } else { "Подписка отменена" }.into(), Instant::now()));
                }
                return true;
            }
            RemoteKey::Yellow => {
                if let Some(ref ch) = app.active_channel {
                    if !ch.tabs.is_empty() {
                        app.channel_tab = (app.channel_tab + 1) % ch.tabs.len();
                        let cid = ch.channel_id.clone();
                        let params = ch.tabs[app.channel_tab].1.clone();
                        app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                        let req_gen = app.channel_req_gen;
                        let it = app.innertube.clone();
                        let tx = app.msg_tx.clone();
                        std::thread::spawn(move || {
                            let p_opt = if params.is_empty() { None } else { Some(params.as_str()) };
                            let res = it.browse_channel(&cid, p_opt).map_err(|e| e.to_string());
                            let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                        });
                    }
                }
                return true;
            }
            RemoteKey::Select => {
                match app.nav.focus {
                    FocusZone::CategoryChips { index: 0 } => {
                        if let Some(ref mut ch) = app.active_channel {
                            let sub = app.store.toggle_subscribe(&ch.channel_id, &ch.title);
                            ch.is_subscribed = Some(sub);
                            let it = app.innertube.clone();
                            let cid = ch.channel_id.clone();
                            std::thread::spawn(move || { let _ = it.toggle_subscribe(&cid, sub); });
                            app.sb_toast = Some((if sub { "Вы подписались на канал" } else { "Подписка отменена" }.into(), Instant::now()));
                        }
                        return true;
                    }
                    FocusZone::CategoryChips { index } if index >= 1 => {
                        if let Some(ref ch) = app.active_channel {
                            let tab_i = index - 1;
                            if let Some((_, params)) = ch.tabs.get(tab_i) {
                                app.channel_tab = tab_i;
                                let cid = ch.channel_id.clone();
                                let p = params.clone();
                                app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                                let req_gen = app.channel_req_gen;
                                let it = app.innertube.clone();
                                let tx = app.msg_tx.clone();
                                std::thread::spawn(move || {
                                    let p_opt = if p.is_empty() { None } else { Some(p.as_str()) };
                                    let res = it.browse_channel(&cid, p_opt).map_err(|e| e.to_string());
                                    let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                });
                            }
                        }
                        return true;
                    }
                    FocusZone::ShelfCard { shelf, card } => {
                        if let Some(item) = app.active_channel.as_ref().and_then(|c| c.shelves.get(shelf)).and_then(|sh| sh.items.get(card)).cloned() {
                            if item.video_id.starts_with("ch:") {
                                if let Some(cid) = item.channel_id.clone().or_else(|| item.video_id.strip_prefix("ch:").map(str::to_string)) {
                                    app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                                    let req_gen = app.channel_req_gen;
                                    let it = app.innertube.clone();
                                    let tx = app.msg_tx.clone();
                                    std::thread::spawn(move || {
                                        let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                        let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                    });
                                    app.sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                }
                                return true;
                            }
                            if item.is_mix || item.playlist_id.is_some() {
                                if let Some(pid) = item.playlist_id.clone() {
                                    let seed_vid = if item.video_id.len() == 11 { Some(item.video_id.clone()) } else { None };
                                    let it = app.innertube.clone();
                                    let tx = app.msg_tx.clone();
                                    std::thread::spawn(move || {
                                        let res = it.browse_playlist_with_seed(&pid, seed_vid.as_deref()).map_err(|e| e.to_string());
                                        let _ = tx.send(AsyncMsg::PlaylistLoaded(seed_vid, res));
                                    });
                                    return true;
                                }
                            }
                            if item.is_short || is_shorts_tab {
                                let ch_shelf_items = app.active_channel
                                    .as_ref()
                                    .and_then(|c| c.shelves.get(shelf))
                                    .map(|sh| sh.items.clone());
                                sync_shorts_context(
                                    &mut app.shorts_items,
                                    &mut app.shorts_idx,
                                    &mut app.shorts_continuation,
                                    &item,
                                    ch_shelf_items.as_deref(),
                                    false,
                                );
                                let _ = app.player.set_video_area(656, 0, 608, 1080);
                                app.nav.push_screen(ActiveScreen::ShortsPlayer);
                                app.nav.focus = FocusZone::PlayerControls { button: 0 };
                                start_video_watch(
                                    &item, false, &mut app.nav, &mut app.active_video_id,
                                    &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                                    &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                                    &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                                    &mut app.preloaded_watch, &app.preload_gen,
                                    #[cfg(feature = "sponsorblock")] &app.sb_client,
                                    #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                                    #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                                );
                                return true;
                            }
                            app.watch_queue.clear();
                            app.watch_queue_idx = 0;
                            start_video_watch(
                                &item, true, &mut app.nav, &mut app.active_video_id,
                                &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                                &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                                &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                                &mut app.preloaded_watch, &app.preload_gen,
                                #[cfg(feature = "sponsorblock")] &app.sb_client,
                                #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                                #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                            );
                            return true;
                        }
                    }
                    _ => {}
                }
            }
            _ => {
                if is_grid_tab {
                    if let FocusZone::ShelfCard { shelf: 0, card } = app.nav.focus {
                        let cols: usize = if is_shorts_tab { 5 } else { 3 };
                        let total = app.active_channel
                            .as_ref()
                            .and_then(|c| c.shelves.first())
                            .map(|sh| sh.items.len())
                            .unwrap_or(0);
                        let mut next_card = card;
                        let mut handled = true;
                        match key {
                            RemoteKey::Left => {
                                if card % cols == 0 {
                                    app.nav.rail_expanded = true;
                                    app.nav.focus = FocusZone::SidebarRail {
                                        index: rusttube_ui::navigation::sidebar_index_for(app.nav.active_section),
                                    };
                                    return true;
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
                                    app.nav.focus = FocusZone::CategoryChips { index: (1 + app.channel_tab).min(chip_count.saturating_sub(1)) };
                                    return true;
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
                            app.nav.focus = FocusZone::ShelfCard { shelf: 0, card: next_card };
                            let row = next_card / cols;
                            if row < app.nav.shelf_scroll_y {
                                app.nav.shelf_scroll_y = row;
                            } else if row >= app.nav.shelf_scroll_y + 2 {
                                app.nav.shelf_scroll_y = row - 1;
                            }
                            if !app.channel_cont_inflight && next_card + cols * 2 >= total {
                                if let Some(ref ch) = app.active_channel {
                                    let tok_opt = ch
                                        .continuation_token
                                        .clone()
                                        .or_else(|| ch.shelves.first().and_then(|sh| sh.continuation_token.clone()));
                                    if let Some(tok) = tok_opt {
                                        app.channel_cont_inflight = true;
                                        let cid = ch.channel_id.clone();
                                        let it = app.innertube.clone();
                                        let tx = app.msg_tx.clone();
                                        std::thread::spawn(move || {
                                            let res = it.browse_channel_continuation(&tok).map_err(|e| e.to_string());
                                            let _ = tx.send(AsyncMsg::ChannelContinuationLoaded(cid, res));
                                        });
                                    }
                                }
                            }
                            return true;
                        }
                    }
                }
                let counts: Vec<usize> = app.active_channel.as_ref().map(|c| c.shelves.iter().map(|sh| sh.items.len()).collect()).unwrap_or_default();
                app.nav.handle_key(key, chip_count, &counts, 9);
                return true;
            }
        }
    }

    // --- PLAYLIST / MIX VIEWER ---
    if app.nav.screen == ActiveScreen::PlaylistMix {
        if app.nav.rail_expanded {
            match key {
                RemoteKey::Right | RemoteKey::Back => {
                    app.nav.rail_expanded = false;
                    return true;
                }
                RemoteKey::Select => {
                    app.nav.handle_key(key, 0, &[], 0);
                    if let ActiveScreen::Browse(sec) = app.nav.screen {
                        if !matches!(sec, NavSection::Search | NavSection::Settings) {
                            app.feed_loading = true;
                            app.feed_error = None;
                            spawn_browse_section(&app.innertube, sec, None, &app.msg_tx);
                        }
                    }
                    return true;
                }
                _ => {
                    app.nav.handle_key(key, 0, &[], 0);
                    return true;
                }
            }
        }
        match key {
            RemoteKey::Back => { app.nav.pop_screen(); return true; }
            RemoteKey::Left => {
                if app.playlist_action_focus.is_none() {
                    app.playlist_action_focus = Some(0);
                } else {
                    app.nav.rail_expanded = true;
                    app.nav.focus = FocusZone::SidebarRail {
                        index: rusttube_ui::navigation::sidebar_index_for(app.nav.active_section),
                    };
                }
                return true;
            }
            RemoteKey::Right => {
                if app.playlist_action_focus.is_some() {
                    app.playlist_action_focus = None;
                }
                return true;
            }
            RemoteKey::Up => {
                if app.playlist_action_focus == Some(1) {
                    app.playlist_action_focus = Some(0);
                } else if app.playlist_action_focus.is_none() && app.playlist_idx > 0 {
                    app.playlist_idx -= 1;
                }
                return true;
            }
            RemoteKey::Down => {
                if app.playlist_action_focus == Some(0) {
                    app.playlist_action_focus = Some(1);
                } else if app.playlist_action_focus.is_none() {
                    if let Some(ref pl) = app.active_playlist {
                        if app.playlist_idx + 1 < pl.items.len() {
                            app.playlist_idx += 1;
                        }
                        if !app.playlist_cont_inflight && app.playlist_idx + 6 >= pl.items.len() {
                            if let Some(tok) = pl.continuation_token.clone() {
                                app.playlist_cont_inflight = true;
                                let pid = pl.playlist_id.clone();
                                let it = app.innertube.clone();
                                let tx = app.msg_tx.clone();
                                std::thread::spawn(move || {
                                    let res = it.browse_playlist_continuation(&tok).map_err(|e| e.to_string());
                                    let _ = tx.send(AsyncMsg::PlaylistContinuationLoaded(pid, res));
                                });
                            }
                        }
                    }
                }
                return true;
            }
            RemoteKey::Select => {
                if let Some(ref pl) = app.active_playlist {
                    if !pl.items.is_empty() {
                        let (queue, start_idx) = match app.playlist_action_focus {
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
                            _ => (pl.items.clone(), app.playlist_idx.min(pl.items.len() - 1)),
                        };
                        let item = queue[start_idx].clone();
                        app.watch_queue = queue;
                        app.watch_queue_idx = start_idx;
                        start_video_watch(
                            &item, true, &mut app.nav, &mut app.active_video_id,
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
                return true;
            }
            _ => return true,
        }
    }

    // --- WATCH SCREEN: PANELS, UP-NEXT, AUTOPLAY, CONTROLS ---
    if app.nav.screen == ActiveScreen::Watch {
        #[cfg(feature = "sponsorblock")]
        if let Some(seg) = app.sb_prompt_seg.clone() {
            let no_overlay = app.active_panel == PlayerPanel::None && !app.show_up_next && app.autoplay_started.is_none();
            if no_overlay && ((key == RemoteKey::Select && !was_osd_visible) || key == RemoteKey::Green) {
                app.last_sb_skip_from = Some(app.player.position_secs());
                let _ = app.player.seek_absolute(seg.end_secs);
                app.sb_prompt_dismissed_uuid = Some(seg.uuid.clone());
                app.sb_prompt_seg = None;
                app.sb_prompt_shown_at = None;
                let lbl = rusttube_ui::panels::sponsor_category_label_ru(&seg.category);
                app.sb_toast = Some((format!("Пропущено: {}", lbl), Instant::now()));
                return true;
            } else if key == RemoteKey::Back {
                // Dismiss prompt for this segment UUID without blocking normal Back action
                app.sb_prompt_dismissed_uuid = Some(seg.uuid.clone());
                app.sb_prompt_seg = None;
                app.sb_prompt_shown_at = None;
            }
        }

        if app.autoplay_started.is_some() {
            match key {
                RemoteKey::Left => {
                    app.autoplay_focus_btn = 0;
                    return true;
                }
                RemoteKey::Right => {
                    app.autoplay_focus_btn = 1;
                    return true;
                }
                RemoteKey::Back => {
                    rusttube_core::rt_info!("autoplay", "cancelled by Back for video_id={}", app.active_video_id);
                    app.autoplay_started = None;
                    app.autoplay_next_item = None;
                    app.autoplay_dismissed_for_vid = Some(app.active_video_id.clone());
                    app.autoplay_focus_btn = 0;
                    let _ = app.player.pause();
                    app.osd_force_hidden = false;
                    app.last_osd_activity = Instant::now();
                    app.sb_toast = Some(("Автопереход отменён".into(), Instant::now()));
                    return true;
                }
                RemoteKey::Select => {
                    if app.autoplay_focus_btn == 1 {
                        rusttube_core::rt_info!("autoplay", "cancelled by button for video_id={}", app.active_video_id);
                        app.autoplay_started = None;
                        app.autoplay_next_item = None;
                        app.autoplay_dismissed_for_vid = Some(app.active_video_id.clone());
                        app.autoplay_focus_btn = 0;
                        let _ = app.player.pause();
                        app.osd_force_hidden = false;
                        app.last_osd_activity = Instant::now();
                        app.sb_toast = Some(("Автопереход отменён".into(), Instant::now()));
                    } else {
                        app.autoplay_started = None;
                        app.autoplay_dismissed_for_vid = None;
                        app.autoplay_focus_btn = 0;
                        if let Some(next_item) = app.autoplay_next_item.take() {
                            rusttube_core::rt_info!("autoplay", "play now video_id={}", next_item.video_id);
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
                    return true;
                }
                RemoteKey::Up | RemoteKey::Down => {
                    return true;
                }
                _ => {}
            }
        }

        if app.active_panel != PlayerPanel::None {
            let max_rows = panel_row_count(app.active_panel, app.active_watch.as_ref(), app.comments.len(), app.live_chat.len());
            match key {
                RemoteKey::Back => {
                    if matches!(app.active_panel, PlayerPanel::Quality | PlayerPanel::Captions | PlayerPanel::AudioQuality | PlayerPanel::AudioTrack | PlayerPanel::Speed | PlayerPanel::Loop | PlayerPanel::SponsorBlock) {
                        app.active_panel = PlayerPanel::Settings;
                        app.panel_idx = app.last_settings_idx;
                    } else {
                        app.active_panel = PlayerPanel::None;
                    }
                }
                RemoteKey::Up if app.panel_idx > 0 => { app.panel_idx -= 1; }
                RemoteKey::Down if app.panel_idx + 1 < max_rows => {
                    app.panel_idx += 1;
                    if app.active_panel == PlayerPanel::Comments
                        && !app.comments_inflight
                        && app.panel_idx + 4 >= app.comments.len()
                    {
                        if let Some(tok) = app.comments_next_token.take() {
                            app.comments_inflight = true;
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            let v = app.active_video_id.clone();
                            std::thread::spawn(move || {
                                if let Ok((items, next_tok)) = it.fetch_comments(&tok) {
                                    let _ = tx.send(AsyncMsg::CommentsLoaded(v, items, next_tok, true));
                                } else {
                                    let _ = tx.send(AsyncMsg::CommentsLoaded(v, Vec::new(), None, true));
                                }
                            });
                        }
                    }
                }
                RemoteKey::Select => {
                    if app.active_panel == PlayerPanel::Settings {
                        match app.panel_idx {
                            0 => {
                                app.last_settings_idx = 0;
                                app.active_panel = PlayerPanel::Quality;
                                app.panel_idx = QUALITIES.iter().position(|&h| h == app.cfg.max_video_height).unwrap_or(0);
                            }
                            1 => {
                                app.last_settings_idx = 1;
                                app.active_panel = PlayerPanel::Captions;
                                app.panel_idx = if app.subtitles_enabled { app.active_caption_idx.map(|i| i + 1).unwrap_or(0) } else { 0 };
                            }
                            2 => {
                                app.last_settings_idx = 2;
                                app.active_panel = PlayerPanel::AudioQuality;
                                app.panel_idx = app.audio_quality_idx;
                            }
                            3 => {
                                app.last_settings_idx = 3;
                                app.active_panel = PlayerPanel::AudioTrack;
                                app.panel_idx = app.active_watch
                                    .as_ref()
                                    .and_then(|pb| {
                                        rusttube_player::selector::compatible_audio_indices(pb)
                                            .iter()
                                            .position(|&i| i == app.active_audio_idx)
                                    })
                                    .unwrap_or(0);
                            }
                            4 => {
                                app.last_settings_idx = 4;
                                app.active_panel = PlayerPanel::Speed;
                                app.panel_idx = SPEEDS.iter().position(|&s| (s - app.player.speed).abs() < 0.01).unwrap_or(0);
                            }
                            5 => {
                                app.last_settings_idx = 5;
                                app.active_panel = PlayerPanel::Loop;
                                app.panel_idx = if matches!(app.loop_mode, LoopMode::Off) { 0 } else { 1 };
                            }
                            6 => {
                                app.audio_only = !app.audio_only;
                                app.player.set_audio_only(app.audio_only);
                                let _ = app.player.set_video_area(0, 0, 1920, 1080);
                                if let Some(ref pb) = app.active_watch {
                                    let pos = app.player.position_secs();
                                    let start = if pos > 1.0 { pos } else { 0.0 };
                                    let _ = app.player.open_playback_at(
                                        pb.clone(),
                                        app.cfg.max_video_height,
                                        Some(app.active_audio_idx),
                                        start,
                                    );
                                }
                                if app.audio_only {
                                    app.active_panel = PlayerPanel::None;
                                    app.osd_force_hidden = true;
                                    app.sb_toast = Some(("Режим «Только аудио» включён".into(), Instant::now()));
                                } else {
                                    app.sb_toast = Some(("Видео включено".into(), Instant::now()));
                                }
                            }
                            7 => {
                                app.last_settings_idx = 7;
                                app.active_panel = PlayerPanel::SponsorBlock;
                                app.panel_idx = 0;
                            }
                            8 => {
                                app.cfg.preferred_codec = app.cfg.preferred_codec.next();
                                let _ = app.cfg.save(&app.cfg_path);
                                app.player.set_playback_profile(app.cfg.playback_profile());
                                if let Some(ref pb) = app.active_watch {
                                    let pos = app.player.position_secs();
                                    let start = if pos > 1.0 { pos } else { 0.0 };
                                    let _ = app.player.open_playback_at(pb.clone(), app.cfg.max_video_height, Some(app.active_audio_idx), start);
                                }
                                app.sb_toast = Some((format!("Кодек видео: {}", app.cfg.preferred_codec.label_ru()), Instant::now()));
                            }
                            9 => {
                                app.cfg.max_video_fps = if app.cfg.max_video_fps <= 30 { 60 } else { 30 };
                                let _ = app.cfg.save(&app.cfg_path);
                                app.player.set_playback_profile(app.cfg.playback_profile());
                                if let Some(ref pb) = app.active_watch {
                                    let pos = app.player.position_secs();
                                    let start = if pos > 1.0 { pos } else { 0.0 };
                                    let _ = app.player.open_playback_at(pb.clone(), app.cfg.max_video_height, Some(app.active_audio_idx), start);
                                }
                                app.sb_toast = Some((format!("Макс. частота кадров: {} fps", app.cfg.max_video_fps), Instant::now()));
                            }
                            _ => {}
                        }
                    } else if app.active_panel == PlayerPanel::Description {
                        if app.panel_idx == 0 {
                            if let Some(cid) = app.active_watch.as_ref().and_then(|w| w.channel_id.clone()) {
                                app.active_panel = PlayerPanel::None;
                                save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                                let _ = app.player.stop();
                                app.active_watch = None;
                                app.active_video_id.clear();
                                app.audio_only = false;
                                app.player.set_audio_only(false);
                                let _ = app.player.set_video_area(0, 0, 1920, 1080);
                                app.sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                                app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                                let req_gen = app.channel_req_gen;
                                let it = app.innertube.clone();
                                let tx = app.msg_tx.clone();
                                std::thread::spawn(move || {
                                    let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                    let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                                });
                            }
                        } else if let Some(ref w) = app.active_watch {
                            let lines = rusttube_ui::panels::description_lines(&w.description);
                            if let Some(line) = lines.get(app.panel_idx - 1) {
                                if let Some(secs) = rusttube_ui::panels::parse_description_timestamp(line) {
                                    let _ = app.player.seek_absolute(secs); app.last_seek_at = Instant::now();
                                    let total = secs.max(0.0) as u64;
                                    let ts = if total >= 3600 {
                                        format!("{}:{:02}:{:02}", total / 3600, (total % 3600) / 60, total % 60)
                                    } else {
                                        format!("{}:{:02}", total / 60, total % 60)
                                    };
                                    app.sb_toast = Some((format!("Переход к {}", ts), Instant::now()));
                                }
                            }
                        }
                    } else {
                        apply_panel_selection(
                        &mut app.active_panel, app.panel_idx, &mut app.cfg, &app.cfg_path,
                        app.active_watch.as_ref(), &mut app.player, &app.http, &app.msg_tx,
                        &app.active_video_id, &mut app.subtitles_enabled,
                        &mut app.active_caption_idx, &mut app.active_audio_idx, &mut app.audio_quality_idx, &mut app.loop_mode, &mut app.sb_toast,
                    );
                    let keep_open = app.active_panel == PlayerPanel::Captions
                        && app.panel_idx > app.active_watch.as_ref().map(|w| w.captions.len().min(6)).unwrap_or(0);
                    if !keep_open && matches!(app.active_panel, PlayerPanel::Quality | PlayerPanel::Speed | PlayerPanel::Captions | PlayerPanel::AudioTrack | PlayerPanel::AudioQuality | PlayerPanel::Loop | PlayerPanel::Chapters) {
                        app.active_panel = PlayerPanel::None;
                    }
                    }
                }
                _ => {}
            }
            return true;
        }

        if app.show_up_next {
            let up_items_len = app.active_watch
                .as_ref()
                .map(|w| w.related_videos.len())
                .filter(|&n| n > 0)
                .unwrap_or(app.watch_queue.len());
            match key {
                RemoteKey::Up | RemoteKey::Back => { app.show_up_next = false; }
                RemoteKey::Left if app.up_next_idx > 0 => { app.up_next_idx -= 1; }
                RemoteKey::Right if app.up_next_idx + 1 < up_items_len => { app.up_next_idx += 1; }
                RemoteKey::Select => {
                    let picked = app.active_watch
                        .as_ref()
                        .and_then(|w| w.related_videos.get(app.up_next_idx).cloned())
                        .or_else(|| app.watch_queue.get(app.up_next_idx).cloned());
                    if let Some(next_item) = picked {
                        if let Some(ref w) = app.active_watch {
                            if !w.related_videos.is_empty() {
                                app.watch_queue = w.related_videos.clone();
                            }
                        }
                        app.watch_queue_idx = app.up_next_idx;
                        app.show_up_next = false;
                        #[cfg(feature = "sponsorblock")]
                        {
                            app.sb_prompt_seg = None;
                            app.sb_prompt_shown_at = None;
                            app.sb_prompt_dismissed_uuid = None;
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
                _ => {}
            }
            return true;
        }

        match key {
            RemoteKey::PlayPause => {
                let was_playing = app.player.state() == PlaybackState::Playing;
                let _ = app.player.toggle_play_pause();
                if was_playing {
                    let pos_secs = app.player.position_secs();
                    if app.store.auth_tokens.is_some() && pos_secs > 2.0 {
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
                                    let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", false);
                                });
                            }
                        }
                        app.last_watchtime_pos = pos_secs;
                        app.last_watchtime_sent = Instant::now();
                    }
                }
                return true;
            }
            RemoteKey::Play => { let _ = app.player.play(); return true; }
            RemoteKey::Pause => {
                let _ = app.player.pause();
                let pos_secs = app.player.position_secs();
                if app.store.auth_tokens.is_some() && pos_secs > 2.0 {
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
                                let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", false);
                            });
                        }
                    }
                    app.last_watchtime_pos = pos_secs;
                    app.last_watchtime_sent = Instant::now();
                }
                return true;
            }
            RemoteKey::Rewind => {
                if let Some(ref info) = app.active_watch {
                    if !info.is_live && info.length_secs > 1.0 {
                        let base = app.seek_preview_secs.unwrap_or_else(|| app.player.position_secs());
                        app.seek_preview_secs = Some((base - 10.0).clamp(0.0, info.length_secs));
                        app.seek_preview_last_input = Some(Instant::now());
                        app.nav.focus = FocusZone::PlayerSeekbar;
                        app.osd_force_hidden = false;
                        app.last_osd_activity = Instant::now();
                        return true;
                    }
                }
                let _ = app.player.seek_relative(-10.0);
                return true;
            }
            RemoteKey::FastForward => {
                if let Some(ref info) = app.active_watch {
                    if !info.is_live && info.length_secs > 1.0 {
                        let base = app.seek_preview_secs.unwrap_or_else(|| app.player.position_secs());
                        app.seek_preview_secs = Some((base + 10.0).clamp(0.0, info.length_secs));
                        app.seek_preview_last_input = Some(Instant::now());
                        app.nav.focus = FocusZone::PlayerSeekbar;
                        app.osd_force_hidden = false;
                        app.last_osd_activity = Instant::now();
                        return true;
                    }
                }
                let _ = app.player.seek_relative(10.0);
                return true;
            }
            RemoteKey::Digit(d) => {
                match evaluate_watch_digit_action(d, app.active_watch.as_ref(), app.subtitles_enabled) {
                    WatchDigitAction::ToggleSubtitles { new_enabled, caption_idx, toast } => {
                        app.subtitles_enabled = new_enabled;
                        if let Some(ci) = caption_idx {
                            app.active_caption_idx = Some(ci);
                            if app.subtitles_data.is_none() {
                                if let Some(track) = app.active_watch.as_ref().and_then(|w| w.captions.get(ci)) {
                                    spawn_fetch_subtitles(&app.http, track, &track.language_code, &app.active_video_id, &app.msg_tx);
                                }
                            }
                        }
                        app.sb_toast = Some((toast.into(), Instant::now()));
                    }
                    WatchDigitAction::SeekPercent { target_secs, percent } => {
                        let _ = app.player.seek_absolute(target_secs);
                        app.last_seek_at = Instant::now();
                        app.sb_toast = Some((format!("Перемотка: {}%", percent), Instant::now()));
                    }
                    WatchDigitAction::None => {}
                }
                return true;
            }
            RemoteKey::Up | RemoteKey::Down if !was_osd_visible => {
                app.osd_force_hidden = false;
                app.last_osd_activity = Instant::now();
                app.nav.focus = FocusZone::PlayerControls { button: 4 };
                return true;
            }
            RemoteKey::Left if !was_osd_visible || matches!(app.nav.focus, FocusZone::PlayerSeekbar) => {
                app.osd_force_hidden = false;
                app.last_osd_activity = Instant::now();
                app.nav.focus = FocusZone::PlayerSeekbar;
                if let Some(ref info) = app.active_watch {
                    if !info.is_live && info.length_secs > 1.0 {
                        let base = app.seek_preview_secs.unwrap_or_else(|| app.player.position_secs());
                        app.seek_preview_secs = Some((base - 10.0).clamp(0.0, info.length_secs));
                        app.seek_preview_last_input = Some(Instant::now());
                        return true;
                    }
                }
                let _ = app.player.seek_relative(-10.0);
                return true;
            }
            RemoteKey::Right if !was_osd_visible || matches!(app.nav.focus, FocusZone::PlayerSeekbar) => {
                app.osd_force_hidden = false;
                app.last_osd_activity = Instant::now();
                app.nav.focus = FocusZone::PlayerSeekbar;
                if let Some(ref info) = app.active_watch {
                    if !info.is_live && info.length_secs > 1.0 {
                        let base = app.seek_preview_secs.unwrap_or_else(|| app.player.position_secs());
                        app.seek_preview_secs = Some((base + 10.0).clamp(0.0, info.length_secs));
                        app.seek_preview_last_input = Some(Instant::now());
                        return true;
                    }
                }
                let _ = app.player.seek_relative(10.0);
                return true;
            }
            RemoteKey::Select if app.seek_preview_secs.is_some() => {
                if let Some(target) = app.seek_preview_secs.take() {
                    app.seek_preview_last_input = None;
                    let _ = app.player.seek_absolute(target); app.last_seek_at = Instant::now();
                }
                return true;
            }
            RemoteKey::Back if app.seek_preview_secs.is_some() => {
                app.seek_preview_secs = None;
                app.seek_preview_last_input = None;
                return true;
            }
            RemoteKey::Up | RemoteKey::Select if matches!(app.nav.focus, FocusZone::PlayerSeekbar) => {
                if let Some(ref info) = app.active_watch {
                    if !info.chapters.is_empty() {
                        let pos_secs = app.player.position_secs();
                        app.active_panel = PlayerPanel::Chapters;
                        app.panel_idx = info.chapters.iter().rposition(|c| pos_secs >= c.start_secs).unwrap_or(0);
                        for (i, ch) in info.chapters.iter().enumerate() {
                            if let Some(ref url) = ch.thumbnail_url {
                                app.thumb_loader.enqueue_image_url(
                                    format!("ch:{}:{}", app.active_video_id, i),
                                    url.clone(),
                                    160,
                                    90,
                                    &mut app.queued_thumbs,
                                );
                            }
                        }
                        return true;
                    }
                }
            }
            RemoteKey::Down if matches!(app.nav.focus, FocusZone::PlayerControls { .. }) => {
                let has_related = app.active_watch
                    .as_ref()
                    .map(|w| !w.related_videos.is_empty())
                    .unwrap_or(false)
                    || !app.watch_queue.is_empty();
                if has_related {
                    app.show_up_next = true;
                    app.up_next_idx = 0;
                    if let Some(ref info) = app.active_watch {
                        if !info.related_videos.is_empty() {
                            app.thumb_loader.enqueue_video_items(&info.related_videos, &mut app.queued_thumbs);
                        }
                    }
                    if !app.watch_queue.is_empty() {
                        app.thumb_loader.enqueue_video_items(&app.watch_queue, &mut app.queued_thumbs);
                    }
                    return true;
                }
            }
            RemoteKey::Blue | RemoteKey::Info => {
                app.active_panel = PlayerPanel::Description;
                app.panel_idx = 0;
                return true;
            }
            RemoteKey::Menu => {
                app.active_panel = PlayerPanel::Quality;
                app.panel_idx = QUALITIES.iter().position(|&h| h == app.cfg.max_video_height).unwrap_or(0);
                return true;
            }
            RemoteKey::Red => {
                app.active_panel = PlayerPanel::AudioTrack;
                app.panel_idx = app.active_watch
                    .as_ref()
                    .and_then(|pb| {
                        rusttube_player::selector::compatible_audio_indices(pb)
                            .iter()
                            .position(|&i| i == app.active_audio_idx)
                    })
                    .unwrap_or(0);
                return true;
            }
            RemoteKey::Yellow => {
                app.loop_mode = app.loop_mode.next();
                app.sb_toast = Some((format!("Режим повтора: {}", app.loop_mode.label_ru()), Instant::now()));
                return true;
            } RemoteKey::ChannelUp => { if let Some(ref info) = app.active_watch { if !info.chapters.is_empty() { let pos_secs = app.player.position_secs(); let total = info.chapters.len(); if let Some((idx, ch)) = info.chapters.iter().enumerate().find(|(_, c)| c.start_secs > pos_secs + 1.0) { let _ = app.player.seek_absolute(ch.start_secs); app.last_osd_activity = Instant::now(); app.osd_force_hidden = false; app.sb_toast = Some((format!("Глава {}/{}: {}", idx + 1, total, ch.title), Instant::now())); } } } return true; } RemoteKey::ChannelDown => { if let Some(ref info) = app.active_watch { if !info.chapters.is_empty() { let pos_secs = app.player.position_secs(); let chapters = &info.chapters; let total = chapters.len(); let cur = chapters.iter().rposition(|c| pos_secs >= c.start_secs).unwrap_or(0); let target = if pos_secs - chapters[cur].start_secs > 3.0 { cur } else { cur.saturating_sub(1) }; let ch = &chapters[target]; let _ = app.player.seek_absolute(ch.start_secs); app.last_osd_activity = Instant::now(); app.osd_force_hidden = false; app.sb_toast = Some((format!("Глава {}/{}: {}", target + 1, total, ch.title), Instant::now())); } } return true; }
            #[cfg(feature = "sponsorblock")]
            RemoteKey::Green => {
                if let Some(prev_pos) = app.last_sb_skip_from.take() {
                    let _ = app.player.seek_absolute(prev_pos);
                    app.sb_toast = Some(("SponsorBlock: пропуск отменён".into(), Instant::now()));
                }
                return true;
            }
            RemoteKey::Back if was_osd_visible => {
                app.osd_force_hidden = true;
                app.last_osd_activity = Instant::now()
                    .checked_sub(Duration::from_secs(10))
                    .unwrap_or_else(Instant::now);
                return true;
            }
            RemoteKey::Back | RemoteKey::Stop => {
                app.osd_force_hidden = false;
                app.seek_preview_secs = None;
                app.seek_preview_last_input = None;
                save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                apply_watched_progress(&app.store, &mut app.feed);
                if let Some(ref mut ch) = app.active_channel {
                    for sh in &mut ch.shelves {
                        apply_progress_to_items(&app.store, &mut sh.items);
                    }
                }
                if let Some(ref mut pl) = app.active_playlist {
                    apply_progress_to_items(&app.store, &mut pl.items);
                }
                let pos_secs = app.player.position_secs();
                if app.store.auth_tokens.is_some() && pos_secs > 2.0 {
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
                                let _ = it.report_watchtime(&url, &vid_id, &cpn, st, pos_secs, pos_secs, len, rt, "paused", true);
                            });
                        }
                    }
                }
                let _ = app.player.stop();
                app.audio_only = false;
                app.player.set_audio_only(false);
                let _ = app.player.set_video_area(0, 0, 1920, 1080);
                app.active_watch = None;
                app.active_video_id.clear();
                app.active_panel = PlayerPanel::None;
                app.show_up_next = false;
                app.autoplay_started = None;
                #[cfg(feature = "sponsorblock")]
                {
                    app.sb_prompt_seg = None;
                    app.sb_prompt_shown_at = None;
                    app.sb_prompt_dismissed_uuid = None;
                    if app.sb_muted_active {
                        let _ = app.player.set_muted(false);
                        app.sb_muted_active = false;
                    }
                }
                app.nav.pop_screen();
                return true;
            }
            RemoteKey::Select => {
                if let FocusZone::PlayerControls { button } = app.nav.focus {
                    match button {
                    0 => {
                        if let Some(cid) = app.active_watch.as_ref().and_then(|w| w.channel_id.clone()) {
                            save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                            let _ = app.player.stop();
                            app.active_watch = None;
                            app.active_video_id.clear();
                            app.audio_only = false;
                            app.player.set_audio_only(false);
                            let _ = app.player.set_video_area(0, 0, 1920, 1080);
                            app.sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                            app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                            let req_gen = app.channel_req_gen;
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            std::thread::spawn(move || {
                                let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                            });
                        } else {
                            app.sb_toast = Some(("ID канала недоступен".into(), Instant::now()));
                        }
                    }
                    1 => { app.active_panel = PlayerPanel::Description; app.panel_idx = 0; }
                    2 => {
                        if let Some(cid) = app.active_watch.as_ref().and_then(|w| w.channel_id.clone()) {
                            let ch_name = app.active_watch.as_ref().map(|w| w.channel_name.clone()).unwrap_or_default();
                            let subbed = app.store.toggle_subscribe(&cid, &ch_name);
                            let it = app.innertube.clone();
                            let cid_clone = cid.clone();
                            std::thread::spawn(move || { let _ = it.toggle_subscribe(&cid_clone, subbed); });
                            app.sb_toast = Some((if subbed { "Вы подписались на канал" } else { "Подписка отменена" }.into(), Instant::now()));
                        } else {
                            app.sb_toast = Some(("ID канала недоступен".into(), Instant::now()));
                        }
                    }
                    3 => {
                        if let Some(prev_entry) = app.store.history.get(1).cloned() {
                            save_current_watch_progress(&mut app.store, &app.active_video_item, &app.active_watch, &app.player);
                            start_video_watch(
                                &prev_entry.video, true, &mut app.nav, &mut app.active_video_id,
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
                    4 => { let _ = app.player.toggle_play_pause(); }
                    5 => {
                        if let Some(next_item) = advance_queue(&app.watch_queue, &mut app.watch_queue_idx, app.loop_mode) {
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
                    6 => {
                        if app.store.auth_tokens.is_none() {
                            app.sb_toast = Some(("Войдите в аккаунт Google для оценки видео".into(), Instant::now()));
                        } else if let Some(item) = app.active_video_item.clone() {
                            let liked = app.store.toggle_like(item.clone());
                            if liked {
                                app.is_disliked = false;
                            }
                            spawn_rate(&app.innertube, item.video_id, if liked { "like" } else { "none" });
                            app.sb_toast = Some((if liked { "Отмечено «Нравится»" } else { "Отметка «Нравится» снята" }.into(), Instant::now()));
                        }
                    }
                    7 => {
                        if app.store.auth_tokens.is_none() {
                            app.sb_toast = Some(("Войдите в аккаунт Google для оценки видео".into(), Instant::now()));
                        } else if let Some(item) = app.active_video_item.clone() {
                            app.is_disliked = !app.is_disliked;
                            if app.is_disliked && app.store.is_liked(&item.video_id) {
                                let _ = app.store.toggle_like(item.clone());
                            }
                            spawn_rate(&app.innertube, item.video_id, if app.is_disliked { "dislike" } else { "none" });
                            app.sb_toast = Some((if app.is_disliked { "Отмечено «Не нравится»" } else { "Оценка снята" }.into(), Instant::now()));
                        }
                    }
                    8 => {
                        let is_live = app.active_watch.as_ref().map(|w| w.is_live).unwrap_or(false);
                        app.active_panel = if is_live { PlayerPanel::LiveChat } else { PlayerPanel::Comments };
                        app.panel_idx = 0;
                    }
                    9 => {
                        app.subtitles_enabled = !app.subtitles_enabled;
                        if app.subtitles_enabled {
                            if let Some(ref info) = app.active_watch {
                                if info.captions.is_empty() {
                                    app.subtitles_enabled = false;
                                    app.sb_toast = Some(("Субтитры недоступны".into(), Instant::now()));
                                } else {
                                    if app.active_caption_idx.is_none() {
                                        let ci = info.captions.iter().position(|c| c.language_code.starts_with("ru"))
                                            .or_else(|| info.captions.iter().position(|c| c.language_code.starts_with("en")))
                                            .unwrap_or(0);
                                        app.active_caption_idx = Some(ci);
                                    }
                                    if app.subtitles_data.is_none() {
                                        if let Some(ci) = app.active_caption_idx {
                                            if let Some(track) = info.captions.get(ci) {
                                                spawn_fetch_subtitles(&app.http, track, &track.language_code, &app.active_video_id, &app.msg_tx);
                                            }
                                        }
                                    }
                                }
                            } else {
                                app.subtitles_enabled = false;
                                app.sb_toast = Some(("Субтитры недоступны".into(), Instant::now()));
                            }
                        }
                    }
                    10 => {
                        if let Some(item) = app.active_video_item.clone() {
                            let added = app.store.toggle_watch_later(item.clone());
                            let it = app.innertube.clone();
                            let vid = item.video_id.clone();
                            std::thread::spawn(move || {
                                if added { let _ = it.add_to_watch_later(&vid); } else { let _ = it.remove_from_watch_later(&vid); }
                            });
                            app.sb_toast = Some((if added { "Добавлено в «Смотреть позже»" } else { "Удалено из «Смотреть позже»" }.into(), Instant::now()));
                        }
                    }
                    11 => { app.active_panel = PlayerPanel::Settings; app.panel_idx = 0; }
                    _ => {}
             
                    }
                    return true;
                }
            }
            _ => {}
        }
    }

    if app.nav.screen == ActiveScreen::Browse(NavSection::Search) && key == RemoteKey::Yellow {
        let pos = SearchFilter::ALL.iter().position(|&f| f == app.search_filter).unwrap_or(0);
        app.search_filter = SearchFilter::ALL[(pos + 1) % SearchFilter::ALL.len()];
        if !app.search_query.trim().is_empty() {
            app.feed_loading = true;
            spawn_search(&app.innertube, app.search_query.trim().to_string(), app.search_filter, &app.msg_tx);
        }
        return true;
    }

    if key == RemoteKey::Select {
        if app.feed.shelves.is_empty()
            && app.feed_error.is_some()
            && matches!(app.nav.screen, ActiveScreen::Browse(_))
            && matches!(app.nav.focus, FocusZone::ShelfCard { .. })
        {
            app.feed_loading = true;
            app.feed_error = None;
            spawn_browse_section(&app.innertube, app.nav.active_section, None, &app.msg_tx);
            return true;
        }
        match app.nav.focus {
            FocusZone::ShelfCard { shelf, card } => {
                if let Some(item) = app.feed.shelves.get(shelf).and_then(|s| s.items.get(card)).cloned() {
                    if item.video_id.starts_with("ch:") {
                        if let Some(cid) = item.channel_id.clone().or_else(|| item.video_id.strip_prefix("ch:").map(str::to_string)) {
                            app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                            let req_gen = app.channel_req_gen;
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            std::thread::spawn(move || {
                                let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                            });
                            app.sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                        }
                        return true;
                    }
                    if item.is_mix || item.playlist_id.is_some() {
                        if let Some(pid) = item.playlist_id.clone() {
                            let seed_vid = if item.video_id.len() == 11 { Some(item.video_id.clone()) } else { None };
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            std::thread::spawn(move || {
                                let res = it.browse_playlist_with_seed(&pid, seed_vid.as_deref()).map_err(|e| e.to_string());
                                let _ = tx.send(AsyncMsg::PlaylistLoaded(seed_vid, res));
                            });
                            return true;
                        }
                    }
                    if item.is_short || app.nav.active_section == NavSection::Shorts {
                        let shelf_items = app.feed.shelves.get(shelf).map(|s| s.items.clone());
                        sync_shorts_context(
                            &mut app.shorts_items,
                            &mut app.shorts_idx,
                            &mut app.shorts_continuation,
                            &item,
                            shelf_items.as_deref(),
                            app.nav.active_section == NavSection::Shorts,
                        );
                        let _ = app.player.set_video_area(656, 0, 608, 1080);
                        app.nav.push_screen(ActiveScreen::ShortsPlayer);
                        app.nav.focus = FocusZone::PlayerControls { button: 0 };
                        start_video_watch(
                            &item, false, &mut app.nav, &mut app.active_video_id,
                            &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                            &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                            &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                            &mut app.preloaded_watch, &app.preload_gen,
                            #[cfg(feature = "sponsorblock")] &app.sb_client,
                            #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                            #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                        );
                        return true;
                    }
                    app.watch_queue.clear();
                    app.watch_queue_idx = 0;
                    start_video_watch(
                        &item, true, &mut app.nav, &mut app.active_video_id,
                        &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                        &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                        &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                            &mut app.preloaded_watch, &app.preload_gen,
                        #[cfg(feature = "sponsorblock")] &app.sb_client,
                        #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                        #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                    );
                    return true;
                }
            }
            FocusZone::SearchResult { index } => {
                if let Some(item) = app.feed.shelves.first().and_then(|s| s.items.get(index)).cloned() {
                    if item.video_id.starts_with("ch:") {
                        if let Some(cid) = item.channel_id.clone().or_else(|| item.video_id.strip_prefix("ch:").map(str::to_string)) {
                            app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                            let req_gen = app.channel_req_gen;
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            std::thread::spawn(move || {
                                let res = it.browse_channel(&cid, None).map_err(|e| e.to_string());
                                let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                            });
                            app.sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                        }
                        return true;
                    }
                    if item.is_mix || item.playlist_id.is_some() {
                        if let Some(pid) = item.playlist_id.clone() {
                            let seed_vid = if item.video_id.len() == 11 { Some(item.video_id.clone()) } else { None };
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            std::thread::spawn(move || {
                                let res = it.browse_playlist_with_seed(&pid, seed_vid.as_deref()).map_err(|e| e.to_string());
                                let _ = tx.send(AsyncMsg::PlaylistLoaded(seed_vid, res));
                            });
                            return true;
                        }
                    }
                    if item.is_short {
                        let search_items = app.feed.shelves.first().map(|s| s.items.clone());
                        sync_shorts_context(
                            &mut app.shorts_items,
                            &mut app.shorts_idx,
                            &mut app.shorts_continuation,
                            &item,
                            search_items.as_deref(),
                            false,
                        );
                        let _ = app.player.set_video_area(656, 0, 608, 1080);
                        app.nav.push_screen(ActiveScreen::ShortsPlayer);
                        app.nav.focus = FocusZone::PlayerControls { button: 0 };
                        start_video_watch(
                            &item, false, &mut app.nav, &mut app.active_video_id,
                            &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                            &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                            &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                            &mut app.preloaded_watch, &app.preload_gen,
                            #[cfg(feature = "sponsorblock")] &app.sb_client,
                            #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                            #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                        );
                        return true;
                    }
                    app.watch_queue.clear();
                    app.watch_queue_idx = 0;
                    start_video_watch(
                        &item, true, &mut app.nav, &mut app.active_video_id,
                        &mut app.active_video_item, &mut app.active_watch, &mut app.player,
                        &mut app.subtitles_data, &mut app.comments, &mut app.live_chat,
                        &mut app.live_chat_token, &app.innertube, &app.msg_tx,
                            &mut app.preloaded_watch, &app.preload_gen,
                        #[cfg(feature = "sponsorblock")] &app.sb_client,
                        #[cfg(feature = "sponsorblock")] &mut app.sb_segments,
                        #[cfg(feature = "sponsorblock")] &app.cfg.sponsorblock,
                    );
                    return true;
                }
            }
            FocusZone::CategoryChips { index } => {
                if app.nav.active_section == NavSection::Subscriptions {
                    if let Some(ch) = app.feed.subscribed_channels.get(index).cloned() {
                        app.channel_req_gen = app.channel_req_gen.wrapping_add(1);
                        let req_gen = app.channel_req_gen;
                        let it = app.innertube.clone();
                        let tx = app.msg_tx.clone();
                        std::thread::spawn(move || {
                            let res = it.browse_channel(&ch.channel_id, None).map_err(|e| e.to_string());
                            let _ = tx.send(AsyncMsg::ChannelLoaded(req_gen, res));
                        });
                        app.sb_toast = Some(("Открытие канала...".into(), Instant::now()));
                    }
                    return true;
                }
                app.nav.selected_chip = index;
                app.nav.reset_feed_scroll();
                if let Some(chip) = app.feed.chips.get(index).cloned() {
                    app.feed_loading = true;
                    app.feed_error = None;
                    if let Some(params) = chip.browse_params {
                        spawn_browse_section(&app.innertube, app.nav.active_section, Some(params), &app.msg_tx);
                    } else if index == 0 {
                        spawn_browse_section(&app.innertube, app.nav.active_section, None, &app.msg_tx);
                    } else {
                        spawn_search(&app.innertube, chip.title, SearchFilter::All, &app.msg_tx);
                    }
                }
                return true;
            }
            FocusZone::SearchKeyboard { row, col } => {
                handle_keyboard_select(
                    &mut app.nav, &mut app.search_query, app.search_filter, row, col,
                    &mut app.store, &app.innertube, &app.bg_pool, &app.msg_tx,
                );
                return true;
            }
            FocusZone::SearchFilter { index } => {
                if let Some(&f) = SearchFilter::ALL.get(index) {
                    app.search_filter = f;
                    if !app.search_query.trim().is_empty() {
                        app.feed_loading = true;
                        app.feed_error = None;
                        spawn_search(&app.innertube, app.search_query.trim().to_string(), app.search_filter, &app.msg_tx);
                    }
                    app.sb_toast = Some((format!("Фильтр поиска: {}", f.label_ru()), Instant::now()));
                }
                return true;
            }
            FocusZone::SearchSuggestion { index } => {
                if let Some(sug) = app.search_suggestions.get(index).cloned() {
                    app.search_query = sug.clone();
                    app.store.record_search(&sug);
                    app.feed_loading = true;
                    app.feed_error = None;
                    spawn_search(&app.innertube, sug, app.search_filter, &app.msg_tx);
                    app.nav.focus = FocusZone::SearchResult { index: 0 };
                }
                return true;
            }
            FocusZone::SettingsList { index } => {
                if app.nav.settings_tab == 1 {
                    match index {
                        0 => app.cfg.anim_ui = !app.cfg.anim_ui,
                        1 => app.cfg.anim_player_osd = !app.cfg.anim_player_osd,
                        2 => app.cfg.anim_subtitles = !app.cfg.anim_subtitles,
                        3 => app.cfg.anim_panels = !app.cfg.anim_panels,
                        4 => app.cfg.anim_focus = !app.cfg.anim_focus,
                        _ => {}
                    }
                    let _ = app.cfg.save(&app.cfg_path);
                    return true;
                }
                if app.nav.settings_tab == 2 {
                    if index == 0 {
                        app.cfg.sponsorblock.enabled = !app.cfg.sponsorblock.enabled;
                        let st = if app.cfg.sponsorblock.enabled { "Включён" } else { "Выключен" };
                        rusttube_core::rt_info!("sponsorblock", "settings enabled={}", app.cfg.sponsorblock.enabled);
                        app.sb_toast = Some((format!("SponsorBlock: {}", st), Instant::now()));
                    } else if index == 1 {
                        app.cfg.sponsorblock.show_seekbar_markers = !app.cfg.sponsorblock.show_seekbar_markers;
                        let st = if app.cfg.sponsorblock.show_seekbar_markers { "Вкл" } else { "Выкл" };
                        app.sb_toast = Some((format!("Маркеры SponsorBlock: {}", st), Instant::now()));
                    } else if index == 2 {
                        app.cfg.sponsorblock.show_skip_toast = !app.cfg.sponsorblock.show_skip_toast;
                        let st = if app.cfg.sponsorblock.show_skip_toast { "Вкл" } else { "Выкл" };
                        app.sb_toast = Some((format!("Уведомления SponsorBlock: {}", st), Instant::now()));
                    } else if let Some(&(cat, label, _)) = SB_CATS.get(index - 3) {
                        let cur = app.cfg.sponsorblock.categories.get(cat).copied().unwrap_or(rusttube_core::config::SponsorAction::Off);
                        let next = cur.next();
                        app.cfg.sponsorblock.categories.insert(cat.to_string(), next);
                        rusttube_core::rt_info!("sponsorblock", "settings category {} -> {}", cat, next.as_str());
                        app.sb_toast = Some((format!("{}: {}", label, next.label_ru()), Instant::now()));
                    }
                    let _ = app.cfg.save(&app.cfg_path);
                    return true;
                }
                match index {
                    0 => {
                        app.nav.push_screen(ActiveScreen::AccountPicker);
                    }
                    1 => {
                        app.cfg.sponsorblock.enabled = !app.cfg.sponsorblock.enabled;
                        let _ = app.cfg.save(&app.cfg_path);
                    }
                    2 => {
                        app.sb_toast = Some((
                            "Блокировка рекламы в InnerTube всегда активна".into(),
                            Instant::now(),
                        ));
                    }
                    3 => {
                        let pos = QUALITIES.iter().position(|&h| h == app.cfg.max_video_height).unwrap_or(0);
                        app.cfg.max_video_height = QUALITIES[(pos + 1) % QUALITIES.len()];
                        app.player.set_playback_profile(app.cfg.playback_profile());
                        let _ = app.cfg.save(&app.cfg_path);
                        let lbl = if app.cfg.max_video_height == 0 { "Авто".to_string() } else { format!("{}p", app.cfg.max_video_height) };
                        app.sb_toast = Some((format!("Качество видео: {}", lbl), Instant::now()));
                    }
                    4 => {
                        app.cfg.subtitles.enabled_by_default = !app.cfg.subtitles.enabled_by_default;
                        app.subtitles_enabled = app.cfg.subtitles.enabled_by_default;
                        let _ = app.cfg.save(&app.cfg_path);
                    }
                    5 => {
                        app.cfg.language = if app.cfg.language == Language::Ru { Language::En } else { Language::Ru };
                        app.cfg.region_code = if app.cfg.language == Language::Ru { "RU".into() } else { "US".into() };
                        app.innertube.set_locale(app.cfg.language, &app.cfg.region_code);
                        let _ = app.cfg.save(&app.cfg_path);
                        spawn_browse_section(&app.innertube, NavSection::Home, None, &app.msg_tx);
                        app.sb_toast = Some(("Язык обновлён".into(), Instant::now()));
                    }
                    6 => {
                        app.cfg.autoplay_next = !app.cfg.autoplay_next;
                        let _ = app.cfg.save(&app.cfg_path);
                    }
                    7 => {
                        app.store.clear_history();
                        app.sb_toast = Some(("История просмотра очищена".into(), Instant::now()));
                    }
                    8 => {
                        if app.store.auth_tokens.is_some() {
                            app.store.sign_out();
                            app.innertube.set_access_token(None);
                            app.innertube.set_refresh_token(None);
                            app.sb_toast = Some(("Выход из аккаунта выполнен".into(), Instant::now()));
                        }
                    }
                    9 => {
                        if app.web_remote_server.is_none() {
                            let tx_rem = app.msg_tx.clone();
                            if let Ok(srv) = devmode::LocalPairingServer::start_with_remote(move |cmd| {
                                let _ = tx_rem.send(AsyncMsg::RemoteCmd(cmd));
                            }) {
                                app.web_remote_server = Some(srv);
                            }
                        }
                        if let Some(ref srv) = app.web_remote_server {
                            let status_text = if app.cfg.devmode_renew_url.is_empty() {
                                "Ожидание ссылки с телефона...".into()
                            } else {
                                "Ссылка уже сохранена — продлеваем...".into()
                            };
                            app.devmode_modal_info = Some(DevModeModalInfo {
                                local_url: srv.local_url.clone(),
                                status_text,
                                is_web_remote: false,
                            });
                            if !app.cfg.devmode_renew_url.is_empty() {
                                let http_dm = app.http.clone();
                                let url_dm = app.cfg.devmode_renew_url.clone();
                                let tx_r = app.msg_tx.clone();
                                std::thread::spawn(move || {
                                    let res = devmode::renew_session(&http_dm, &url_dm);
                                    let _ = tx_r.send(AsyncMsg::DevModeRenewed(res));
                                });
                            }
                        } else {
                            app.sb_toast = Some(("Не удалось запустить локальный HTTP-сервер".into(), Instant::now()));
                        }
                    }
                    10 => {
                        app.lounge_modal_info = Some(LoungeModalInfo {
                            formatted_code: String::new(),
                            status_text: "Запрос ТВ-кода у YouTube...".into(),
                        });
                        let http_lg = app.http.clone();
                        let sid_lg = app.cfg.lounge_screen_id.clone();
                        let tx_lg = app.msg_tx.clone();
                        std::thread::spawn(move || {
                            let res = lounge::request_pairing(&http_lg, &sid_lg, "RustTube (webOS)")
                                .map_err(|e| e.to_string());
                            let _ = tx_lg.send(AsyncMsg::LoungePairingReady(res));
                        });
                    }
                    11 => {
                        app.cfg.web_remote_enabled = !app.cfg.web_remote_enabled;
                        let _ = app.cfg.save(&app.cfg_path);
                        if !app.cfg.web_remote_enabled {
                            app.web_remote_server = None;
                            app.devmode_modal_info = None;
                            app.sb_toast = Some(("Веб-пульт выключен".into(), Instant::now()));
                        } else {
                            if app.web_remote_server.is_none() {
                                let tx_rem = app.msg_tx.clone();
                                if let Ok(srv) = devmode::LocalPairingServer::start_with_remote(move |cmd| {
                                    let _ = tx_rem.send(AsyncMsg::RemoteCmd(cmd));
                                }) {
                                    app.web_remote_server = Some(srv);
                                }
                            }
                            if let Some(ref srv) = app.web_remote_server {
                                app.devmode_modal_info = Some(DevModeModalInfo {
                                    local_url: srv.local_url.clone(),
                                    status_text: "Откройте адрес на телефоне в той же Wi-Fi сети".into(),
                                    is_web_remote: true,
                                });
                            } else {
                                app.sb_toast = Some(("Не удалось запустить веб-пульт".into(), Instant::now()));
                            }
                        }
                    }
                    12 => {
                        app.cfg.abr_enabled = !app.cfg.abr_enabled;
                        let _ = app.cfg.save(&app.cfg_path);
                        app.sb_toast = Some((format!("Адаптивное качество (ABR): {}", if app.cfg.abr_enabled { "Вкл" } else { "Выкл" }), Instant::now()));
                    }
                    13 => {
                        app.cfg.ryd_enabled = !app.cfg.ryd_enabled;
                        let _ = app.cfg.save(&app.cfg_path);
                        app.sb_toast = Some((format!("Return YouTube Dislike: {}", if app.cfg.ryd_enabled { "Вкл" } else { "Выкл" }), Instant::now()));
                    }
                    14 => {
                        app.cfg.dearrow_enabled = !app.cfg.dearrow_enabled;
                        let _ = app.cfg.save(&app.cfg_path);
                        app.sb_toast = Some((format!("DeArrow: {}", if app.cfg.dearrow_enabled { "Вкл" } else { "Выкл" }), Instant::now()));
                    }
                    15 => {
                        app.cfg.preferred_codec = app.cfg.preferred_codec.next();
                        app.player.set_playback_profile(app.cfg.playback_profile());
                        let _ = app.cfg.save(&app.cfg_path);
                        app.sb_toast = Some((format!("Кодек видео: {}", app.cfg.preferred_codec.label_ru()), Instant::now()));
                    }
                    16 => {
                        app.cfg.max_video_fps = if app.cfg.max_video_fps <= 30 { 60 } else { 30 };
                        app.player.set_playback_profile(app.cfg.playback_profile());
                        let _ = app.cfg.save(&app.cfg_path);
                        app.sb_toast = Some((format!("Макс. частота кадров: {} fps", app.cfg.max_video_fps), Instant::now()));
                    }
                    17 => {
                        let pos = SPEEDS.iter().position(|&s| (s - app.cfg.default_playback_speed).abs() < 0.01).unwrap_or(3);
                        app.cfg.default_playback_speed = SPEEDS[(pos + 1) % SPEEDS.len()];
                        let _ = app.player.set_speed(app.cfg.default_playback_speed);
                        let _ = app.cfg.save(&app.cfg_path);
                        app.sb_toast = Some((format!("Скорость по умолчанию: {}x", app.cfg.default_playback_speed), Instant::now()));
                    }
                    18 => {
                        const SUB_LANGS: [&str; 7] = ["ru", "en", "uk", "de", "es", "fr", "ja"];
                        let pos = SUB_LANGS.iter().position(|&l| l.eq_ignore_ascii_case(&app.cfg.subtitles.preferred_language)).unwrap_or(0);
                        app.cfg.subtitles.preferred_language = SUB_LANGS[(pos + 1) % SUB_LANGS.len()].to_string();
                        let _ = app.cfg.save(&app.cfg_path);
                        app.sb_toast = Some((format!("Язык субтитров: {}", app.cfg.subtitles.preferred_language.to_uppercase()), Instant::now()));
                    }
                    _ => {}
                }
                return true;
            }
            _ => {}
        }
    }

    let counts: Vec<usize> = app.feed.shelves.iter().map(|s| s.items.len()).collect();
    let prev = app.nav.active_section;
    let chip_or_sug_count = if app.nav.screen == ActiveScreen::Browse(NavSection::Search) {
        app.search_suggestions.len().min(5)
    } else if app.nav.active_section == NavSection::Subscriptions && !app.feed.subscribed_channels.is_empty() {
        app.feed.subscribed_channels.len().min(16)
    } else {
        app.feed.chips.len()
    };
    app.nav.handle_key(key, chip_or_sug_count, &counts, 9);
    if app.nav.active_section != prev && app.nav.active_section != NavSection::Search && app.nav.active_section != NavSection::Settings {
        app.thumb_loader.clear_pending(&mut app.queued_thumbs);
        app.feed.shelves.clear();
        app.feed.chips.clear();
        app.feed.subscribed_channels.clear();
        app.feed.continuation_token = None;
        app.shelf_continuation_inflight.clear();
        app.feed_loading = true;
        app.feed_error = None;
        spawn_browse_section(&app.innertube, app.nav.active_section, None, &app.msg_tx);
    }
    if let FocusZone::ShelfCard { shelf, card } = app.nav.focus {
        if app.nav.screen == ActiveScreen::Browse(NavSection::Shorts) {
            if let ShortsGridPagination::FetchSequence(tok) = select_shorts_grid_pagination(
                app.nav.screen,
                shelf,
                card,
                app.shorts_cont_inflight,
                app.shorts_continuation.as_deref(),
                &app.feed,
            ) {
                app.shorts_cont_inflight = true;
                if let Some(s) = app.feed.shelves.get_mut(shelf) {
                    s.continuation_token = None;
                }
                app.feed.continuation_token = None;
                spawn_shorts_continuation(&app.innertube, &tok, &app.msg_tx);
            }
        } else {
            if !app.shelf_continuation_inflight.contains(&shelf) {
                if let Some(s) = app.feed.shelves.get_mut(shelf) {
                    if card + 4 >= s.items.len() {
                        if let Some(tok) = s.continuation_token.take() {
                            app.shelf_continuation_inflight.insert(shelf);
                            let it = app.innertube.clone();
                            let tx = app.msg_tx.clone();
                            std::thread::spawn(move || {
                                let res = it.browse_continuation(&tok).map_err(|e| e.to_string());
                                let _ = tx.send(AsyncMsg::ShelfContinuationLoaded(shelf, res));
                            });
                        }
                    }
                }
            }
            if !app.continuation_inflight && shelf + 2 >= app.feed.shelves.len() {
                if let Some(tok) = app.feed.continuation_token.take() {
                    app.continuation_inflight = true;
                    let it = app.innertube.clone();
                    let tx = app.msg_tx.clone();
                    std::thread::spawn(move || {
                        let res = it.browse_continuation(&tok).map_err(|e| e.to_string());
                        let _ = tx.send(AsyncMsg::ContinuationLoaded(res));
                    });
                }
            }
        }
    } else if let FocusZone::SearchResult { index } = app.nav.focus {
        let total = app.feed.shelves.first().map(|s| s.items.len()).unwrap_or(0);
        if !app.continuation_inflight && total > 0 && index + 4 >= total {
            if let Some(tok) = app.feed.continuation_token.take() {
                app.continuation_inflight = true;
                let it = app.innertube.clone();
                let tx = app.msg_tx.clone();
                std::thread::spawn(move || {
                    let res = it.search_continuation(&tok).map_err(|e| e.to_string());
                    let _ = tx.send(AsyncMsg::ContinuationLoaded(res));
                });
            }
        }
    }
    true
}
