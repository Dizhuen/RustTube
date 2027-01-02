//! Modular YouTube TV side panels, Up-Next shelf, Autoplay countdown,
//! Channel Page, Playlist/Mix Viewer, and Shorts Vertical Player UI.
use crate::font_atlas::measure_text;

use crate::icon_atlas::IconKind;
use crate::navigation::{FocusZone, NavigationState};
use crate::renderer::DrawList;
use crate::theme::*;
use rusttube_core::config::AppConfig;
use rusttube_core::models::{
    ChannelPage, CommentItem, LiveChatMessage, LoopMode, PlaybackInfo, Playlist, VideoItem,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerPanel {
    None,
    Quality,
    Speed,
    Captions,
    AudioTrack,
    Chapters,
    Comments,
    LiveChat,
    Description,
    SponsorBlock,
Settings,
AudioQuality,
Loop,
}

impl PlayerPanel {
    pub fn title_ru(self) -> &'static str {
        match self {
            PlayerPanel::None => "",
            PlayerPanel::Quality => "← Качество",
            PlayerPanel::Speed => "← Скорость воспроизведения",
            PlayerPanel::Captions => "← Субтитры",
            PlayerPanel::AudioTrack => "← Звуковая дорожка",
            PlayerPanel::Chapters => "Эпизоды (главы)",
            PlayerPanel::Comments => "Комментарии",
            PlayerPanel::LiveChat => "Чат трансляции",
            PlayerPanel::Description => "Описание и статистика",
            PlayerPanel::SponsorBlock => "← SponsorBlock — категории",
            PlayerPanel::Settings => "Настройки",
            PlayerPanel::AudioQuality => "← Аудио",
            PlayerPanel::Loop => "← Повтор",
        }
    }
}

pub struct PanelData<'a> {
    pub panel: PlayerPanel,
    pub selected_idx: usize,
    pub speed: f32,
    pub loop_mode: LoopMode,
    pub active_caption_idx: Option<usize>,
    pub active_quality_height: u32,
    pub active_audio_idx: usize,
    pub comments: &'a [CommentItem],
    pub live_chat: &'a [LiveChatMessage],
    pub show_up_next: bool,
    pub up_next_idx: usize,
    pub autoplay_countdown: Option<u8>,
    pub backend_name: &'a str,
    pub buffered_secs: f64, pub position_secs: f64,
    pub is_liked: bool,
    pub is_disliked: bool,
    pub is_watch_later: bool,
    pub is_subscribed: bool,
    pub subtitles_enabled: bool,
    pub audio_quality_idx: usize,
    pub audio_only: bool,
    pub ryd_dislikes_text: Option<&'a str>,
    pub autoplay_next_video: Option<&'a VideoItem>,
    pub autoplay_focus_btn: usize,
    pub autoplay_progress: f32,
    pub abr_kbps: u32,
}

pub const SPEEDS: [f32; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
pub const QUALITIES: [u32; 8] = [0, 2160, 1440, 1080, 720, 480, 360, 240];
pub const SB_CATS: [(&str, &str, [u8; 4]); 8] = [
    ("sponsor", "Спонсорская интеграция", [0x00, 0xD4, 0x00, 0xFF]),
    ("selfpromo", "Самореклама", [0xFF, 0xFF, 0x00, 0xFF]),
    ("interaction", "Призыв подписаться / лайк", [0xCC, 0x00, 0xFF, 0xFF]),
    ("intro", "Вступление / Интро", [0x00, 0xFF, 0xFF, 0xFF]),
    ("outro", "Аутро / Конечные заставки", [0x02, 0x02, 0xED, 0xFF]),
    ("preview", "Тизер / Повтор", [0x00, 0x8F, 0xD6, 0xFF]),
    ("music_offtopic", "Немузыкальная часть", [0xFF, 0x99, 0x00, 0xFF]),
    ("filler", "Филлер / Отступление", [0x73, 0x00, 0xFF, 0xFF]),
];

pub fn sponsor_category_label_ru(cat: &str) -> &'static str {
    match cat {
        "sponsor" => "Спонсор",
        "selfpromo" => "Самореклама",
        "interaction" => "Интерактив",
        "intro" => "Интро",
        "outro" => "Аутро",
        "preview" => "Тизер",
        "music_offtopic" => "Немузыкальный фрагмент",
        "filler" => "Филлер",
        _ => "Сегмент",
    }
}

pub fn sponsor_category_color(cat: &str) -> Rgba {
    for &(k, _, col) in &SB_CATS {
        if k == cat {
            return col;
        }
    }
    [0x00, 0xD4, 0x00, 0xFF]
}

fn mul_a_col(c: Rgba, factor: f32) -> Rgba {
    [
        c[0],
        c[1],
        c[2],
        ((c[3] as f32) * factor).round().clamp(0.0, 255.0) as u8,
    ]
}

pub(crate) fn compatible_audio_indices_ui(info: &PlaybackInfo) -> Vec<usize> {
    let aac: Vec<usize> = info
        .audio_streams
        .iter()
        .enumerate()
        .filter(|(_, a)| {
            a.codec.starts_with("mp4a")
                || a.mime_type.contains("mp4a")
                || matches!(a.itag, 139..=141)
        })
        .map(|(i, _)| i)
        .collect();
    if !aac.is_empty() {
        aac
    } else {
        (0..info.audio_streams.len()).collect()
    }
}

pub(crate) fn wrap_two_lines_panel(text: &str, font_size: f32, bold: bool, max_w: f32) -> (String, String) {
    if measure_text(text, font_size, bold) <= max_w {
        return (text.to_string(), String::new());
    }
    let mut split_at = 0usize;
    let mut last_space = 0usize;
    for (idx, ch) in text.char_indices() {
        let end = idx + ch.len_utf8();
        if ch.is_whitespace() {
            last_space = idx;
        }
        if measure_text(&text[..end], font_size, bold) > max_w {
            split_at = if last_space > 0 { last_space } else { idx.max(1) };
            break;
        }
    }
    if split_at == 0 || split_at >= text.len() {
        return (text.to_string(), String::new());
    }
    let line1 = text[..split_at].trim_end().to_string();
    let rest = text[split_at..].trim_start();
    if measure_text(rest, font_size, bold) <= max_w {
        return (line1, rest.to_string());
    }
    let ell_w = measure_text("…", font_size, bold);
    let budget = (max_w - ell_w).max(0.0);
    let mut cut = 0usize;
    for (idx, ch) in rest.char_indices() {
        let end = idx + ch.len_utf8();
        if measure_text(&rest[..end], font_size, bold) > budget {
            break;
        }
        cut = end;
    }
    let trimmed = rest[..cut].trim_end();
    let line2 = format!("{}…", trimmed);
    (line1, line2)
}

