//! Return YouTube Dislike (RYD) and DeArrow (anti-clickbait titles) clients — pure `std`.

use rusttube_core::error::Result;
use rusttube_core::http::{url_encode, HttpClient, HttpRequest};
use rusttube_core::json::JsonValue;
use rusttube_core::sha256::sha256_hex;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct RydVotes {
    pub likes: u64,
    pub dislikes: u64,
    pub rating: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeArrowBranding {
    pub title: Option<String>,
    pub original: bool,
}

/// Formats a vote count compactly in Russian (e.g., `842`, `1,4 тыс.`, `23 тыс.`, `1,2 млн`).
pub fn format_compact_count_ru(n: u64) -> String {
    if n >= 1_000_000 {
        let v = n as f64 / 1_000_000.0;
        if v >= 10.0 {
            format!("{} млн", v.round() as u64)
        } else {
            format!("{} млн", format!("{:.1}", v).replace('.', ","))
        }
    } else if n >= 1_000 {
        let v = n as f64 / 1_000.0;
        if v >= 10.0 {
            format!("{} тыс.", v.round() as u64)
        } else {
            format!("{} тыс.", format!("{:.1}", v).replace('.', ","))
        }
    } else {
        n.to_string()
    }
}

pub fn parse_ryd_votes(json_str: &str) -> Result<RydVotes> {
    let root = JsonValue::parse(json_str)?;
    let likes = root.get("likes").and_then(JsonValue::as_u64).unwrap_or(0);
    let dislikes = root.get("dislikes").and_then(JsonValue::as_u64).unwrap_or(0);
    let rating = root.get("rating").and_then(JsonValue::as_f64).unwrap_or(0.0);
    Ok(RydVotes {
        likes,
        dislikes,
        rating,
    })
}

pub fn fetch_ryd_votes(http: &Arc<dyn HttpClient>, video_id: &str) -> Result<RydVotes> {
    let url = format!(
        "https://returnyoutubedislikeapi.com/votes?videoId={}",
        url_encode(video_id)
    );
    let req = HttpRequest::get(url).with_timeout_ms(4_500);
    let resp = http.execute(&req)?;
    if resp.status != 200 {
        return Err(rusttube_core::error::Error::Api(format!(
            "RYD HTTP {}",
            resp.status
        )));
    }
    let txt = resp.text()?; parse_ryd_votes(&txt)
}

pub fn parse_dearrow_branding(json_str: &str, video_id: &str) -> Option<DeArrowBranding> {
    let root = JsonValue::parse(json_str).ok()?;
    let entry = root.get(video_id)?;
    let titles = entry.get("titles").and_then(JsonValue::as_array)?;
    for t in titles {
        let votes = t.get("votes").and_then(JsonValue::as_f64).unwrap_or(0.0);
        if votes < 0.0 {
            continue;
        }
        let title_raw = t.get("title").and_then(JsonValue::as_str).unwrap_or("").trim();
        if title_raw.is_empty() {
            continue;
        }
        // DeArrow uses `>` prefix to indicate sentence-case formatting of original title; strip leading `>` markers cleanly.
        let clean = title_raw.replace('>', "");
        let original = t.get("original").and_then(JsonValue::as_bool).unwrap_or(false);
        return Some(DeArrowBranding {
            title: Some(clean.trim().to_string()),
            original,
        });
    }
    None
}

pub fn fetch_dearrow_branding(
    http: &Arc<dyn HttpClient>,
    video_id: &str,
) -> Option<DeArrowBranding> {
    let prefix = &sha256_hex(video_id.as_bytes())[..4];
    let url = format!("https://sponsor.ajay.app/api/branding/{}", prefix);
    let req = HttpRequest::get(url).with_timeout_ms(4_500);
    let resp = http.execute(&req).ok()?;
    if resp.status != 200 {
        return None;
    }
    let txt = resp.text().ok()?; parse_dearrow_branding(&txt, video_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_compact_count_ru() {
        assert_eq!(format_compact_count_ru(520), "520");
        assert_eq!(format_compact_count_ru(1_450), "1,4 тыс.");
        assert_eq!(format_compact_count_ru(23_400), "23 тыс.");
        assert_eq!(format_compact_count_ru(1_250_000), "1,2 млн");
    }

    #[test]
    fn test_parse_ryd_votes() {
        let json = r#"{"id":"abc","likes":12345,"dislikes":678,"rating":4.8}"#;
        let v = parse_ryd_votes(json).unwrap();
        assert_eq!(v.likes, 12345);
        assert_eq!(v.dislikes, 678);
        assert!((v.rating - 4.8).abs() < 0.001);
    }

    #[test]
    fn test_parse_dearrow_branding() {
        let json = r#"{"dQw4w9WgXcQ":{"titles":[{"title":"Rick Astley - Never Gonna Give You Up","original":false,"votes":12}]}}"#;
        let b = parse_dearrow_branding(json, "dQw4w9WgXcQ").unwrap();
        assert_eq!(
            b.title.as_deref(),
            Some("Rick Astley - Never Gonna Give You Up")
        );
        assert!(!b.original);
    }
}
