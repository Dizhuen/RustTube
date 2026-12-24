//! `rusttube-subtitles`: TimedText (`json3` with ASR `aAppend`/`tOffsetMs`/`wWinId` & `WebVTT`)
//! parser, overlap-clamping cue engine, and track switcher.

use rusttube_core::error::Result;
use rusttube_core::json::JsonValue;
use rusttube_core::models::CaptionTrack;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCue { pub start_ms: u64, pub end_ms: u64, pub text: String }

#[derive(Debug, Default, Clone)]
pub struct SubtitleTrackData { pub language_code: String, pub cues: Vec<SubtitleCue> }

impl SubtitleTrackData {
    pub fn parse_json3(language_code: impl Into<String>, raw: &str) -> Result<Self> {
        let root = JsonValue::parse(raw)?;
        let mut cues: Vec<SubtitleCue> = Vec::new();
        if let Some(events) = root.get("events").and_then(JsonValue::as_array) {
            for ev in events {
                let start_ms = match ev.get("tStartMs").and_then(JsonValue::as_u64) {
                    Some(ms) => ms,
                    None => continue,
                };
                let dur_ms = ev.get("dDurationMs").and_then(JsonValue::as_u64).unwrap_or(2500);
                let is_append = ev.get("aAppend").and_then(JsonValue::as_u64).unwrap_or(0) == 1;
                let segs = match ev.get("segs").and_then(JsonValue::as_array) {
                    Some(s) => s,
                    None => continue,
                };
                let mut text = String::new();
                for s in segs {
                    if let Some(t) = s.get("utf8").and_then(JsonValue::as_str) {
                        text.push_str(t);
                    }
                }
                let normalized = text.replace("\r\n", "\n").trim().to_string();
                if normalized.is_empty() {
                    continue;
                }
                if is_append {
                    if let Some(last) = cues.last_mut() {
                        if !last.text.ends_with(&normalized) {
                            if !last.text.ends_with('\n') && !normalized.starts_with('\n') {
                                last.text.push('\n');
                            }
                            last.text.push_str(&normalized);
                        }
                        last.end_ms = last.end_ms.max(start_ms.saturating_add(dur_ms));
                        continue;
                    }
                }
                cues.push(SubtitleCue {
                    start_ms,
                    end_ms: start_ms.saturating_add(dur_ms),
                    text: normalized,
                });
            }
        }
        cues.sort_by_key(|c| c.start_ms);
        for i in 0..cues.len().saturating_sub(1) {
            let next_start = cues[i + 1].start_ms;
            if next_start > cues[i].start_ms && cues[i].end_ms >= next_start {
                cues[i].end_ms = next_start.saturating_sub(1);
            }
        }
        Ok(Self { language_code: language_code.into(), cues })
    }

    pub fn parse_vtt(language_code: impl Into<String>, raw: &str) -> Self {
        let mut cues = Vec::new();
        let mut lines = raw.lines().peekable();
        while let Some(line) = lines.next() {
            let trimmed = line.trim();
            if trimmed.contains("-->") {
                let parts: Vec<&str> = trimmed.split("-->").collect();
                if parts.len() == 2 {
                    if let (Some(start), Some(end)) = (
                        parse_vtt_ts(parts[0].trim()),
                        parse_vtt_ts(parts[1].split_whitespace().next().unwrap_or("")),
                    ) {
                        let mut text_lines = Vec::new();
                        while let Some(next_line) = lines.peek() {
                            if next_line.trim().is_empty() { lines.next(); break; }
                            text_lines.push(strip_vtt_tags(next_line.trim()));
                            lines.next();
                        }
                        let joined = text_lines.join("\n").trim().to_string();
                        if !joined.is_empty() {
                            cues.push(SubtitleCue { start_ms: start, end_ms: end, text: joined });
                        }
                    }
                }
            }
        }
        cues.sort_by_key(|c| c.start_ms);
        for i in 0..cues.len().saturating_sub(1) {
            let next_start = cues[i + 1].start_ms;
            if next_start > cues[i].start_ms && cues[i].end_ms >= next_start {
                cues[i].end_ms = next_start.saturating_sub(1);
            }
        }
        Self { language_code: language_code.into(), cues }
    }

