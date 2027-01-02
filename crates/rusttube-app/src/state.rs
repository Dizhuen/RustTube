use crate::*;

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
    CommentsLoaded(String, Vec<CommentItem>, Option<String>, bool),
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
    WatchDetailsReady(String, rusttube_innertube::NextDetails, Option<String>, Option<String>),
    AccountSynced(HashMap<String, String>, HashSet<String>),
    ShortsContinuationLoaded(Result<(Vec<VideoItem>, Option<String>), String>),
}

pub(crate) struct AppState {
    pub(crate) cfg_path: PathBuf,
    pub(crate) cfg: AppConfig,
    pub(crate) store: UserStore,
    pub(crate) http: Arc<dyn HttpClient>,
    pub(crate) innertube: Arc<InnerTubeClient>,
    #[cfg(feature = "sponsorblock")]
    pub(crate) sb_client: Arc<SponsorBlockClient>,
    pub(crate) gles: Option<Gles2Renderer>,
    pub(crate) nav: NavigationState,
    pub(crate) msg_tx: mpsc::Sender<AsyncMsg>,
    pub(crate) queued_thumbs: HashSet<String>,
    pub(crate) thumb_loader: ThumbnailLoader,
    pub(crate) bg_pool: BgTaskPool,
    pub(crate) feed: FeedPage,
    pub(crate) feed_loading: bool,
    pub(crate) feed_error: Option<String>,
    pub(crate) continuation_inflight: bool,
    pub(crate) shelf_continuation_inflight: HashSet<usize>,
    pub(crate) search_query: String,
    pub(crate) search_suggestions: Vec<String>,
    pub(crate) search_filter: SearchFilter,
    pub(crate) active_watch: Option<PlaybackInfo>,
    pub(crate) active_video_item: Option<VideoItem>,
    pub(crate) active_video_id: String,
    pub(crate) watch_queue: Vec<VideoItem>,
    pub(crate) watch_queue_idx: usize,
    pub(crate) player: PlayerController,
    pub(crate) needs_redraw: bool,
    pub(crate) active_panel: PlayerPanel,
    pub(crate) panel_idx: usize,
    pub(crate) last_settings_idx: usize,
    pub(crate) loop_mode: LoopMode,
    pub(crate) active_caption_idx: Option<usize>,
    pub(crate) active_audio_idx: usize,
    pub(crate) audio_quality_idx: usize,
    pub(crate) comments: Vec<CommentItem>,
    pub(crate) comments_next_token: Option<String>,
    pub(crate) comments_inflight: bool,
    pub(crate) live_chat: Vec<LiveChatMessage>,
    pub(crate) live_chat_token: Option<String>,
    pub(crate) last_chat_poll: Instant,
    pub(crate) show_up_next: bool,
    pub(crate) up_next_idx: usize,
    pub(crate) autoplay_started: Option<Instant>,
    pub(crate) autoplay_next_item: Option<VideoItem>,
    pub(crate) autoplay_dismissed_for_vid: Option<String>,
    pub(crate) autoplay_focus_btn: usize,
    pub(crate) active_channel: Option<ChannelPage>,
    pub(crate) channel_tab: usize,
    pub(crate) channel_cont_inflight: bool,
    pub(crate) active_playlist: Option<Playlist>,
    pub(crate) playlist_idx: usize,
    pub(crate) playlist_action_focus: Option<usize>,
    pub(crate) playlist_cont_inflight: bool,
    pub(crate) channel_req_gen: u32,
    pub(crate) pending_lounge_start: Option<(String, f64)>,
    pub(crate) last_seek_at: Instant,
    pub(crate) shorts_items: Vec<VideoItem>,
    pub(crate) shorts_idx: usize,
    pub(crate) shorts_continuation: Option<String>,
    pub(crate) shorts_cont_inflight: bool,
    #[cfg(feature = "sponsorblock")]
    pub(crate) sb_engine: SponsorBlockEngine,
    #[cfg(feature = "sponsorblock")]
    pub(crate) sb_segments: Vec<SponsorSegment>,
    #[cfg(feature = "sponsorblock")]
    pub(crate) last_sb_skip_from: Option<f64>,
    #[cfg(feature = "sponsorblock")]
    pub(crate) sb_prompt_seg: Option<SponsorSegment>,
    #[cfg(feature = "sponsorblock")]
    pub(crate) sb_prompt_shown_at: Option<Instant>,
    #[cfg(feature = "sponsorblock")]
    pub(crate) sb_prompt_dismissed_uuid: Option<String>,
    #[cfg(feature = "sponsorblock")]
    pub(crate) sb_muted_active: bool,
    pub(crate) sb_toast: Option<(String, Instant)>,
    pub(crate) subtitles_data: Option<SubtitleTrackData>,
    pub(crate) subtitles_enabled: bool,
    pub(crate) last_osd_activity: Instant,
    pub(crate) osd_force_hidden: bool,
    pub(crate) last_progress_save: Instant,
    pub(crate) device_code_prompt: Option<DeviceCodePrompt>,
    pub(crate) device_code_cancel: Option<Arc<AtomicBool>>,
    pub(crate) device_code_inflight: bool,
    pub(crate) current_cpn: String,
    pub(crate) playback_started_at: Instant,
    pub(crate) first_watchtime_sent: bool,
    pub(crate) last_watchtime_pos: f64,
    pub(crate) last_watchtime_sent: Instant,
    pub(crate) is_disliked: bool,
    pub(crate) stream_403_retries: u8,
    pub(crate) failed_403_profiles: Vec<String>,
    pub(crate) stream_403_resume_secs: Option<f64>,
    pub(crate) stream_403_refresh_inflight: bool,
    pub(crate) stream_playing_since: Option<Instant>,
    pub(crate) last_tracked_vid: String,
    pub(crate) web_remote_server: Option<devmode::LocalPairingServer>,
    pub(crate) devmode_modal_info: Option<DevModeModalInfo>,
    pub(crate) last_devmode_renew: Instant,
    pub(crate) lounge_modal_info: Option<LoungeModalInfo>,
    pub(crate) _lounge_listener: Option<LoungeListener>,
    pub(crate) abr_ctrl: AbrController,
    pub(crate) storyboard_sheets: HashMap<String, rusttube_core::jpeg::RgbaImage>,
    pub(crate) storyboard_inflight: HashSet<String>,
    pub(crate) storyboard_failed: HashMap<String, Instant>,
    pub(crate) last_storyboard_key: Option<(String, u32, u32)>,
    pub(crate) storyboard_preview_ready: bool,
    pub(crate) seek_preview_secs: Option<f64>,
    pub(crate) seek_preview_last_input: Option<Instant>,
    pub(crate) preloaded_watch: Option<PreloadedWatch>,
    pub(crate) preload_gen: Arc<AtomicU32>,
    pub(crate) preload_inflight_vid: Option<String>,
    pub(crate) context_menu: Option<ContextMenuState>,
    pub(crate) ryd_dislikes_text: Option<String>,
    pub(crate) audio_only: bool,
}