pub fn draw_player_panel(
    dl: &mut DrawList,
    info: &PlaybackInfo,
    cfg: &AppConfig,
    pd: &PanelData<'_>,
    slide_t: f32,
    focus_pop: f32,
) {
    if pd.panel == PlayerPanel::None && slide_t <= 0.01 {
        return;
    }
    let t = slide_t.clamp(0.0, 1.0);
    let _ = focus_pop;
    let pw = 600.0;
    let px = 1320.0 + (1.0 - t) * (pw + 24.0);
    if t > 0.02 {
        dl.rect(0.0, 0.0, px.max(0.0), LOGICAL_HEIGHT, mul_a_col([0, 0, 0, 110], t));
    }
    dl.rounded_rect(px, 0.0, pw, LOGICAL_HEIGHT, 0.0, [0x16, 0x16, 0x16, 0xF7], None);
    dl.rounded_rect(px, 0.0, 2.0, LOGICAL_HEIGHT, 0.0, mul_a_col(DIVIDER, t), None);
    let header_title = if pd.panel == PlayerPanel::Chapters && !info.chapters.is_empty() { format!("Эпизоды ({})", info.chapters.len()) } else { pd.panel.title_ru().to_string() }; dl.text(px + 36.0, 52.0, 30.0, TEXT_PRIMARY, true, header_title);
    let hint = match pd.panel {
        PlayerPanel::Description => "Вверх/Вниз выбор • OK канал/таймкод • Назад закрыть",
        PlayerPanel::Comments | PlayerPanel::LiveChat => {
            "Вверх/Вниз прокрутка • Назад закрыть"
        }
        _ => "Вверх/Вниз выбор • OK применить • Назад закрыть",
    };
    dl.text(px + 36.0, 92.0, 18.0, TEXT_SECONDARY, false, hint);

    let start_y = 148.0;
    let row_h = 68.0;

    match pd.panel {
        PlayerPanel::Quality => {
            for (i, &h) in QUALITIES.iter().enumerate() {
                let focused = pd.selected_idx == i;
                let active = pd.active_quality_height == h;
                let label = if h == 0 {
                    "Авто (рекомендуется для webOS 3.5)".to_string()
                } else {
                    format!("{}p ({})", h, cfg.preferred_codec.label_ru())
                };
                draw_panel_row(dl, px + 28.0, start_y + i as f32 * row_h, pw - 56.0, &label, active, focused);
            }
        }
        PlayerPanel::Speed => {
            for (i, &sp) in SPEEDS.iter().enumerate() {
                let focused = pd.selected_idx == i;
                let active = (pd.speed - sp).abs() < 0.01;
                let label = if (sp - 1.0).abs() < 0.01 { "Обычная (1.0x)".to_string() } else { format!("{}x", sp) };
                draw_panel_row(dl, px + 28.0, start_y + i as f32 * row_h, pw - 56.0, &label, active, focused);
            }
        }
        PlayerPanel::Captions => {
            let track_n = info.captions.len().min(6);
            let mut rows: Vec<(String, bool)> = Vec::with_capacity(track_n + 7);
            rows.push(("Выключить субтитры".into(), pd.active_caption_idx.is_none()));
            for (i, track) in info.captions.iter().take(6).enumerate() {
                let suffix = if track.is_auto_generated { " (авто)" } else { "" };
                rows.push((format!("{} [{}]{}", track.name, track.language_code.to_uppercase(), suffix), pd.active_caption_idx == Some(i)));
            }
            rows.push((format!("Размер шрифта: {}%", (cfg.subtitles.font_scale * 100.0).round() as i32), false));
            rows.push((format!("Цвет текста: {}", cfg.subtitles.text_color_name()), false));
            rows.push((format!("Прозрачность текста: {}%", (cfg.subtitles.text_opacity * 100.0).round() as i32), false));
            rows.push((format!("Цвет фона: {}", cfg.subtitles.bg_color_name()), false));
            rows.push((format!("Прозрачность фона: {}%", (cfg.subtitles.bg_opacity * 100.0).round() as i32), false));
            rows.push((format!("Стиль краёв: {}", cfg.subtitles.edge_style_name()), false));
            let scroll = pd.selected_idx.saturating_sub(9);
            for (vis, (idx, (label, active))) in rows.iter().enumerate().skip(scroll).take(11).enumerate() {
                draw_panel_row(dl, px + 28.0, start_y + vis as f32 * row_h, pw - 56.0, label, *active, pd.selected_idx == idx);
            }
        }
        PlayerPanel::AudioTrack => {
            let compat = compatible_audio_indices_ui(info);
            for (row_i, real_idx) in compat.iter().copied().take(10).enumerate() {
                if let Some(a) = info.audio_streams.get(real_idx) {
                    let lang = a.language.as_deref().unwrap_or("Оригинал");
                    let label = format!("{} • {} kbps ({})", lang, a.bitrate / 1000, a.codec);
                    draw_panel_row(
                        dl,
                        px + 28.0,
                        start_y + row_i as f32 * row_h,
                        pw - 56.0,
                        &label,
                        pd.active_audio_idx == real_idx,
                        pd.selected_idx == row_i,
                    );
                }
            }
            if compat.is_empty() {
                dl.text(px + 36.0, start_y + 20.0, 20.0, TEXT_SECONDARY, false, "Используется встроенная аудиодорожка потока.");
            }
        }
        PlayerPanel::Chapters => {
            if info.chapters.is_empty() {
                dl.text(px + 36.0, start_y + 20.0, 21.0, TEXT_SECONDARY, false, "Эпизоды (главы) не указаны автором видео.");
            } else {
                let playing_idx = info.chapters.iter().rposition(|ch| pd.position_secs >= ch.start_secs);
                let ch_step = 78.0;
                let ch_h = 72.0;
                let thumb_w = 112.0;
                let thumb_h = 63.0;
                let scroll = pd.selected_idx.saturating_sub(7);
                for (vis_i, (idx, ch)) in info.chapters.iter().enumerate().skip(scroll).take(11).enumerate() {
                    let y = start_y + vis_i as f32 * ch_step;
                    let rx = px + 28.0;
                    let rw = pw - 56.0;
                    let is_foc = pd.selected_idx == idx;
                    let is_playing = playing_idx == Some(idx);
                    let bg = if is_foc { BG_CHIP_ACTIVE } else if is_playing { [0x28, 0x28, 0x28, 0xFF] } else { BG_SURFACE };
                    dl.rounded_rect(rx, y, rw, ch_h, 12.0, bg, None);
                    if is_playing {
                        dl.rounded_rect(rx + 5.0, y + (ch_h - 36.0) * 0.5, 4.0, 36.0, 2.0, YT_RED, None);
                    }
                    let tx = rx + if is_playing { 14.0 } else { 8.0 };
                    let ty = y + (ch_h - thumb_h) * 0.5;
                    dl.rounded_rect(tx, ty, thumb_w, thumb_h, 8.0, [0x2A, 0x2A, 0x2A, 0xFF], None);
                    dl.image(format!("ch:{}:{}", info.video_id, idx), tx, ty, thumb_w, thumb_h, 8.0);
                    let text_x = tx + thumb_w + 14.0;
                    let fg_title = if is_foc { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                    let title_max_w = (rx + rw - 14.0) - text_x;
                    dl.text_clipped(text_x, y + 12.0, 20.0, fg_title, is_foc || is_playing, &ch.title, title_max_w);
                    let ts = fmt_time(ch.start_secs);
                    let ts_w = measure_text(&ts, 16.0, false) + 14.0;
                    let ts_bg = if is_foc { [0x00, 0x00, 0x00, 0x22] } else { [0xFF, 0xFF, 0xFF, 0x1A] };
                    let ts_fg = if is_foc { TEXT_ON_LIGHT } else { TEXT_SECONDARY };
                    dl.rounded_rect(text_x, y + 43.0, ts_w, 22.0, 6.0, ts_bg, None);
                    dl.text(text_x + 7.0, y + 46.0, 16.0, ts_fg, false, ts);
                    if is_playing {
                        let now_txt = "Сейчас";
                        let nw = measure_text(now_txt, 16.5, true);
                        let bw = nw + 16.0;
                        let bh = 24.0;
                        let bx = rx + rw - 12.0 - bw;
                        let by = y + ch_h - bh - 7.0;
                        dl.rounded_rect(bx, by, bw, bh, 6.0, YT_RED, None);
                        dl.text(bx + 8.0, by + 3.0, 16.5, TEXT_PRIMARY, true, now_txt);
                    }
                }
            }
        }
        PlayerPanel::Comments => {
            if pd.comments.is_empty() {
                dl.text(px + 36.0, start_y + 20.0, 21.0, TEXT_SECONDARY, false, "Загрузка комментариев или комментарии отключены...");
            } else {
                let scroll = pd.selected_idx.min(pd.comments.len().saturating_sub(1));
                let mut cur_y = start_y;
                for (row, c) in pd.comments.iter().skip(scroll).take(7).enumerate() {
                    if cur_y > LOGICAL_HEIGHT - 80.0 {
                        break;
                    }
                    let focused = scroll + row == pd.selected_idx;
                    let max_lines = if focused { 5 } else { 3 };
                    let lines = wrap_lines_ellipsis(&c.text, 44, max_lines);
                    let card_h = (58.0 + (lines.len().max(1) as f32) * 24.0).max(114.0);
                    let bg = if focused { BG_SURFACE_ELEVATED } else { BG_SURFACE };
                    let stroke = if focused { Some((2.0, FOCUS_RING)) } else { None };
                    dl.rounded_rect(px + 28.0, cur_y, pw - 56.0, card_h, 12.0, bg, stroke);
                    let meta = format!("{} • {} • {}", truncate_str(&c.author, 24), c.published_text, c.likes_text);
                    dl.text(px + 44.0, cur_y + 16.0, 18.0, TEXT_SECONDARY, true, meta);
                    for (li, line) in lines.iter().enumerate() {
                        dl.text(px + 44.0, cur_y + 44.0 + li as f32 * 24.0, 19.0, TEXT_PRIMARY, false, line);
                    }
                    cur_y += card_h + 14.0;
                }
            }
        }
        PlayerPanel::LiveChat => {
            if pd.live_chat.is_empty() {
                dl.text(px + 36.0, start_y + 20.0, 21.0, TEXT_SECONDARY, false, "Ожидание сообщений чата трансляции...");
            } else {
                let visible = 11usize;
                let max_scroll = pd.live_chat.len().saturating_sub(visible);
                let start = pd.selected_idx.min(max_scroll);
                for (row, m) in pd.live_chat.iter().skip(start).take(visible).enumerate() {
                    let y = start_y + row as f32 * 78.0;
                    dl.text(px + 36.0, y, 18.0, [0x70, 0xC1, 0xFF, 0xFF], true, format!("{}  {}", m.author, m.timestamp_text));
                    dl.text(px + 36.0, y + 24.0, 19.0, TEXT_PRIMARY, false, truncate_str(&m.message, 46));
                }
            }
        }
        PlayerPanel::Description => {
            // Modern YouTube TV right-side Description drawer
            let pad = 32.0;
            let card_x = px + pad;
            let card_w = pw - pad * 2.0;

            // Title (up to 2 lines)
            let title_lines = wrap_lines(&info.title, 34, 2);
            let mut cy = start_y - 6.0;
            for tl in &title_lines {
                dl.text(card_x, cy, 24.0, TEXT_PRIMARY, true, tl);
                cy += 32.0;
            }

            // Channel pill (focusable at panel_idx == 0)
            cy += 6.0;
            let ch_focused = pd.selected_idx == 0;
            let ch_bg = if ch_focused { [0x2E, 0x2E, 0x2E, 0xFF] } else { [0x22, 0x22, 0x22, 0xFF] };
            let ch_stroke = if ch_focused { Some((2.5, FOCUS_RING)) } else { None };
            dl.rounded_rect(card_x, cy, card_w, 50.0, 12.0, ch_bg, ch_stroke);
            dl.circle(card_x + 26.0, cy + 25.0, 16.0, YT_RED);
            let ch_init = info.channel_name.chars().next().unwrap_or('Y').to_uppercase().to_string();
            dl.text(card_x + 19.0, cy + 14.0, 18.0, TEXT_PRIMARY, true, ch_init);
            if info.channel_avatar_url.is_some() {
                if let Some(ref cid) = info.channel_id {
                    dl.image(format!("av:{}", cid), card_x + 10.0, cy + 9.0, 32.0, 32.0, 16.0);
                }
            }
            dl.text(card_x + 54.0, cy + 14.0, 20.0, TEXT_PRIMARY, true, truncate_str(&info.channel_name, 28));
            if ch_focused && info.channel_id.is_some() {
                let cue = "Канал ›";
                let cw = measure_text(cue, 17.0, true);
                dl.text(card_x + card_w - 16.0 - cw, cy + 15.0, 17.0, TEXT_SECONDARY, true, cue);
            }
            cy += 64.0;

            // 3-column YouTube TV metric strip (auto-fit font so full date fits without clipping)
            let col_gap = 10.0;
            let col_w = (card_w - col_gap * 2.0) / 3.0;
            let likes_val = info.like_count_text.as_deref().unwrap_or("—");
            let views_val = info
                .view_count
                .map(|v| {
                    if v >= 1_000_000 {
                        format!("{:.1}M", v as f64 / 1_000_000.0)
                    } else if v >= 1_000 {
                        format!("{:.1}K", v as f64 / 1_000.0)
                    } else {
                        format!("{}", v)
                    }
                })
                .unwrap_or_else(|| "—".into());
            let date_val = info.publish_date.as_deref().unwrap_or("—");
            let metrics = [
                (likes_val, "Лайки"),
                (views_val.as_str(), "Просмотры"),
                (date_val, "Опубликовано"),
            ];
            for (mi, &(val, lbl)) in metrics.iter().enumerate() {
                let mx = card_x + mi as f32 * (col_w + col_gap);
                dl.rounded_rect(mx, cy, col_w, 72.0, 12.0, [0x22, 0x22, 0x22, 0xFF], None);
                let inner_w = col_w - 16.0;
                let mut val_fs = 20.0_f32;
                let mut vtw = measure_text(val, val_fs, true);
                if vtw > inner_w {
                    val_fs = 17.5;
                    vtw = measure_text(val, val_fs, true);
                }
                if vtw > inner_w {
                    val_fs = 16.0;
                    vtw = measure_text(val, val_fs, true);
                }
                let vx = mx + ((col_w - vtw.min(inner_w)) * 0.5).max(8.0);
                let vy = cy + 12.0 + (20.0 - val_fs) * 0.4;
                dl.text_clipped(vx, vy, val_fs, TEXT_PRIMARY, true, val, inner_w);
                let ltw = measure_text(lbl, 16.5, false);
                let lx = mx + ((col_w - ltw.min(inner_w)) * 0.5).max(8.0);
                dl.text_clipped(lx, cy + 43.0, 16.5, TEXT_SECONDARY, false, lbl, inner_w);
            }
            cy += 84.0;

            // Scrollable description card
            let desc_h = 332.0;
            dl.rounded_rect(card_x, cy, card_w, desc_h, 14.0, [0x20, 0x20, 0x20, 0xFF], Some((1.0, DIVIDER)));
            let desc_lines = description_lines(&info.description);
            let visible_rows = 11usize;
            let max_scroll = desc_lines.len().saturating_sub(visible_rows);
            let line_sel = if pd.selected_idx > 0 {
                Some((pd.selected_idx - 1).min(desc_lines.len().saturating_sub(1)))
            } else {
                None
            };
            let scroll = match line_sel {
                Some(ls) => ls.saturating_sub(visible_rows - 1).min(max_scroll),
                None => 0,
            };
            for (i, line) in desc_lines.iter().skip(scroll).take(visible_rows).enumerate() {
                let abs_idx = scroll + i;
                let ly = cy + 16.0 + i as f32 * 28.0;
                let is_sel = line_sel == Some(abs_idx);
                if is_sel {
                    dl.rounded_rect(card_x + 10.0, ly - 3.0, card_w - 26.0, 26.0, 6.0, [0x34, 0x34, 0x34, 0xFF], None);
                    if parse_description_timestamp(line).is_some() {
                        dl.rounded_rect(card_x + 10.0, ly, 3.0, 20.0, 1.5, YT_RED, None);
                    }
                }
                dl.text(card_x + 18.0, ly, 19.0, TEXT_PRIMARY, is_sel, line);
            }
            if desc_lines.len() > visible_rows {
                let track_x = card_x + card_w - 10.0;
                let track_y = cy + 16.0;
                let track_h = desc_h - 32.0;
                dl.rounded_rect(track_x, track_y, 4.0, track_h, 2.0, [0x38, 0x38, 0x38, 0xFF], None);
                let frac = (visible_rows as f32 / desc_lines.len() as f32).clamp(0.12, 1.0);
                let thumb_h = (track_h * frac).max(24.0);
                let pos_frac = if max_scroll == 0 { 0.0 } else { scroll as f32 / max_scroll as f32 };
                let thumb_y = track_y + (track_h - thumb_h) * pos_frac;
                dl.rounded_rect(track_x, thumb_y, 4.0, thumb_h, 2.0, TEXT_PRIMARY, None);
            }

            // Compact technical diagnostics footer
            let sy = cy + desc_h + 16.0;
            let sh = (LOGICAL_HEIGHT - sy - 24.0).max(180.0);
            dl.rounded_rect(card_x, sy, card_w, sh, 14.0, [0x14, 0x14, 0x14, 0xFF], Some((1.0, DIVIDER)));
            dl.text(card_x + 18.0, sy + 14.0, 19.0, TEXT_PRIMARY, true, "Техническая информация");
            let vstream = info.video_streams.iter()
                .filter(|s| pd.active_quality_height == 0 || s.height <= pd.active_quality_height)
                .max_by_key(|s| (s.height as u64) * 10_000 + s.bitrate / 1000)
                .or_else(|| info.video_streams.first());
            let astream = info.audio_streams.get(pd.active_audio_idx).or_else(|| info.audio_streams.first());
            let prof_lbl = if info.stream_profile.is_empty() { "AUTO" } else { info.stream_profile.as_str() };
            let abr_txt = if pd.abr_kbps > 0 { format!("{} kbps", pd.abr_kbps) } else { "измерение".into() };
            let stats = [
                format!("ID: {}  •  Клиент: {}", info.video_id, prof_lbl),
                format!("Видео: {} ({}x{}@{}fps)", vstream.map(|s| s.codec.as_str()).unwrap_or("H.264"), vstream.map(|s| s.width).unwrap_or(1920), vstream.map(|s| s.height).unwrap_or(1080), vstream.map(|s| s.fps).unwrap_or(30)),
                format!("Аудио: {} ({} kbps)  •  Сеть: {}", astream.map(|s| s.codec.as_str()).unwrap_or("AAC"), astream.map(|s| s.bitrate / 1000).unwrap_or(128), abr_txt),
                format!("Буфер: {:.1} с  •  Скорость: {}x", pd.buffered_secs, pd.speed),
                format!("Потоки: {}V / {}A  •  Субтитры: {}", info.video_streams.len(), info.audio_streams.len(), info.captions.len()),
                format!("Движок: {}", pd.backend_name),
            ];
            for (i, line) in stats.iter().enumerate() {
                dl.text_clipped(card_x + 18.0, sy + 46.0 + i as f32 * 26.0, 17.5, TEXT_SECONDARY, false, line, card_w - 36.0);
            }
        }
        PlayerPanel::SponsorBlock => {
            // Rows: 0=master toggle, 1=seekbar markers, 2=skip toast, 3..10=8 categories
            let total_rows = 3 + SB_CATS.len();
            let scroll = pd.selected_idx.saturating_sub(9);
            for vis in 0..11 {
                let idx = scroll + vis;
                if idx >= total_rows { break; }
                let x = px + 28.0;
                let y = start_y + vis as f32 * row_h;
                let w = pw - 56.0;
                let focused = pd.selected_idx == idx;
                let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
                let fg_title = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                let fg_val = if focused { [0x22, 0x22, 0x22, 0xFF] } else { TEXT_SECONDARY };
                dl.rounded_rect(x, y, w, 58.0, 12.0, bg, None);
                if idx == 0 {
                    dl.text(x + 22.0, y + 17.0, 21.0, fg_title, true, "SponsorBlock");
                    let val = if cfg.sponsorblock.enabled { "Вкл" } else { "Выкл" };
                    let vw = measure_text(val, 20.0, true);
                    dl.text(x + w - 22.0 - vw, y + 18.0, 20.0, fg_val, true, val);
                } else if idx == 1 {
                    dl.text(x + 22.0, y + 17.0, 21.0, fg_title, true, "Маркеры на таймлайне");
                    let val = if cfg.sponsorblock.show_seekbar_markers { "Вкл" } else { "Выкл" };
                    let vw = measure_text(val, 20.0, true);
                    dl.text(x + w - 22.0 - vw, y + 18.0, 20.0, fg_val, true, val);
                } else if idx == 2 {
                    dl.text(x + 22.0, y + 17.0, 21.0, fg_title, true, "Уведомления о пропуске");
                    let val = if cfg.sponsorblock.show_skip_toast { "Вкл" } else { "Выкл" };
                    let vw = measure_text(val, 20.0, true);
                    dl.text(x + w - 22.0 - vw, y + 18.0, 20.0, fg_val, true, val);
                } else {
                    let (cat, title, dot_col) = SB_CATS[idx - 3];
                    let act = cfg.sponsorblock.categories.get(cat).copied().unwrap_or(rusttube_core::config::SponsorAction::Off);
                    dl.circle(x + 24.0, y + 29.0, 7.0, dot_col);
                    dl.text(x + 42.0, y + 17.0, 20.0, fg_title, focused, truncate_str(title, 26));
                    let val = act.label_ru();
                    let vw = measure_text(val, 18.0, true);
                    dl.text(x + w - 20.0 - vw, y + 19.0, 18.0, fg_val, true, val);
                }
            }
        }
        PlayerPanel::Settings => {
            let qual_val = if pd.active_quality_height == 0 {
                "Авто".to_string()
            } else {
                format!("{}p", pd.active_quality_height)
            };
            let cap_val = if !pd.subtitles_enabled {
                "Выкл".to_string()
            } else if let Some(idx) = pd.active_caption_idx {
                info.captions
                    .get(idx)
                    .map(|t| truncate_str(&t.name, 16))
                    .unwrap_or_else(|| "Выкл".to_string())
            } else {
                "Выкл".to_string()
            };
            let aq_val = match pd.audio_quality_idx {
                1 => "Высокое",
                2 => "Стандартное",
                _ => "Авто",
            };
            let compat_audio = compatible_audio_indices_ui(info);
            let resolved_audio_idx = if compat_audio.contains(&pd.active_audio_idx) {
                Some(pd.active_audio_idx)
            } else {
                compat_audio.first().copied()
            };
            let audio_track_val = resolved_audio_idx
                .and_then(|i| info.audio_streams.get(i))
                .and_then(|a| a.language.as_deref())
                .unwrap_or("Оригинал");
            let speed_val = if (pd.speed - 1.0).abs() < 0.01 {
                "Обычная".to_string()
            } else {
                format!("{:.2}x", pd.speed)
            };
            let loop_val = if matches!(pd.loop_mode, LoopMode::Off) {
                "Выкл"
            } else {
                "Повтор"
            };
            let audio_only_val = if pd.audio_only { "Вкл" } else { "Выкл" }.to_string();
            let sb_val = if cfg.sponsorblock.enabled { "Вкл" } else { "Выкл" }.to_string();
            let codec_val = cfg.preferred_codec.label_ru().to_string();
            let fps_val = format!("{} fps", cfg.max_video_fps);
            let rows: [(IconKind, &str, String, bool); 10] = [
                (IconKind::Settings, "Качество", qual_val, true),
                (IconKind::Subtitles, "Субтитры", cap_val, true),
                (IconKind::Music, "Качество звука", aq_val.to_string(), true),
                (IconKind::Globe, "Звуковая дорожка", audio_track_val.to_string(), true),
                (IconKind::Play, "Скорость воспроизведения", speed_val, true),
                (IconKind::Playlist, "Повтор", loop_val.to_string(), true),
                (IconKind::Music, "Только аудио", audio_only_val, false),
                (IconKind::Shield, "SponsorBlock", sb_val, true),
                (IconKind::Settings, "Кодек видео", codec_val, false),
                (IconKind::Play, "Макс. FPS", fps_val, false),
            ];
            let scroll_off = pd.selected_idx.saturating_sub(9);
            for (vis_i, (icon, title, val, has_sub)) in rows.iter().skip(scroll_off).take(10).enumerate() {
                let i = scroll_off + vis_i;
                let x = px + 28.0;
                let y = start_y + vis_i as f32 * row_h;
                let w = pw - 56.0;
                let focused = pd.selected_idx == i;
                let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
                let fg_title = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                let fg_val = if focused { [0x22, 0x22, 0x22, 0xFF] } else { [0xAA, 0xAA, 0xAA, 0xFF] };
                dl.rounded_rect(x, y, w, 58.0, 12.0, bg, None);
                dl.icon(*icon, x + 28.0, y + 29.0, 22.0, fg_title);
                dl.text(x + 54.0, y + 17.0, 21.0, fg_title, true, *title);
                let val_str = if *has_sub { format!("{} ›", val) } else { val.clone() };
                let vw = measure_text(&val_str, 19.0, false);
                dl.text(x + w - 20.0 - vw, y + 18.0, 19.0, fg_val, false, &val_str);
            }
        }
        PlayerPanel::AudioQuality => {
            let opts = ["Авто (рекомендуется)", "Высокое качество", "Стандартное (экономия)"];
            for (i, label) in opts.iter().enumerate() {
                draw_panel_row(dl, px + 28.0, start_y + i as f32 * row_h, pw - 56.0, label, pd.audio_quality_idx == i, pd.selected_idx == i);
            }
        }
        PlayerPanel::Loop => {
            let off = matches!(pd.loop_mode, LoopMode::Off);
            let opts = [("Выкл", off), ("Повтор видео", !off)];
            for (i, &(label, active)) in opts.iter().enumerate() {
                draw_panel_row(dl, px + 28.0, start_y + i as f32 * row_h, pw - 56.0, label, active, pd.selected_idx == i);
            }
        }
        PlayerPanel::None => {}
    }
}

fn draw_panel_row(dl: &mut DrawList, x: f32, y: f32, w: f32, label: &str, checked: bool, focused: bool) {
    let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
    let fg = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
    dl.rounded_rect(x, y, w, 56.0, 12.0, bg, None);
    let prefix = if checked { "✓  " } else { "   " };
    dl.text(x + 20.0, y + 16.0, 21.0, fg, focused || checked, format!("{}{}", prefix, label));
}

/// Smooth-scrolling horizontal "Далее и похожие видео" shelf styled identically to Home menu cards
/// with smooth vertical lift (`lift_t`), smooth horizontal scroll (`scroll_x`), and spring focus pop (`focus_pop`).
pub fn draw_up_next_shelf(
    dl: &mut DrawList,
    items: &[VideoItem],
    selected_idx: usize,
    osd_t: f32,
    lift_t: f32,
    scroll_x: f32,
    focus_pop: f32,
    live_lbl: &str,
    mix_lbl: &str,
) {
    if items.is_empty() {
        return;
    }
    let vis_alpha = osd_t.max(lift_t).clamp(0.0, 1.0);
    if vis_alpha <= 0.02 {
        return;
    }
    let lift = lift_t.clamp(0.0, 1.0);
    // Peek cleanly at bottom (y=866) when OSD is open, smoothly lift to y=604 when focused
    let y0 = 866.0 + (1.0 - vis_alpha) * 220.0 - lift * 262.0;

    // Smooth dark gradient scrim when lifted (never a harsh flat black box)
    if lift > 0.02 {
        dl.gradient_rect(
            0.0,
            (y0 - 150.0).max(0.0),
            LOGICAL_WIDTH,
            LOGICAL_HEIGHT - (y0 - 150.0).max(0.0),
            0.0,
            [0, 0, 0, 0],
            mul_a_col([0x0A, 0x0A, 0x0A, 246], lift),
        );
    }

    let left_margin = 84.0;
    let title_alpha = vis_alpha * (0.72 + 0.28 * lift);
    dl.text(
        left_margin,
        y0,
        28.0,
        mul_a_col(TEXT_PRIMARY, title_alpha),
        true,
        "Далее и похожие видео",
    );

    if lift > 0.15 {
        let count_txt = format!("{} / {}", (selected_idx + 1).min(items.len()), items.len());
        let title_w = measure_text("Далее и похожие видео", 28.0, true);
        let cw_badge = measure_text(&count_txt, 18.0, true) + 22.0;
        let bx = left_margin + title_w + 18.0;
        dl.rounded_rect(
            bx,
            y0 + 3.0,
            cw_badge,
            28.0,
            14.0,
            mul_a_col([0xFF, 0xFF, 0xFF, 0x1E], lift),
            None,
        );
        dl.text(
            bx + 11.0,
            y0 + 8.0,
            18.0,
            mul_a_col(TEXT_PRIMARY, lift),
            true,
            &count_txt,
        );

        let hint = "◀ ▶ прокрутка  •  OK смотреть  •  ▲ к плееру";
        let hw = measure_text(hint, 18.0, false);
        dl.text(
            LOGICAL_WIDTH - left_margin - hw,
            y0 + 8.0,
            18.0,
            mul_a_col(TEXT_SECONDARY, lift * 0.9),
            false,
            hint,
        );
    } else if osd_t > 0.25 {
        let hint = "▼ открыть список";
        let hw = measure_text(hint, 19.0, false);
        dl.text(
            LOGICAL_WIDTH - left_margin - hw,
            y0 + 6.0,
            19.0,
            mul_a_col(TEXT_SECONDARY, osd_t * 0.8),
            false,
            hint,
        );
    }

    let card_w = 420.0;
    let card_h = 236.0;
    let card_gap = 28.0;
    let step_x = card_w + card_gap;
    let card_y = y0 + 48.0;
    let pop_curve = crate::animation::ease_out_back(focus_pop.clamp(0.0, 1.0));

    // Render all cards within horizontal viewport bounds (smooth left/right partial peek)
    for (idx, item) in items.iter().enumerate() {
        let cx = left_margin + ((idx as f32) - scroll_x) * step_x;
        if cx + card_w < -40.0 || cx > LOGICAL_WIDTH + 40.0 {
            continue;
        }
        let focused = lift > 0.35 && idx == selected_idx;
        let pad = if focused { 5.0 * pop_curve * lift } else { 0.0 };
        let pad_y = pad * (card_h / card_w);
        let rx = cx - pad;
        let ry = card_y - pad_y;
        let rw = card_w + pad * 2.0;
        let rh = card_h + pad_y * 2.0;

        // Card background + thumbnail (exact Home menu styling)
        dl.rounded_rect(rx, ry, rw, rh, 16.0, mul_a_col([0x1E, 0x20, 0x26, 0xFF], vis_alpha), None);
        if !item.thumbnail_url.is_empty() {
            dl.image(&item.video_id, rx, ry, rw, rh, 16.0);
        } else {
            dl.gradient_rect(
                rx,
                ry,
                rw,
                rh,
                16.0,
                mul_a_col([0x2A, 0x2D, 0x36, 0xFF], vis_alpha),
                mul_a_col([0x17, 0x19, 0x1F, 0xFF], vis_alpha),
            );
        }
        dl.gradient_rect(
            rx,
            ry + rh - 58.0,
            rw,
            58.0,
            16.0,
            [0, 0, 0, 0],
            mul_a_col([0, 0, 0, 140], vis_alpha),
        );

        // Watched progress bar
        if item.watched_progress > 0.01 {
            dl.rounded_rect(
                rx + 8.0,
                ry + rh - 7.0,
                rw - 16.0,
                4.0,
                2.0,
                mul_a_col([0xFF, 0xFF, 0xFF, 0x4D], vis_alpha),
                None,
            );
            dl.rounded_rect(
                rx + 8.0,
                ry + rh - 7.0,
                (rw - 16.0) * item.watched_progress.clamp(0.0, 1.0),
                4.0,
                2.0,
                mul_a_col(YT_RED, vis_alpha),
                None,
            );
        }

        // LIVE / Mix / Duration badge
        if item.is_live {
            let bw = measure_text(live_lbl, 18.0, true) + 26.0;
            dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 38.0, bw, 28.0, 6.0, mul_a_col(YT_LIVE_RED, vis_alpha), None);
            dl.circle(rx + rw - bw, ry + rh - 24.0, 3.5, mul_a_col(TEXT_PRIMARY, vis_alpha));
            dl.text(rx + rw - bw + 8.0, ry + rh - 33.0, 18.0, mul_a_col(TEXT_PRIMARY, vis_alpha), true, live_lbl);
        } else if item.is_mix {
            let bw = measure_text(mix_lbl, 18.0, true) + 18.0;
            dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 38.0, bw, 28.0, 6.0, mul_a_col(BG_BADGE_DURATION, vis_alpha), None);
            dl.text(rx + rw - bw - 1.0, ry + rh - 33.0, 18.0, mul_a_col(TEXT_PRIMARY, vis_alpha), true, mix_lbl);
        } else if let Some(ref dur) = item.duration_text {
            if !dur.is_empty() {
                let bw = measure_text(dur, 19.0, true) + 18.0;
                dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 38.0, bw, 28.0, 6.0, mul_a_col(BG_BADGE_DURATION, vis_alpha), None);
                dl.text(rx + rw - bw - 1.0, ry + rh - 33.0, 19.0, mul_a_col(TEXT_PRIMARY, vis_alpha), true, dur);
            }
        }

        // Crisp 4.5px pure white focus border (identical to Home menu)
        if focused {
            dl.rounded_rect(rx, ry, rw, rh, 16.0, [0, 0, 0, 0], Some((4.5, mul_a_col(FOCUS_RING, lift))));
        }

        // Clean 2-line title + channel + stats below thumbnail (fades in smoothly as shelf lifts)
        if lift > 0.12 {
            let meta_y = card_y + card_h + 14.0;
            let text_w = card_w - 6.0;
            let title_col = if focused {
                mul_a_col(TEXT_PRIMARY, lift)
            } else {
                mul_a_col([0xD4, 0xD4, 0xD4, 0xFF], lift)
            };
            let (l1, l2) = wrap_two_lines_panel(&item.title, 23.0, true, text_w);
            dl.text_clipped(cx, meta_y, 23.0, title_col, true, &l1, text_w);
            let sub_y = if !l2.is_empty() {
                dl.text_clipped(cx, meta_y + 28.0, 23.0, title_col, true, &l2, text_w);
                meta_y + 62.0
            } else {
                meta_y + 34.0
            };
            if !item.channel_name.is_empty() {
                dl.text_clipped(cx, sub_y, 19.0, mul_a_col(TEXT_SECONDARY, lift), false, &item.channel_name, text_w);
            }
            let mut stats = String::new();
            if let Some(ref v) = item.views_text {
                stats.push_str(v);
            }
            if let Some(ref pub_t) = item.published_text {
                if !stats.is_empty() {
                    stats.push_str(" • ");
                }
                stats.push_str(pub_t);
            }
            if !stats.is_empty() {
                dl.text_clipped(cx, sub_y + 24.0, 18.0, mul_a_col(TEXT_SECONDARY, lift * 0.85), false, stats, text_w);
            }
        }
    }
}