    pub fn active_lines(&self, position_ms: u64) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for c in &self.cues {
            if position_ms >= c.start_ms && position_ms <= c.end_ms {
                for line in c.text.lines() {
                    let l = line.trim();
                    if !l.is_empty() && out.last().copied() != Some(l) {
                        out.push(l);
                    }
                }
            }
        }
        if out.len() > 2 {
            let keep_from = out.len() - 2;
            out.drain(0..keep_from);
        }
        out
    }

    pub fn ms_until_next_change(&self, position_ms: u64) -> Option<u64> {
        let mut best: Option<u64> = None;
        for c in &self.cues {
            if c.start_ms > position_ms {
                let d = c.start_ms - position_ms;
                best = Some(best.map_or(d, |b| b.min(d)));
                break;
            }
            if position_ms <= c.end_ms {
                let d = c.end_ms.saturating_add(1).saturating_sub(position_ms);
                best = Some(best.map_or(d, |b| b.min(d)));
            }
        }
        best
    }
}

pub fn timedtext_json3_url(track: &CaptionTrack, translate_to: Option<&str>) -> String {
    let sep = if track.base_url.contains('?') { '&' } else { '?' };
    let mut url = format!("{}{}fmt=json3", track.base_url, sep);
    if let Some(target) = translate_to {
        if track.is_translatable && !track.language_code.eq_ignore_ascii_case(target) {
            url.push_str("&tlang=");
            url.push_str(target);
        }
    }
    url
}

fn parse_vtt_ts(ts: &str) -> Option<u64> {
    let clean = ts.replace(',', ".");
    let parts: Vec<&str> = clean.split(':').collect();
    let (h, m, s_part) = match parts.len() {
        3 => (parts[0].parse::<u64>().ok()?, parts[1].parse::<u64>().ok()?, parts[2]),
        2 => (0, parts[0].parse::<u64>().ok()?, parts[1]),
        _ => return None,
    };
    let sec_parts: Vec<&str> = s_part.split('.').collect();
    let s = sec_parts[0].parse::<u64>().ok()?;
    let ms = sec_parts.get(1).map(|f| {
        let digits: String = f.chars().take_while(|c| c.is_ascii_digit()).take(3).collect();
        match digits.len() {
            1 => digits.parse::<u64>().unwrap_or(0) * 100,
            2 => digits.parse::<u64>().unwrap_or(0) * 10,
            3 => digits.parse::<u64>().unwrap_or(0),
            _ => 0,
        }
    }).unwrap_or(0);
    Some(((h * 3600 + m * 60 + s) * 1000) + ms)
}

fn strip_vtt_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch { '<' => in_tag = true, '>' => in_tag = false, _ if !in_tag => out.push(ch), _ => {} }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_json3_and_vtt_parsing() {
        let json3 = r#"{"events":[{"tStartMs":1000,"dDurationMs":4000,"segs":[{"utf8":"Привет, "},{"utf8":"мир!"}]},{"tStartMs":1500,"dDurationMs":2000,"aAppend":1,"segs":[{"utf8":"Вторая строка"}]},{"tStartMs":3000,"dDurationMs":2500,"segs":[{"utf8":"Новая фраза"}]}]}"#;
        let parsed = SubtitleTrackData::parse_json3("ru", json3).unwrap();
        assert_eq!(parsed.active_lines(1800), vec!["Привет, мир!", "Вторая строка"]);
        assert_eq!(parsed.active_lines(3200), vec!["Новая фраза"]);
        let vtt = "WEBVTT\n\n00:00:05.000 --> 00:00:08.500\n<c>Тест субтитров</c>\n";
        assert_eq!(SubtitleTrackData::parse_vtt("ru", vtt).active_lines(6000), vec!["Тест субтитров"]);
    }

    #[test]
    fn test_ms_until_next_change() {
        let json3 = r#"{"events":[{"tStartMs":1000,"dDurationMs":2000,"segs":[{"utf8":"Первая"}]},{"tStartMs":4000,"dDurationMs":1500,"segs":[{"utf8":"Вторая"}]}]}"#;
        let parsed = SubtitleTrackData::parse_json3("ru", json3).unwrap();
        assert_eq!(parsed.ms_until_next_change(500), Some(500));
        assert_eq!(parsed.ms_until_next_change(1000), Some(2001));
        assert_eq!(parsed.ms_until_next_change(3500), Some(500));
        assert_eq!(parsed.ms_until_next_change(5501), None);
    }
}