pub(crate) fn advance_queue(queue: &[VideoItem], idx: &mut usize, loop_mode: LoopMode) -> Option<VideoItem> {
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn focused_video_card(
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

pub(crate) fn should_prepend_local_library(signed_in: bool, server_shelves_empty: bool) -> bool {
    !signed_in || server_shelves_empty
}

pub(crate) fn merge_subscribed_channels(store: &UserStore, feed: &mut FeedPage) {
    let mut seen: HashSet<String> = feed
        .subscribed_channels
        .iter()
        .map(|c| c.channel_id.clone())
        .collect();
    let mut local: Vec<(&String, &String)> = store.subscribed_channels.iter().collect();
    local.sort_by(|a, b| a.1.cmp(b.1));
    for (cid, name) in local {
        if seen.insert(cid.clone()) {
            feed.subscribed_channels.push(rusttube_core::models::SubscribedChannel {
                channel_id: cid.clone(),
                name: name.clone(),
                avatar_url: None,
            });
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum WatchDigitAction {
    ToggleSubtitles {
        new_enabled: bool,
        caption_idx: Option<usize>,
        toast: &'static str,
    },
    SeekPercent {
        target_secs: f64,
        percent: u8,
    },
    None,
}

pub(crate) fn evaluate_watch_digit_action(
    digit: u8,
    watch: Option<&PlaybackInfo>,
    currently_enabled: bool,
) -> WatchDigitAction {
    if digit == 8 {
        if currently_enabled {
            return WatchDigitAction::ToggleSubtitles {
                new_enabled: false,
                caption_idx: None,
                toast: "Субтитры: Выкл",
            };
        }
        if let Some(info) = watch {
            if info.captions.is_empty() {
                return WatchDigitAction::ToggleSubtitles {
                    new_enabled: false,
                    caption_idx: None,
                    toast: "Субтитры недоступны",
                };
            }
            let ci = info
                .captions
                .iter()
                .position(|c| c.language_code.starts_with("ru"))
                .or_else(|| info.captions.iter().position(|c| c.language_code.starts_with("en")))
                .unwrap_or(0);
            return WatchDigitAction::ToggleSubtitles {
                new_enabled: true,
                caption_idx: Some(ci),
                toast: "Субтитры: Вкл",
            };
        }
        return WatchDigitAction::ToggleSubtitles {
            new_enabled: false,
            caption_idx: None,
            toast: "Субтитры недоступны",
        };
    }
    if digit <= 9 {
        if let Some(info) = watch {
            if !info.is_live && info.length_secs > 1.0 {
                let target_secs = info.length_secs * (digit as f64) / 10.0;
                return WatchDigitAction::SeekPercent {
                    target_secs,
                    percent: digit * 10,
                };
            }
        }
    }
    WatchDigitAction::None
}

#[cfg(test)]
mod p2_app_tests {
    use super::*;
    use rusttube_core::models::CaptionTrack;

    fn sample_playback(with_captions: bool) -> PlaybackInfo {
        PlaybackInfo {
            video_id: "vid12345678".into(),
            title: "Test".into(),
            channel_name: "Chan".into(),
            channel_id: Some("UC123".into()),
            channel_avatar_url: None,
            description: String::new(),
            length_secs: 200.0,
            view_count: None,
            like_count_text: None,
            publish_date: None,
            is_live: false,
            live_info: None,
            video_streams: Vec::new(),
            audio_streams: Vec::new(),
            captions: if with_captions {
                vec![
                    CaptionTrack { language_code: "en".into(), name: "English".into(), base_url: "https://example.com/en".into(), is_auto_generated: false, is_translatable: false },
                    CaptionTrack { language_code: "ru".into(), name: "Русский".into(), base_url: "https://example.com/ru".into(), is_auto_generated: false, is_translatable: false },
                ]
            } else {
                Vec::new()
            },
            chapters: Vec::new(),
            related_videos: Vec::new(),
            mix_playlist_id: None,
            comments_continuation: None,
            stream_user_agent: String::new(),
            stream_profile: String::new(),
            playback_url: None,
            watchtime_url: None,
            tracking_cpn: String::new(),
            storyboard: None,
            is_liked: None,
            is_disliked: None,
            is_subscribed: None,
        }
    }

    #[test]
    fn test_watch_digit_8_toggles_subtitles_and_other_digits_seek() {
        let pb = sample_playback(true);
        // Digit 8 turns subtitles ON and prefers Russian track (index 1)
        assert_eq!(
            evaluate_watch_digit_action(8, Some(&pb), false),
            WatchDigitAction::ToggleSubtitles {
                new_enabled: true,
                caption_idx: Some(1),
                toast: "Субтитры: Вкл",
            }
        );
        // Digit 8 again turns subtitles OFF
        assert_eq!(
            evaluate_watch_digit_action(8, Some(&pb), true),
            WatchDigitAction::ToggleSubtitles {
                new_enabled: false,
                caption_idx: None,
                toast: "Субтитры: Выкл",
            }
        );
        // Digit 8 when no captions available
        let pb_nocap = sample_playback(false);
        assert_eq!(
            evaluate_watch_digit_action(8, Some(&pb_nocap), false),
            WatchDigitAction::ToggleSubtitles {
                new_enabled: false,
                caption_idx: None,
                toast: "Субтитры недоступны",
            }
        );
        // Digit 5 seeks to 50% (100.0s of 200.0s), Digit 9 seeks to 90% (180.0s)
        assert_eq!(
            evaluate_watch_digit_action(5, Some(&pb), false),
            WatchDigitAction::SeekPercent { target_secs: 100.0, percent: 50 }
        );
        assert_eq!(
            evaluate_watch_digit_action(9, Some(&pb), false),
            WatchDigitAction::SeekPercent { target_secs: 180.0, percent: 90 }
        );
    }

    #[test]
    fn test_library_dedup_condition_and_subscriptions_merge() {
        let mut store = UserStore::default();
        store.subscribed_channels.insert("UC_LOCAL".into(), "Локальный канал".into());
        store.subscribed_channels.insert("UC_SERVER".into(), "Серверный канал".into());
        let mut feed = FeedPage {
            chips: Vec::new(),
            shelves: Vec::new(),
            subscribed_channels: vec![rusttube_core::models::SubscribedChannel {
                channel_id: "UC_SERVER".into(),
                name: "Серверный канал".into(),
                avatar_url: Some("https://yt3.ggpht.com/s.jpg".into()),
            }],
            continuation_token: None,
        };
        merge_subscribed_channels(&store, &mut feed);
        assert_eq!(feed.subscribed_channels.len(), 2);
        assert_eq!(feed.subscribed_channels[0].channel_id, "UC_SERVER");
        assert!(feed.subscribed_channels[0].avatar_url.is_some());
        assert_eq!(feed.subscribed_channels[1].channel_id, "UC_LOCAL");
    }

    #[test]
    fn test_should_prepend_local_library_rules() {
        assert!(should_prepend_local_library(false, false));
        assert!(should_prepend_local_library(false, true));
        assert!(should_prepend_local_library(true, true));
        assert!(!should_prepend_local_library(true, false));
    }

    #[test]
    fn test_apply_progress_to_items_preserves_higher_server_progress() {
        let mut store = UserStore::default();
        let v = VideoItem {
            video_id: "vid_srv_hi1".into(),
            title: "Server Progress Test".into(),
            channel_name: "Chan".into(),
            channel_id: None,
            channel_avatar_url: None,
            thumbnail_url: String::new(),
            duration_text: Some("10:00".into()),
            duration_secs: Some(600),
            views_text: None,
            published_text: None,
            is_live: false,
            is_short: false,
            is_mix: false,
            playlist_id: None,
            watched_progress: 0.75,
            badges: Vec::new(),
            feedback_token: None,
        };
        // Local progress is only 15% (90s / 600s) — must NOT overwrite server's 75%.
        store.record_watch(v.clone(), 90.0, 600.0);
        let mut items = vec![v];
        apply_progress_to_items(&store, &mut items);
        assert!(
            (items[0].watched_progress - 0.75).abs() < 0.01,
            "expected server 0.75 preserved, got {}",
            items[0].watched_progress
        );

        // When local progress is higher (90%), local should win.
        store.record_watch(items[0].clone(), 540.0, 600.0);
        apply_progress_to_items(&store, &mut items);
        assert!(
            items[0].watched_progress >= 0.89,
            "expected local 0.90 to advance progress, got {}",
            items[0].watched_progress
        );
    }
}