pub fn draw_autoplay_countdown(
    dl: &mut DrawList,
    next_video: &VideoItem,
    secs_left: u8,
    focus_btn: usize,
    progress: f32,
) {
    // Modern official YouTube for TV full-screen "Up Next" endscreen overlay
    dl.rounded_rect(0.0, 0.0, LOGICAL_WIDTH, LOGICAL_HEIGHT, 0.0, [0x0F, 0x0F, 0x0F, 0xEE], None);

    let left_x = 160.0;
    let top_y = 210.0;

    // Header + animated countdown bar
    dl.text(left_x, top_y, 22.0, TEXT_SECONDARY, true, "ДАЛЕЕ");
    dl.text(
        left_x,
        top_y + 34.0,
        34.0,
        TEXT_PRIMARY,
        true,
        format!("Следующее видео через {} сек", secs_left),
    );
    let bar_w = 520.0;
    let bar_y = top_y + 88.0;
    dl.rounded_rect(left_x, bar_y, bar_w, 6.0, 3.0, [0x33, 0x33, 0x33, 0xFF], None);
    let fill_w = (bar_w * (1.0 - progress.clamp(0.0, 1.0))).max(8.0);
    dl.rounded_rect(left_x, bar_y, fill_w, 6.0, 3.0, YT_RED, None);

    // Large 16:9 thumbnail preview card (640x360)
    let thumb_y = bar_y + 42.0;
    let thumb_w = 640.0;
    let thumb_h = 360.0;
    dl.rounded_rect(
        left_x - 3.0,
        thumb_y - 3.0,
        thumb_w + 6.0,
        thumb_h + 6.0,
        18.0,
        [0x1E, 0x1E, 0x1E, 0xFF],
        Some((2.0, [0x44, 0x44, 0x44, 0xFF])),
    );
    dl.image(&next_video.video_id, left_x, thumb_y, thumb_w, thumb_h, 16.0);
    if let Some(ref dur) = next_video.duration_text {
        if !dur.is_empty() {
            let dw = measure_text(dur, 18.0, true) + 20.0;
            dl.rounded_rect(
                left_x + thumb_w - dw - 14.0,
                thumb_y + thumb_h - 42.0,
                dw,
                30.0,
                6.0,
                BG_BADGE_DURATION,
                None,
            );
            dl.text(
                left_x + thumb_w - dw - 4.0,
                thumb_y + thumb_h - 37.0,
                18.0,
                TEXT_PRIMARY,
                true,
                dur,
            );
        }
    }

    // Right column: title, channel, metadata, and two focusable YouTube TV pill buttons
    let info_x = left_x + thumb_w + 64.0;
    let title_lines = wrap_lines(&next_video.title, 36, 3);
    let mut iy = thumb_y + 16.0;
    for line in &title_lines {
        dl.text(info_x, iy, 32.0, TEXT_PRIMARY, true, line);
        iy += 42.0;
    }
    iy += 10.0;
    dl.text(info_x, iy, 24.0, TEXT_SECONDARY, true, truncate_str(&next_video.channel_name, 42));
    iy += 36.0;
    let mut meta_parts: Vec<&str> = Vec::new();
    if let Some(ref v) = next_video.views_text {
        if !v.is_empty() { meta_parts.push(v.as_str()); }
    }
    if let Some(ref p) = next_video.published_text {
        if !p.is_empty() { meta_parts.push(p.as_str()); }
    }
    if !meta_parts.is_empty() {
        dl.text(info_x, iy, 20.0, TEXT_MUTED, false, meta_parts.join("  •  "));
    }

    // Focusable pill buttons: 0 = Воспроизвести сейчас, 1 = Отмена
    let btn_y = thumb_y + thumb_h - 68.0;
    let btn0_w = 340.0;
    let btn1_w = 210.0;
    let btn_h = 64.0;

    let f0 = focus_btn == 0;
    let f1 = focus_btn == 1;
    let b0_bg = if f0 { BG_CHIP_ACTIVE } else { [0x27, 0x27, 0x27, 0xFF] };
    let b0_fg = if f0 { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
    let b1_bg = if f1 { BG_CHIP_ACTIVE } else { [0x27, 0x27, 0x27, 0xFF] };
    let b1_fg = if f1 { TEXT_ON_LIGHT } else { TEXT_PRIMARY };

    dl.rounded_rect(info_x, btn_y, btn0_w, btn_h, 32.0, b0_bg, None);
    dl.icon(IconKind::Play, info_x + 38.0, btn_y + 32.0, 22.0, b0_fg);
    dl.text(info_x + 62.0, btn_y + 20.0, 22.0, b0_fg, true, "Воспроизвести сейчас");

    let b1_x = info_x + btn0_w + 22.0;
    dl.rounded_rect(b1_x, btn_y, btn1_w, btn_h, 32.0, b1_bg, None);
    dl.text(b1_x + 64.0, btn_y + 20.0, 22.0, b1_fg, true, "Отмена");

    // Subtle bottom navigation hint
    dl.text(
        left_x,
        LOGICAL_HEIGHT - 84.0,
        20.0,
        TEXT_MUTED,
        false,
        "◄ ► выбор кнопки   •   OK подтвердить   •   Назад отменить автопереход",
    );
}

/// Shared 1:1 YouTube for TV (Cobalt) video/playlist/mix card renderer used by Channel & shelves.
#[allow(clippy::too_many_arguments)]
pub fn draw_yt_video_card(
    dl: &mut DrawList,
    item: &VideoItem,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    focused: bool,
    focus_pop: f32,
    show_channel_name: bool,
) {
    let pop = if focused { focus_pop.clamp(0.0, 1.0) } else { 0.0 };
    let pad = 4.0 * pop;
    let pad_y = pad * (h / w);
    let rx = x - pad;
    let ry = y - pad_y;
    let rw = w + pad * 2.0;
    let rh = h + pad_y * 2.0;
    let radius = 14.0;

    // Visual playlist/mix stack (2 thin translucent rounded bars above thumbnail)
    if item.is_mix || item.playlist_id.is_some() {
        dl.rounded_rect(
            rx + 22.0,
            ry - 12.0,
            (rw - 44.0).max(20.0),
            5.0,
            2.5,
            [0xFF, 0xFF, 0xFF, 0x26],
            None,
        );
        dl.rounded_rect(
            rx + 11.0,
            ry - 6.0,
            (rw - 22.0).max(20.0),
            5.0,
            2.5,
            [0xFF, 0xFF, 0xFF, 0x48],
            None,
        );
    }

    dl.rounded_rect(rx, ry, rw, rh, radius, [0x1E, 0x20, 0x26, 0xFF], None);
    if !item.thumbnail_url.is_empty() {
        dl.image(&item.video_id, rx, ry, rw, rh, radius);
    } else {
        dl.gradient_rect(rx, ry, rw, rh, radius, [0x2A, 0x2D, 0x36, 0xFF], [0x17, 0x19, 0x1F, 0xFF]);
    }
    dl.gradient_rect(rx, ry + rh - 56.0, rw, 56.0, radius, [0, 0, 0, 0], [0, 0, 0, 145]);

    if item.watched_progress > 0.01 {
        dl.rounded_rect(rx + 8.0, ry + rh - 7.0, rw - 16.0, 4.0, 2.0, [0xFF, 0xFF, 0xFF, 0x4D], None);
        dl.rounded_rect(
            rx + 8.0,
            ry + rh - 7.0,
            (rw - 16.0) * item.watched_progress.clamp(0.0, 1.0),
            4.0,
            2.0,
            YT_RED,
            None,
        );
    }

    // Bottom-right badge: LIVE / Mix / Playlist / Duration
    if item.is_live {
        let lbl = "В ЭФИРЕ";
        let bw = measure_text(lbl, 17.0, true) + 26.0;
        dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 38.0, bw, 28.0, 6.0, YT_LIVE_RED, None);
        dl.circle(rx + rw - bw, ry + rh - 24.0, 3.5, TEXT_PRIMARY);
        dl.text(rx + rw - bw + 8.0, ry + rh - 33.0, 17.0, TEXT_PRIMARY, true, lbl);
    } else if item.is_mix {
        let lbl = "Джем";
        let bw = measure_text(lbl, 17.0, true) + 20.0;
        dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 38.0, bw, 28.0, 6.0, BG_BADGE_DURATION, None);
        dl.text(rx + rw - bw, ry + rh - 33.0, 17.0, TEXT_PRIMARY, true, lbl);
    } else if item.playlist_id.is_some() {
        let lbl = item
            .duration_text
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("Плейлист");
        let bw = measure_text(lbl, 17.0, true) + 20.0;
        dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 38.0, bw, 28.0, 6.0, BG_BADGE_DURATION, None);
        dl.text(rx + rw - bw, ry + rh - 33.0, 17.0, TEXT_PRIMARY, true, lbl);
    } else if let Some(ref dur) = item.duration_text {
        if !dur.is_empty() {
            let bw = measure_text(dur, 18.0, true) + 18.0;
            dl.rounded_rect(rx + rw - bw - 10.0, ry + rh - 38.0, bw, 28.0, 6.0, BG_BADGE_DURATION, None);
            dl.text(rx + rw - bw - 1.0, ry + rh - 33.0, 18.0, TEXT_PRIMARY, true, dur);
        }
    }

    if focused {
        dl.rounded_rect(rx, ry, rw, rh, radius, [0, 0, 0, 0], Some((4.5, FOCUS_RING)));
    }

    // 2-line title + optional channel + views/published metadata
    let meta_y = y + h + 12.0;
    let text_w = w - 6.0;
    let (l1, l2) = wrap_two_lines_panel(&item.title, 22.0, true, text_w);
    dl.text_clipped(x, meta_y, 22.0, TEXT_PRIMARY, true, &l1, text_w);
    let mut sub_y = if !l2.is_empty() {
        dl.text_clipped(x, meta_y + 27.0, 22.0, TEXT_PRIMARY, true, &l2, text_w);
        meta_y + 58.0
    } else {
        meta_y + 32.0
    };
    if show_channel_name && !item.channel_name.is_empty() {
        dl.text_clipped(x, sub_y, 18.0, TEXT_SECONDARY, false, &item.channel_name, text_w);
        sub_y += 23.0;
    }
    let mut stats = String::new();
    if let Some(ref v) = item.views_text {
        if !v.is_empty() {
            stats.push_str(v);
        }
    }
    if let Some(ref p) = item.published_text {
        if !p.is_empty() {
            if !stats.is_empty() {
                stats.push_str(" • ");
            }
            stats.push_str(p);
        }
    }
    if !stats.is_empty() {
        dl.text_clipped(x, sub_y, 18.0, TEXT_SECONDARY, false, stats, text_w);
    }
}

/// 1:1 Official YouTube for TV (Cobalt) Channel Screen.
pub fn draw_channel_screen(
    dl: &mut DrawList,
    channel: &ChannelPage,
    nav: &NavigationState,
    active_tab: usize,
    is_subscribed: bool,
    focus_pop: f32,
) {
    let left = CONTENT_LEFT + 20.0;
    let banner_x = left - 16.0;
    let banner_w = LOGICAL_WIDTH - banner_x;

    // 1. Full-width channel banner (y = 0..216) with smooth fade into #0F0F0F
    dl.gradient_rect(
        banner_x,
        0.0,
        banner_w,
        216.0,
        0.0,
        [0x26, 0x28, 0x30, 0xFF],
        [0x15, 0x16, 0x1B, 0xFF],
    );
    if channel.banner_url.is_some() {
        dl.image(format!("bn:{}", channel.channel_id), banner_x, 0.0, banner_w, 216.0, 0.0);
    }
    dl.gradient_rect(
        banner_x,
        118.0,
        banner_w,
        100.0,
        0.0,
        [0x0F, 0x0F, 0x0F, 0x00],
        BG_CANVAS,
    );

    // 2. Profile header (y = 172..294): circular avatar r=52 with 4px #0F0F0F overlap border
    let av_cx = left + 56.0;
    let av_cy = 228.0;
    let av_r = 52.0;
    dl.circle(av_cx, av_cy, av_r + 4.0, BG_CANVAS);
    dl.circle(av_cx, av_cy, av_r, [0xC6, 0x28, 0x28, 0xFF]);
    let initial = channel.title.chars().next().unwrap_or('Y').to_uppercase().to_string();
    let iw = measure_text(&initial, 42.0, true);
    dl.text(av_cx - iw * 0.5, av_cy - 22.0, 42.0, TEXT_PRIMARY, true, initial);
    if channel.avatar_url.is_some() {
        dl.image(
            format!("av:{}", channel.channel_id),
            av_cx - av_r,
            av_cy - av_r,
            av_r * 2.0,
            av_r * 2.0,
            av_r,
        );
    }

    // Channel title, @handle • subscribers, 1-line description snippet
    let info_x = left + 132.0;
    let info_max_w = 1140.0;
    dl.text_clipped(info_x, 176.0, 38.0, TEXT_PRIMARY, true, &channel.title, info_max_w);

    let mut meta_parts: Vec<&str> = Vec::new();
    if let Some(ref h) = channel.handle {
        if !h.trim().is_empty() {
            meta_parts.push(h.as_str());
        }
    }
    if let Some(ref sc) = channel.subscriber_count {
        if !sc.trim().is_empty() {
            meta_parts.push(sc.as_str());
        }
    }
    if !meta_parts.is_empty() {
        let meta_line = meta_parts.join("  •  ");
        dl.text_clipped(info_x, 224.0, 21.0, TEXT_SECONDARY, false, meta_line, info_max_w);
    }
    if !channel.description.trim().is_empty() {
        let snippet = channel.description.replace('\n', " ");
        dl.text_clipped(info_x, 256.0, 19.0, TEXT_MUTED, false, snippet.trim(), info_max_w);
    }

    // Official YouTube TV Subscribe pill button (index 0 in FocusZone::CategoryChips)
    let sub_focused = matches!(nav.focus, FocusZone::CategoryChips { index: 0 });
    let sub_label = if is_subscribed { "Вы подписаны ✓" } else { "Подписаться" };
    let (sub_bg, sub_fg, sub_stroke) = if is_subscribed {
        if sub_focused {
            (BG_CHIP_ACTIVE, TEXT_ON_LIGHT, Some((3.5, FOCUS_RING)))
        } else {
            (BG_SURFACE, TEXT_PRIMARY, None)
        }
    } else if sub_focused {
        (FOCUS_RING, TEXT_ON_LIGHT, Some((3.5, FOCUS_RING)))
    } else {
        (BG_CHIP_ACTIVE, TEXT_ON_LIGHT, None)
    };
    let sub_tw = measure_text(sub_label, 21.0, true);
    let sub_w = (sub_tw + 56.0).max(216.0);
    let sub_h = 52.0;
    let sub_x = LOGICAL_WIDTH - 64.0 - sub_w;
    let sub_y = 202.0;
    dl.rounded_rect(sub_x, sub_y, sub_w, sub_h, 26.0, sub_bg, sub_stroke);
    dl.text(sub_x + (sub_w - sub_tw) * 0.5, sub_y + 15.0, 21.0, sub_fg, true, sub_label);

    // 3. YouTube TV Tabs Bar (y = 308..360) with bottom active indicator + 1px divider
    let mut tx = left;
    let tab_y = 308.0;
    let tab_h = 44.0;
    for (i, (tab_title, _)) in channel.tabs.iter().enumerate() {
        let focused = matches!(nav.focus, FocusZone::CategoryChips { index } if index == i + 1);
        let active = active_tab == i;
        let bold = active || focused;
        let tw = measure_text(tab_title, 22.0, bold);
        let tab_w = (tw + 40.0).max(108.0);
        if focused {
            dl.rounded_rect(tx, tab_y, tab_w, tab_h, 22.0, BG_CHIP_ACTIVE, None);
            dl.text(tx + (tab_w - tw) * 0.5, tab_y + 11.0, 22.0, TEXT_ON_LIGHT, true, tab_title);
        } else {
            let fg = if active { TEXT_PRIMARY } else { TEXT_SECONDARY };
            dl.text(tx + (tab_w - tw) * 0.5, tab_y + 11.0, 22.0, fg, bold, tab_title);
        }
        if active {
            dl.rounded_rect(tx + 12.0, 356.0, (tab_w - 24.0).max(32.0), 3.5, 2.0, TEXT_PRIMARY, None);
        }
        tx += tab_w + 16.0;
    }
    dl.rect(left, 362.0, LOGICAL_WIDTH - left - 64.0, 1.0, DIVIDER);

    // 4. Content area (y = 384..1080)
    let content_y = 384.0;
    if channel.shelves.is_empty() {
        dl.text(left, content_y + 32.0, 24.0, TEXT_SECONDARY, false, "В этом разделе пока нет видео.");
        return;
    }

    let active_tab_title = channel
        .tabs
        .get(active_tab)
        .map(|(t, _)| t.to_lowercase())
        .unwrap_or_default();
    let is_shorts_tab = active_tab_title.contains("short")
        || (channel.shelves.len() == 1
            && !channel.shelves[0].items.is_empty()
            && channel.shelves[0].items.iter().all(|v| v.is_short));
    let is_grid_mode = channel.is_grid || (channel.shelves.len() == 1 && (active_tab > 0 || is_shorts_tab));

    if is_shorts_tab {
        // 5-column vertical 9:16 Shorts grid (296x526, r=16)
        let items = &channel.shelves[0].items;
        let cols = 5usize;
        let card_w = 296.0_f32;
        let card_h = 526.0_f32;
        let gap_x = 26.0_f32;
        let step_y = card_h + 28.0;
        let focused_idx = match nav.focus {
            FocusZone::ShelfCard { card, .. } => Some(card),
            _ => None,
        };
        let scroll_row = nav.shelf_scroll_y;
        for (idx, item) in items.iter().enumerate() {
            let row = idx / cols;
            if row < scroll_row || row >= scroll_row + 2 {
                continue;
            }
            let vis_row = row - scroll_row;
            let col = idx % cols;
            let cx = left + (col as f32) * (card_w + gap_x);
            let cy = content_y + (vis_row as f32) * step_y;
            if cy > LOGICAL_HEIGHT {
                continue;
            }
            let focused = focused_idx == Some(idx);
            draw_shorts_card(dl, item, cx, cy, card_w, card_h, focused, focus_pop);
        }
    } else if is_grid_mode {
        // 3-column grid (520x292 cards, D-pad row scrolling)
        let items = &channel.shelves[0].items;
        let cols = 3usize;
        let card_w = 520.0_f32;
        let card_h = 292.0_f32;
        let gap_x = 32.0_f32;
        let step_y = 418.0_f32;
        let focused_idx = match nav.focus {
            FocusZone::ShelfCard { card, .. } => Some(card),
            _ => None,
        };
        let scroll_row = nav.shelf_scroll_y;
        for (idx, item) in items.iter().enumerate() {
            let row = idx / cols;
            if row < scroll_row || row >= scroll_row + 2 {
                continue;
            }
            let vis_row = row - scroll_row;
            let col = idx % cols;
            let cx = left + (col as f32) * (card_w + gap_x);
            let cy = content_y + 14.0 + (vis_row as f32) * step_y;
            if cy > LOGICAL_HEIGHT {
                continue;
            }
            let focused = focused_idx == Some(idx);
            draw_yt_video_card(dl, item, cx, cy, card_w, card_h, focused, if focused { focus_pop } else { 0.0 }, false);
        }
    } else {
        // Home tab: horizontal shelves with 28px bold shelf titles
        let card_w = 500.0_f32;
        let card_h = 281.0_f32;
        let gap_x = 30.0_f32;
        let shelf_step = 428.0_f32;
        for (vis_row, (s_idx, shelf)) in channel.shelves.iter().enumerate().skip(nav.shelf_scroll_y).take(2).enumerate() {
            let sy = content_y + (vis_row as f32) * shelf_step;
            if sy > LOGICAL_HEIGHT {
                break;
            }
            dl.text(left, sy, 28.0, TEXT_PRIMARY, true, &shelf.title);
            let scroll = nav.shelf_scroll_x(s_idx);
            for (vis_col, (idx, item)) in shelf.items.iter().enumerate().skip(scroll).take(4).enumerate() {
                let cx = left + (vis_col as f32) * (card_w + gap_x);
                if cx > LOGICAL_WIDTH {
                    break;
                }
                let cy = sy + 44.0;
                let focused = matches!(nav.focus, FocusZone::ShelfCard { shelf: fs, card } if fs == s_idx && card == idx);
                draw_yt_video_card(dl, item, cx, cy, card_w, card_h, focused, if focused { focus_pop } else { 0.0 }, false);
            }
        }
    }
}

/// 1:1 Official YouTube for TV (Cobalt) Playlist Screen.
pub fn draw_playlist_screen(
    dl: &mut DrawList,
    pl: &Playlist,
    selected_idx: usize,
    action_focus: Option<usize>,
    focus_pop: f32,
) {
    let left = CONTENT_LEFT + 20.0;

    // Soft YouTube TV ambient gradient backdrop (#202228 -> #0F0F0F)
    dl.gradient_rect(0.0, 0.0, LOGICAL_WIDTH, 520.0, 0.0, [0x20, 0x22, 0x28, 0xFF], BG_CANVAS);
    dl.gradient_rect(0.0, 0.0, left + 520.0, LOGICAL_HEIGHT, 0.0, [0x20, 0x22, 0x28, 0xCC], BG_CANVAS);

    // Left pinned column (w = 500px)
    let col_x = left;
    let cover_x = col_x + 20.0;
    let cover_y = 78.0;
    let cover_w = 460.0;
    let cover_h = 259.0;

    // Playlist stack effect above cover (2 translucent rounded bars)
    dl.rounded_rect(cover_x + 22.0, cover_y - 16.0, cover_w - 44.0, 6.0, 3.0, [0xFF, 0xFF, 0xFF, 0x26], None);
    dl.rounded_rect(cover_x + 11.0, cover_y - 8.0, cover_w - 22.0, 6.0, 3.0, [0xFF, 0xFF, 0xFF, 0x48], None);

    // Large 16:9 cover (460x259, r=16)
    dl.rounded_rect(cover_x, cover_y, cover_w, cover_h, 16.0, [0x1E, 0x20, 0x26, 0xFF], None);
    if let Some(first) = pl.items.first() {
        if !first.thumbnail_url.is_empty() {
            dl.image(&first.video_id, cover_x, cover_y, cover_w, cover_h, 16.0);
        } else {
            dl.gradient_rect(cover_x, cover_y, cover_w, cover_h, 16.0, [0x2E, 0x32, 0x3D, 0xFF], [0x17, 0x19, 0x20, 0xFF]);
        }
    } else {
        dl.gradient_rect(cover_x, cover_y, cover_w, cover_h, 16.0, [0x2E, 0x32, 0x3D, 0xFF], [0x17, 0x19, 0x20, 0xFF]);
    }

    // Compact badge: ПЛЕЙЛИСТ or ДЖЕМ • МИКС
    let badge = if pl.is_mix { "ДЖЕМ • МИКС" } else { "ПЛЕЙЛИСТ" };
    let badge_w = measure_text(badge, 15.5, true) + 22.0;
    let badge_bg = if pl.is_mix { YT_RED } else { [0x2D, 0x30, 0x3A, 0xFF] };
    dl.rounded_rect(cover_x, 358.0, badge_w, 28.0, 6.0, badge_bg, None);
    dl.text(cover_x + 11.0, 364.0, 15.5, TEXT_PRIMARY, true, badge);

    // 2-line wrapped title (32px bold)
    let (tl1, tl2) = wrap_two_lines_panel(&pl.title, 32.0, true, cover_w);
    dl.text_clipped(cover_x, 400.0, 32.0, TEXT_PRIMARY, true, &tl1, cover_w);
    let meta_y = if !tl2.is_empty() {
        dl.text_clipped(cover_x, 440.0, 32.0, TEXT_PRIMARY, true, &tl2, cover_w);
        488.0
    } else {
        446.0
    };

    // Author + video count
    let count_str = pl
        .video_count_text
        .clone()
        .unwrap_or_else(|| format!("{} видео", pl.items.len()));
    let meta_line = match pl.author.as_deref().filter(|a| !a.trim().is_empty()) {
        Some(author) => format!("{}  •  {}", author, count_str),
        None => count_str,
    };
    dl.text_clipped(cover_x, meta_y, 20.0, TEXT_SECONDARY, false, meta_line, cover_w);

    // Two focusable YouTube TV pill buttons (h=54px, r=27px)
    let btn_y0 = meta_y + 48.0;
    let btn_h = 54.0;
    let buttons: [(IconKind, &str); 2] = [
        (IconKind::Play, "Воспроизвести все"),
        (IconKind::Playlist, "Перемешать"),
    ];
    let pop = focus_pop.clamp(0.0, 1.0);
    for (bi, &(icon, label)) in buttons.iter().enumerate() {
        let by = btn_y0 + (bi as f32) * (btn_h + 14.0);
        let focused = action_focus == Some(bi);
        let grow = if focused { 4.0 * pop } else { 0.0 };
        let bx = cover_x - grow * 0.5;
        let bw = cover_w + grow;
        let bg = if focused {
            FOCUS_RING
        } else if bi == 0 {
            [0x2E, 0x30, 0x38, 0xFF]
        } else {
            BG_SURFACE
        };
        let fg = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
        let stroke = if focused { Some((3.5, FOCUS_RING)) } else { None };
        dl.rounded_rect(bx, by, bw, btn_h, 27.0, bg, stroke);
        let lw = measure_text(label, 21.0, true);
        let total_w = 26.0 + 12.0 + lw;
        let start_x = bx + (bw - total_w) * 0.5;
        dl.icon(icon, start_x + 12.0, by + btn_h * 0.5, 22.0, fg);
        dl.text(start_x + 34.0, by + 16.0, 21.0, fg, true, label);
    }

    // Right track column (x = left + 548, w = 1180)
    let rx = left + 548.0;
    let rw = 1180.0;
    let row_h = 112.0;
    let row_gap = 12.0;
    let row_step = row_h + row_gap;
    let scroll = selected_idx.saturating_sub(5);
    for (vis_row, (idx, item)) in pl.items.iter().enumerate().skip(scroll).take(8).enumerate() {
        let ry = 48.0 + (vis_row as f32) * row_step;
        if ry > LOGICAL_HEIGHT {
            break;
        }
        let focused = action_focus.is_none() && idx == selected_idx;
        let bg = if focused { BG_CHIP_ACTIVE } else { [0x1A, 0x1A, 0x1E, 0xFF] };
        let fg1 = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
        let fg2 = if focused { [0x33, 0x33, 0x33, 0xFF] } else { TEXT_SECONDARY };
        let stroke = if focused { Some((3.5, FOCUS_RING)) } else { None };
        dl.rounded_rect(rx, ry, rw, row_h, 14.0, bg, stroke);

        // Track number
        let num_str = format!("{}", idx + 1);
        let nw = measure_text(&num_str, 20.0, true);
        dl.text(rx + 28.0 - nw * 0.5, ry + 45.0, 20.0, fg2, true, num_str);

        // 16:9 preview thumbnail (176x99, r=10) with duration / LIVE / progress bar
        let tx = rx + 58.0;
        let ty = ry + 6.5;
        let tw = 176.0;
        let th = 99.0;
        dl.rounded_rect(tx, ty, tw, th, 10.0, [0x24, 0x26, 0x2E, 0xFF], None);
        if !item.thumbnail_url.is_empty() {
            dl.image(&item.video_id, tx, ty, tw, th, 10.0);
        } else {
            dl.gradient_rect(tx, ty, tw, th, 10.0, [0x2C, 0x30, 0x3A, 0xFF], [0x18, 0x1A, 0x20, 0xFF]);
        }
        if item.watched_progress > 0.01 {
            dl.rounded_rect(tx + 4.0, ty + th - 6.0, tw - 8.0, 3.5, 1.5, [0xFF, 0xFF, 0xFF, 0x4D], None);
            dl.rounded_rect(
                tx + 4.0,
                ty + th - 6.0,
                (tw - 8.0) * item.watched_progress.clamp(0.0, 1.0),
                3.5,
                1.5,
                YT_RED,
                None,
            );
        }
        if item.is_live {
            let lbl = "В ЭФИРЕ";
            let bw = measure_text(lbl, 13.5, true) + 14.0;
            dl.rounded_rect(tx + tw - bw - 6.0, ty + th - 26.0, bw, 20.0, 4.0, YT_LIVE_RED, None);
            dl.text(tx + tw - bw + 1.0, ty + th - 22.0, 13.5, TEXT_PRIMARY, true, lbl);
        } else if let Some(ref dur) = item.duration_text {
            if !dur.is_empty() {
                let bw = measure_text(dur, 14.5, true) + 12.0;
                dl.rounded_rect(tx + tw - bw - 6.0, ty + th - 26.0, bw, 20.0, 4.0, BG_BADGE_DURATION, None);
                dl.text(tx + tw - bw, ty + th - 22.0, 14.5, TEXT_PRIMARY, true, dur);
            }
        }

        // 2-line title + channel & views
        let text_x = tx + tw + 22.0;
        let text_w = rw - (text_x - rx) - 24.0;
        let (l1, l2) = wrap_two_lines_panel(&item.title, 22.0, true, text_w);
        dl.text_clipped(text_x, ry + 14.0, 22.0, fg1, true, &l1, text_w);
        let meta_row_y = if !l2.is_empty() {
            dl.text_clipped(text_x, ry + 42.0, 22.0, fg1, true, &l2, text_w);
            ry + 76.0
        } else {
            ry + 52.0
        };
        let mut sub = item.channel_name.clone();
        if let Some(ref v) = item.views_text {
            if !v.is_empty() {
                if !sub.is_empty() {
                    sub.push_str("  •  ");
                }
                sub.push_str(v);
            }
        }
        if !sub.is_empty() {
            dl.text_clipped(text_x, meta_row_y, 18.0, fg2, false, sub, text_w);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_shorts_overlay(
    dl: &mut DrawList,
    item: &VideoItem,
    idx: usize,
    total: usize,
    is_liked: bool,
    is_disliked: bool,
    subtitles_on: bool,
    comments_open: bool,
    pos_secs: f64,
    len_secs: f64,
    focused_rail: Option<usize>,
) {
    // Subtle dark vignette at bottom (keeps 9:16 video plane x=656..1264 transparent above)
    dl.gradient_rect(0.0, 740.0, LOGICAL_WIDTH, 340.0, 0.0, [0, 0, 0, 0], [0, 0, 0, 220]);

    // Bottom-center thin red progress bar directly under 9:16 video plane (x=656, w=608, h=4)
    let bar_x = 656.0_f32;
    let bar_w = 608.0_f32;
    let bar_y = 1068.0_f32;
    let frac = if len_secs > 0.1 { (pos_secs / len_secs).clamp(0.0, 1.0) as f32 } else { 0.0 };
    dl.rounded_rect(bar_x, bar_y, bar_w, 4.0, 2.0, [0xFF, 0xFF, 0xFF, 0x45], None);
    if frac > 0.005 {
        dl.rounded_rect(bar_x, bar_y, (bar_w * frac).max(6.0), 4.0, 2.0, YT_RED, None);
    }

    // Bottom-left metadata column (x = 64..620, cleanly outside 9:16 video plane)
    let lx = 64.0_f32;
    let lw = 556.0_f32;
    dl.rounded_rect(lx, 766.0, 112.0, 32.0, 8.0, YT_RED, None);
    dl.text(lx + 16.0, 773.0, 18.0, TEXT_PRIMARY, true, "SHORTS");
    dl.text(lx + 128.0, 773.0, 19.0, TEXT_SECONDARY, false, format!("{} / {}", idx + 1, total.max(1)));

    // Circular channel avatar (r=22px) + channel name
    let av_r = 22.0_f32;
    let av_y = 816.0_f32;
    let av_cx = lx + av_r;
    let av_cy = av_y + av_r;
    dl.circle(av_cx, av_cy, av_r, YT_RED);
    let init = item.channel_name.chars().next().unwrap_or('Y').to_uppercase().to_string();
    let iw = measure_text(&init, 20.0, true);
    dl.text(av_cx - iw * 0.5, av_cy - 11.0, 20.0, TEXT_PRIMARY, true, init);
    if item.channel_avatar_url.is_some() {
        if let Some(ref cid) = item.channel_id {
            dl.image(format!("av:{}", cid), lx, av_y, av_r * 2.0, av_r * 2.0, av_r);
        }
    }
    dl.text_clipped(lx + av_r * 2.0 + 14.0, av_y + 10.0, 23.0, TEXT_PRIMARY, true, &item.channel_name, lw - 60.0);

    // 2-line wrapped title + views + navigation hint
    let (l1, l2) = wrap_two_lines_panel(&item.title, 26.0, true, lw);
    dl.text_clipped(lx, 876.0, 26.0, TEXT_PRIMARY, true, &l1, lw);
    let meta_y = if !l2.is_empty() {
        dl.text_clipped(lx, 908.0, 26.0, TEXT_PRIMARY, true, &l2, lw);
        948.0
    } else {
        916.0
    };
    if let Some(ref v) = item.views_text {
        dl.text_clipped(lx, meta_y, 19.0, TEXT_SECONDARY, false, v, lw);
    }
    let hint = if focused_rail.is_some() {
        "Влево — к видео  •  OK — выбрать"
    } else {
        "▲▼ переключить  •  ► действия"
    };
    dl.text_clipped(lx, 1024.0, 17.0, TEXT_MUTED, false, hint, lw);

    // Right vertical stack of 5 circular YouTube TV buttons with labels
    let ax = 1352.0_f32;
    let neutral_bg = [0x21, 0x21, 0x21, 210];
    let actions: [(IconKind, &str, bool); 5] = [
        (IconKind::ThumbUp, "Нравится", is_liked),
        (IconKind::ThumbDown, "Не нравится", is_disliked),
        (IconKind::Playlist, "Комментарии", comments_open),
        (IconKind::Subtitles, "Субтитры", subtitles_on),
        (IconKind::User, "Канал", false),
    ];
    for (i, &(icon, label, active)) in actions.iter().enumerate() {
        let ay = 436.0 + (i as f32) * 114.0;
        let focused = focused_rail == Some(i);
        if focused {
            dl.rounded_rect(ax - 38.0, ay - 38.0, 76.0, 76.0, 38.0, [0, 0, 0, 0], Some((4.0, FOCUS_RING)));
        }
        let bg = if focused { FOCUS_RING } else if active { BG_CHIP_ACTIVE } else { neutral_bg };
        let fg = if focused || active { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
        dl.circle(ax, ay, 32.0, bg);
        dl.icon(icon, ax, ay, 28.0, fg);
        let tw = measure_text(label, 16.0, focused);
        let lcol = if focused { TEXT_PRIMARY } else { TEXT_SECONDARY };
        dl.text(ax - tw * 0.5, ay + 39.0, 16.0, lcol, focused, label);
    }
}

fn fmt_time(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars { s.to_string() } else { format!("{}…", s.chars().take(max_chars.saturating_sub(1)).collect::<String>()) }
}

pub fn description_lines(desc: &str) -> Vec<String> {
    let text = if desc.trim().is_empty() {
        "Автор не добавил описание к этому видео."
    } else {
        desc
    };
    wrap_lines(text, 42, 80)
}

pub fn description_scroll_rows(desc: &str) -> usize {
    1 + description_lines(desc).len()
}

pub fn parse_description_timestamp(line: &str) -> Option<f64> {
    for raw in line.split_whitespace() {
        let tok = raw.trim_matches(|c: char| !c.is_ascii_digit() && c != ':');
        let parts: Vec<&str> = tok.split(':').collect();
        if parts.len() == 2 && parts[1].len() == 2 {
            if let (Ok(m), Ok(s)) = (parts[0].parse::<u64>(), parts[1].parse::<u64>()) {
                if s < 60 {
                    return Some((m * 60 + s) as f64);
                }
            }
        } else if parts.len() == 3 && parts[1].len() == 2 && parts[2].len() == 2 {
            if let (Ok(h), Ok(m), Ok(s)) = (
                parts[0].parse::<u64>(),
                parts[1].parse::<u64>(),
                parts[2].parse::<u64>(),
            ) {
                if m < 60 && s < 60 {
                    return Some((h * 3600 + m * 60 + s) as f64);
                }
            }
        }
    }
    None
}

fn wrap_lines_ellipsis(text: &str, max_chars: usize, max_lines: usize) -> Vec<String> {
    let mut out = wrap_lines(text, max_chars, max_lines);
    let total_words = text.split_whitespace().count();
    let shown_words: usize = out.iter().map(|l| l.split_whitespace().count()).sum();
    if out.len() == max_lines && shown_words < total_words {
        if let Some(last) = out.last_mut() {
            if !last.ends_with("...") && !last.ends_with('…') {
                let kept: String = last.chars().take(max_chars.saturating_sub(3)).collect();
                *last = format!("{}...", kept.trim_end());
            }
        }
    }
    out
}

fn wrap_lines(text: &str, max_chars: usize, max_lines: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if cur.chars().count() + word.chars().count() + 1 > max_chars && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            if out.len() >= max_lines { return out; }
        }
        if !cur.is_empty() { cur.push(' '); }
        cur.push_str(word);
    }
    if !cur.is_empty() && out.len() < max_lines { out.push(cur); }
    out
}

/// Sleek, non-intrusive YouTube TV "Пропустить" SponsorBlock chip with category accent dot,
/// compact [OK] keycap, smooth slide/fade (`alpha`), and shrinking auto-hide progress bar (`progress`).
pub fn draw_sponsor_prompt(dl: &mut DrawList, category: &str, alpha: f32, osd_t: f32, progress: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.02 {
        return;
    }
    let label = format!("Пропустить: {}", sponsor_category_label_ru(category));
    let accent = sponsor_category_color(category);
    let text_w = measure_text(&label, 21.0, true);
    let key_w = 50.0;
    let bh = 54.0;
    let bw = (38.0_f32 + text_w + 18.0 + key_w + 18.0).clamp(260.0, 520.0);
    let bx = LOGICAL_WIDTH - 64.0 - bw + (1.0 - a) * 28.0;
    let by = 956.0 - osd_t.clamp(0.0, 1.0) * 344.0;

    // Frosted dark glass pill with subtle hairline border
    dl.rounded_rect(
        bx,
        by,
        bw,
        bh,
        27.0,
        mul_a_col([0x14, 0x14, 0x18, 0xE8], a),
        Some((1.5, mul_a_col([0xFF, 0xFF, 0xFF, 0x38], a))),
    );

    // Subtle shrinking countdown bar along the bottom edge
    let prog = progress.clamp(0.0, 1.0);
    if prog > 0.01 {
        let bar_max_w = bw - 44.0;
        dl.rounded_rect(
            bx + 22.0,
            by + bh - 5.0,
            bar_max_w,
            3.0,
            1.5,
            mul_a_col([0xFF, 0xFF, 0xFF, 0x1E], a),
            None,
        );
        dl.rounded_rect(
            bx + 22.0,
            by + bh - 5.0,
            bar_max_w * prog,
            3.0,
            1.5,
            mul_a_col(accent, a),
            None,
        );
    }

    // Category accent dot
    dl.circle(bx + 22.0, by + bh * 0.5 - 1.0, 5.5, mul_a_col(accent, a));

    // Clean localized label
    dl.text(bx + 38.0, by + 15.0, 21.0, mul_a_col(TEXT_PRIMARY, a), true, &label);

    // Compact [OK] keycap badge
    let kx = bx + bw - key_w - 14.0;
    let ky = by + 11.0;
    dl.rounded_rect(kx, ky, key_w, 30.0, 15.0, mul_a_col([0xFF, 0xFF, 0xFF, 0x24], a), None);
    let ok_w = measure_text("OK", 16.0, true);
    dl.text(kx + (key_w - ok_w) * 0.5, ky + 6.0, 16.0, mul_a_col(TEXT_PRIMARY, a), true, "OK");
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenuAction {
    GoToChannel,
    WatchLater,
    AddToPlaylist,
    AddToQueue,
    ToggleLike,
    NotInterested,
}

impl ContextMenuAction {
    pub const ALL: [ContextMenuAction; 6] = [
        ContextMenuAction::GoToChannel,
        ContextMenuAction::WatchLater,
        ContextMenuAction::AddToPlaylist,
        ContextMenuAction::AddToQueue,
        ContextMenuAction::ToggleLike,
        ContextMenuAction::NotInterested,
    ];

    pub fn icon(self) -> IconKind {
        match self {
            ContextMenuAction::GoToChannel => IconKind::User,
            ContextMenuAction::WatchLater => IconKind::Plus,
            ContextMenuAction::AddToPlaylist => IconKind::Playlist,
            ContextMenuAction::AddToQueue => IconKind::Next,
            ContextMenuAction::ToggleLike => IconKind::ThumbUp,
            ContextMenuAction::NotInterested => IconKind::ThumbDown,
        }
    }

    pub fn label_ru(self, is_wl: bool, is_liked: bool) -> &'static str {
        match self {
            ContextMenuAction::GoToChannel => "Перейти на канал",
            ContextMenuAction::WatchLater => {
                if is_wl { "Убрать из «Смотреть позже»" } else { "Смотреть позже" }
            }
            ContextMenuAction::AddToPlaylist => "Добавить в плейлист",
            ContextMenuAction::AddToQueue => "Добавить в очередь",
            ContextMenuAction::ToggleLike => {
                if is_liked { "Убрать отметку «Нравится»" } else { "Нравится" }
            }
            ContextMenuAction::NotInterested => "Не рекомендовать",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ContextMenuMode {
    Actions,
    PlaylistPicker {
        playlists: Vec<(String, String)>,
        loading: bool,
        error: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub item: VideoItem,
    pub selected_idx: usize,
    pub is_watch_later: bool,
    pub is_liked: bool,
    pub mode: ContextMenuMode,
}

impl ContextMenuState {
    pub fn new(item: VideoItem, is_watch_later: bool, is_liked: bool) -> Self {
        Self {
            item,
            selected_idx: 0,
            is_watch_later,
            is_liked,
            mode: ContextMenuMode::Actions,
        }
    }

    pub fn row_count(&self) -> usize {
        match &self.mode {
            ContextMenuMode::Actions => ContextMenuAction::ALL.len(),
            ContextMenuMode::PlaylistPicker { playlists, .. } => playlists.len().max(1),
        }
    }
}

pub fn draw_context_menu(dl: &mut DrawList, menu: &ContextMenuState, focus_pop: f32) {
    let pop = crate::animation::ease_out_back(focus_pop.clamp(0.0, 1.0));
    dl.rect(0.0, 0.0, LOGICAL_WIDTH, LOGICAL_HEIGHT, [0x00, 0x00, 0x00, 152]);

    let card_w = 660.0_f32;
    let is_picker = matches!(menu.mode, ContextMenuMode::PlaylistPicker { .. });
    let vis_rows = match &menu.mode {
        ContextMenuMode::Actions => ContextMenuAction::ALL.len(),
        ContextMenuMode::PlaylistPicker { playlists, .. } => playlists.len().clamp(1, 6),
    };
    let row_h = 66.0_f32;
    let header_h = 148.0_f32;
    let footer_h = 52.0_f32;
    let card_h = header_h + (vis_rows as f32) * row_h + footer_h + 20.0;
    let cx = (LOGICAL_WIDTH - card_w) * 0.5;
    let cy = (LOGICAL_HEIGHT - card_h) * 0.5;

    dl.rounded_rect(
        cx,
        cy,
        card_w,
        card_h,
        24.0,
        [0x18, 0x18, 0x1C, 0xF5],
        Some((1.5, [0xFF, 0xFF, 0xFF, 44])),
    );

    // Header: thumbnail + title + channel
    let thumb_x = cx + 28.0;
    let thumb_y = cy + 26.0;
    let thumb_w = 152.0_f32;
    let thumb_h = 86.0_f32;
    dl.image(&menu.item.video_id, thumb_x, thumb_y, thumb_w, thumb_h, 10.0);
    let tx = thumb_x + thumb_w + 20.0;
    let max_tw = card_w - (tx - cx) - 28.0;
    let (l1, l2) = wrap_two_lines_panel(&menu.item.title, 22.0, true, max_tw);
    dl.text_clipped(tx, thumb_y + 2.0, 22.0, TEXT_PRIMARY, true, &l1, max_tw);
    if !l2.is_empty() {
        dl.text_clipped(tx, thumb_y + 30.0, 22.0, TEXT_PRIMARY, true, &l2, max_tw);
    }
    let sub_line = if is_picker {
        "Выберите плейлист для сохранения"
    } else if !menu.item.channel_name.is_empty() {
        menu.item.channel_name.as_str()
    } else {
        "Действия с видео"
    };
    dl.text_clipped(tx, thumb_y + 62.0, 18.0, TEXT_SECONDARY, false, sub_line, max_tw);

    dl.rect(cx + 28.0, cy + header_h - 14.0, card_w - 56.0, 1.0, DIVIDER);

    let list_y = cy + header_h;
    match &menu.mode {
        ContextMenuMode::Actions => {
            for (i, action) in ContextMenuAction::ALL.iter().enumerate() {
                let focused = menu.selected_idx == i;
                let disabled = matches!(action, ContextMenuAction::GoToChannel) && menu.item.channel_id.is_none();
                let grow = if focused { 6.0 * pop } else { 0.0 };
                let rx = cx + 28.0 - grow * 0.5;
                let ry = list_y + (i as f32) * row_h;
                let rw = card_w - 56.0 + grow;
                let rh = 56.0_f32;
                let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
                let fg = if disabled {
                    if focused { [0x55, 0x55, 0x55, 0xFF] } else { TEXT_MUTED }
                } else if focused {
                    TEXT_ON_LIGHT
                } else {
                    TEXT_PRIMARY
                };
                let border = if focused { Some((3.5, FOCUS_RING)) } else { None };
                dl.rounded_rect(rx, ry, rw, rh, 14.0, bg, border);
                dl.icon(action.icon(), rx + 28.0, ry + rh * 0.5, 22.0, fg);
                let label = action.label_ru(menu.is_watch_later, menu.is_liked);
                dl.text_clipped(rx + 58.0, ry + 16.0, 22.0, fg, focused, label, rw - 88.0);
                if matches!(action, ContextMenuAction::AddToPlaylist) {
                    dl.text(rx + rw - 32.0, ry + 15.0, 22.0, fg, true, "›");
                }
            }
        }
        ContextMenuMode::PlaylistPicker { playlists, loading, error } => {
            if *loading {
                dl.text(cx + 36.0, list_y + 18.0, 21.0, TEXT_SECONDARY, false, "Загрузка плейлистов...");
            } else if let Some(err) = error {
                dl.text_clipped(cx + 36.0, list_y + 18.0, 20.0, [0xFF, 0x8A, 0x80, 0xFF], false, err, card_w - 72.0);
            } else if playlists.is_empty() {
                dl.text(cx + 36.0, list_y + 18.0, 21.0, TEXT_SECONDARY, false, "Доступные плейлисты не найдены");
            } else {
                let scroll_off = menu.selected_idx.saturating_sub(5);
                for (vis_i, (_pid, title)) in playlists.iter().skip(scroll_off).take(6).enumerate() {
                    let i = scroll_off + vis_i;
                    let focused = menu.selected_idx == i;
                    let grow = if focused { 6.0 * pop } else { 0.0 };
                    let rx = cx + 28.0 - grow * 0.5;
                    let ry = list_y + (vis_i as f32) * row_h;
                    let rw = card_w - 56.0 + grow;
                    let rh = 56.0_f32;
                    let bg = if focused { BG_CHIP_ACTIVE } else { BG_SURFACE };
                    let fg = if focused { TEXT_ON_LIGHT } else { TEXT_PRIMARY };
                    let border = if focused { Some((3.5, FOCUS_RING)) } else { None };
                    dl.rounded_rect(rx, ry, rw, rh, 14.0, bg, border);
                    dl.icon(IconKind::Playlist, rx + 28.0, ry + rh * 0.5, 22.0, fg);
                    dl.text_clipped(rx + 58.0, ry + 16.0, 22.0, fg, focused, title, rw - 82.0);
                }
            }
        }
    }

    let hint = if is_picker {
        "OK — сохранить в плейлист  •  Назад — вернуться"
    } else {
        "Вверх/Вниз — выбор  •  OK — выполнить  •  Назад — закрыть"
    };
    dl.text(cx + 32.0, cy + card_h - 36.0, 17.0, TEXT_MUTED, false, hint);
}

/// Draws a single 9:16 vertical Shorts card (296x526 default).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_shorts_card(
    dl: &mut DrawList,
    item: &VideoItem,
    cx: f32,
    cy: f32,
    card_w: f32,
    card_h: f32,
    focused: bool,
    focus_pop: f32,
) {
    let pad = if focused { 4.0 * focus_pop.clamp(0.0, 1.0) } else { 0.0 };
    let rx = cx - pad;
    let ry = cy - pad;
    let rw = card_w + pad * 2.0;
    let rh = card_h + pad * 2.0;

    dl.rounded_rect(rx, ry, rw, rh, 16.0, [0x1E, 0x20, 0x26, 0xFF], None);
    if !item.thumbnail_url.is_empty() {
        dl.image(&item.video_id, rx, ry, rw, rh, 16.0);
    } else {
        dl.gradient_rect(rx, ry, rw, rh, 16.0, [0x2C, 0x2E, 0x38, 0xFF], [0x16, 0x18, 0x1E, 0xFF]);
    }
    dl.gradient_rect(rx, ry + rh - 170.0, rw, 170.0, 16.0, [0, 0, 0, 0], [0, 0, 0, 215]);
    dl.rounded_rect(rx + 12.0, ry + 12.0, 88.0, 26.0, 6.0, YT_RED, None);
    dl.text(rx + 22.0, ry + 17.0, 15.0, TEXT_PRIMARY, true, "SHORTS");

    let text_w = rw - 28.0;
    let (l1, l2) = wrap_two_lines_panel(&item.title, 20.0, true, text_w);
    dl.text_clipped(rx + 14.0, ry + rh - 92.0, 20.0, TEXT_PRIMARY, true, &l1, text_w);
    if !l2.is_empty() {
        dl.text_clipped(rx + 14.0, ry + rh - 66.0, 20.0, TEXT_PRIMARY, true, &l2, text_w);
    }
    if let Some(ref v) = item.views_text {
        dl.text_clipped(rx + 14.0, ry + rh - 36.0, 16.5, TEXT_SECONDARY, false, v, text_w);
    }
    if focused {
        dl.rounded_rect(rx, ry, rw, rh, 16.0, [0, 0, 0, 0], Some((4.5, FOCUS_RING)));
    }
}
