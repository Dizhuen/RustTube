//! YouTube Lounge API (Cast / TV Pairing Code) client — pure `std`, zero dependencies.
//!
//! Allows pairing the official YouTube mobile app (Android/iOS) to RustTube via
//! "Link with TV code" (`youtube.com/api/lounge`), receiving remote commands
//! (play video, queue, play/pause, seek, next/previous, stop) over long-poll.

use crate::ClientProfile;
use rusttube_core::error::{Error, Result};
use rusttube_core::http::{url_encode, HttpClient, HttpRequest};
use rusttube_core::json::JsonValue;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const LOUNGE_GENERATE_SCREEN_ID: &str =
    "https://www.youtube.com/api/lounge/pairing/generate_screen_id";
const LOUNGE_GET_TOKEN_BATCH: &str =
    "https://www.youtube.com/api/lounge/pairing/get_lounge_token_batch";
const LOUNGE_GET_PAIRING_CODE: &str =
    "https://www.youtube.com/api/lounge/pairing/get_pairing_code";
const LOUNGE_BIND_URL: &str = "https://www.youtube.com/api/lounge/bc/bind";

#[derive(Debug, Clone, PartialEq)]
pub enum LoungeCommand {
    PlayVideo {
        video_id: String,
        start_secs: f64,
        list_id: Option<String>,
    },
    QueueVideo(String),
    Play,
    Pause,
    SeekTo(f64),
    Next,
    Previous,
    Stop,
    Connected(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoungePairingInfo {
    pub screen_id: String,
    pub lounge_token: String,
    pub raw_code: String,
    pub formatted_code: String,
}

/// Formats a 12-digit YouTube TV pairing code as `XXX XXX XXX XXX`.
pub fn format_pairing_code(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if digits.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(digits.len() + 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

fn with_tv_lounge_headers(req: HttpRequest) -> HttpRequest {
    req.with_header("User-Agent", ClientProfile::TvHtml5.user_agent())
        .with_header("Origin", "https://www.youtube.com")
        .with_header("Referer", "https://www.youtube.com/tv")
}

pub fn generate_screen_id(http: &Arc<dyn HttpClient>) -> Result<String> {
    let req = with_tv_lounge_headers(HttpRequest::get(LOUNGE_GENERATE_SCREEN_ID))
        .with_timeout_ms(10_000);
    let resp = http.execute(&req)?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(Error::Api(format!(
            "Lounge generate_screen_id HTTP {}",
            resp.status
        )));
    }
    let id = resp.text()?.trim().to_string();
    if id.is_empty() {
        return Err(Error::Api("Пустой screen_id от YouTube Lounge".into()));
    }
    Ok(id)
}

pub fn parse_lounge_token(json_str: &str) -> Result<String> {
    let root = JsonValue::parse(json_str)?;
    if let Some(tok) = root
        .path(&["screens"])
        .and_then(JsonValue::as_array)
        .and_then(|arr| arr.first())
        .and_then(|s| s.get("loungeToken"))
        .and_then(JsonValue::as_str)
    {
        if !tok.is_empty() {
            return Ok(tok.to_string());
        }
    }
    Err(Error::Api("Не удалось получить loungeToken".into()))
}

pub fn get_lounge_token(http: &Arc<dyn HttpClient>, screen_id: &str) -> Result<String> {
    let body = format!("screen_ids={}", url_encode(screen_id));
    let req = with_tv_lounge_headers(HttpRequest::post_form(LOUNGE_GET_TOKEN_BATCH, body))
        .with_timeout_ms(10_000);
    let resp = http.execute(&req)?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(Error::Api(format!(
            "Lounge get_lounge_token HTTP {}",
            resp.status
        )));
    }
    let txt = resp.text()?; parse_lounge_token(&txt)
}

pub fn get_pairing_code(
    http: &Arc<dyn HttpClient>,
    screen_id: &str,
    lounge_token: &str,
    device_name: &str,
) -> Result<String> {
    let body = format!(
        "access_type=permanent&app=youtube-tv&lounge_token={}&screen_id={}&screen_name={}",
        url_encode(lounge_token),
        url_encode(screen_id),
        url_encode(device_name),
    );
    let req = with_tv_lounge_headers(HttpRequest::post_form(LOUNGE_GET_PAIRING_CODE, body))
        .with_timeout_ms(10_000);
    let resp = http.execute(&req)?;
    if resp.status < 200 || resp.status >= 300 {
        return Err(Error::Api(format!(
            "Lounge get_pairing_code HTTP {}",
            resp.status
        )));
    }
    let code = resp.text()?.trim().to_string();
    if code.is_empty() {
        return Err(Error::Api("Пустой ТВ-код от YouTube Lounge".into()));
    }
    Ok(code)
}

/// Initializes (or reuses) a TV screen identity and fetches a fresh 12-digit pairing code.
pub fn request_pairing(
    http: &Arc<dyn HttpClient>,
    existing_screen_id: &str,
    device_name: &str,
) -> Result<LoungePairingInfo> {
    let screen_id = if existing_screen_id.trim().is_empty() {
        generate_screen_id(http)?
    } else {
        existing_screen_id.trim().to_string()
    };
    let lounge_token = get_lounge_token(http, &screen_id)?;
    let raw_code = get_pairing_code(http, &screen_id, &lounge_token, device_name)?;
    let formatted_code = format_pairing_code(&raw_code);
    Ok(LoungePairingInfo {
        screen_id,
        lounge_token,
        raw_code,
        formatted_code,
    })
}

#[derive(Debug, Default)]
pub struct ParsedBindBatch {
    pub sid: Option<String>,
    pub gsessionid: Option<String>,
    pub last_aid: Option<u64>,
    pub commands: Vec<LoungeCommand>,
}

/// Parses YouTube Lounge `bc/bind` chunked JSON array responses.
///
/// Format consists of one or more length-prefixed JSON arrays:
/// ```text
/// 123
/// [[0,["c","SID_VAL","",8]],[1,["S","GSESSION_VAL"]],[2,["setPlaylist",{"videoId":"dQw4w9WgXcQ","currentTime":"12.5"}]]]
/// ```
pub fn parse_bind_response(body: &str) -> ParsedBindBatch {
    let mut batch = ParsedBindBatch::default();
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return batch;
    }

    // Extract JSON array chunks by scanning top-level `[...]` blocks.
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            let start = i;
            let mut depth: i32 = 0;
            let mut in_str = false;
            let mut escape = false;
            let mut end = None;
            while i < bytes.len() {
                let b = bytes[i];
                if in_str {
                    if escape {
                        escape = false;
                    } else if b == b'\\' {
                        escape = true;
                    } else if b == b'"' {
                        in_str = false;
                    }
                } else if b == b'"' {
                    in_str = true;
                } else if b == b'[' {
                    depth += 1;
                } else if b == b']' {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i + 1);
                        i += 1;
                        break;
                    }
                }
                i += 1;
            }
            if let Some(e) = end {
                if let Ok(val) = JsonValue::parse(&trimmed[start..e]) {
                    process_event_array(&val, &mut batch);
                }
            }
        } else {
            i += 1;
        }
    }
    batch
}

fn process_event_array(val: &JsonValue, batch: &mut ParsedBindBatch) {
    let outer = match val.as_array() {
        Some(a) => a,
        None => return,
    };
    for entry in outer {
        let pair = match entry.as_array() {
            Some(p) if p.len() >= 2 => p,
            _ => continue,
        };
        if let Some(aid) = pair[0].as_u64() {
            batch.last_aid = Some(aid);
        }
        let payload = match pair[1].as_array() {
            Some(p) if !p.is_empty() => p,
            _ => continue,
        };
        let event_name = match payload[0].as_str() {
            Some(s) => s,
            None => continue,
        };
        match event_name {
            "c" => {
                if let Some(sid) = payload.get(1).and_then(JsonValue::as_str) {
                    if !sid.is_empty() {
                        batch.sid = Some(sid.to_string());
                    }
                }
            }
            "S" => {
                if let Some(gsid) = payload.get(1).and_then(JsonValue::as_str) {
                    if !gsid.is_empty() {
                        batch.gsessionid = Some(gsid.to_string());
                    }
                }
            }
            "setPlaylist" => {
                if let Some(obj) = payload.get(1) {
                    let vid = obj
                        .get("videoId")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("")
                        .trim();
                    if !vid.is_empty() {
                        let start_secs = obj
                            .get("currentTime")
                            .and_then(|v| {
                                v.as_f64()
                                    .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                            })
                            .unwrap_or(0.0);
                        let list_id = obj
                            .get("listId")
                            .and_then(JsonValue::as_str)
                            .filter(|s| !s.is_empty())
                            .map(String::from);
                        batch.commands.push(LoungeCommand::PlayVideo {
                            video_id: vid.to_string(),
                            start_secs,
                            list_id,
                        });
                    }
                }
            }
            "addVideo" => {
                if let Some(vid) = payload
                    .get(1)
                    .and_then(|o| o.get("videoId"))
                    .and_then(JsonValue::as_str)
                {
                    if !vid.trim().is_empty() {
                        batch.commands.push(LoungeCommand::QueueVideo(vid.trim().to_string()));
                    }
                }
            }
            "play" => batch.commands.push(LoungeCommand::Play),
            "pause" => batch.commands.push(LoungeCommand::Pause),
            "seekTo" => {
                if let Some(t) = payload.get(1).and_then(|o| o.get("newTime")).and_then(|v| {
                    v.as_f64()
                        .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
                }) {
                    batch.commands.push(LoungeCommand::SeekTo(t.max(0.0)));
                }
            }
            "next" => batch.commands.push(LoungeCommand::Next),
            "previous" => batch.commands.push(LoungeCommand::Previous),
            "stopVideo" => batch.commands.push(LoungeCommand::Stop),
            "loungeStatus" => {
                if let Some(devices_str) = payload
                    .get(1)
                    .and_then(|o| o.get("devices"))
                    .and_then(JsonValue::as_str)
                {
                    if let Ok(JsonValue::Array(devs)) = JsonValue::parse(devices_str) {
                        for d in devs {
                            if d.get("type").and_then(JsonValue::as_str) == Some("REMOTE_CONTROL") {
                                let name = d
                                    .get("name")
                                    .and_then(JsonValue::as_str)
                                    .unwrap_or("Телефон")
                                    .to_string();
                                batch.commands.push(LoungeCommand::Connected(name));
                                break;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// Handle to a running background Lounge long-poll listener.
fn build_bind_handshake_request(
    screen_id: &str,
    device_name: &str,
    token: &str,
    rid: u64,
) -> HttpRequest {
    let url = format!(
        "{}?device=LOUNGE_SCREEN&id={}&name={}&mdx-version=3&loungeIdToken={}&VER=8&v=2&RID={}&CVER=1",
        LOUNGE_BIND_URL,
        url_encode(screen_id),
        url_encode(device_name),
        url_encode(token),
        rid
    );
    with_tv_lounge_headers(HttpRequest::post_form(url, "count=0".into()))
        .with_timeout_ms(12_000)
}

fn build_bind_stream_request(
    screen_id: &str,
    device_name: &str,
    token: &str,
    sid: &str,
    gsessionid: &str,
    aid: u64,
) -> HttpRequest {
    let url = format!(
        "{}?device=LOUNGE_SCREEN&id={}&name={}&mdx-version=3&loungeIdToken={}&VER=8&v=2&RID=rpc&SID={}&gsessionid={}&AID={}&CI=0&TYPE=xmlhttp",
        LOUNGE_BIND_URL,
        url_encode(screen_id),
        url_encode(device_name),
        url_encode(token),
        url_encode(sid),
        url_encode(gsessionid),
        aid
    );
    with_tv_lounge_headers(HttpRequest::get(url))
        .with_timeout_ms(25_000)
}

pub struct LoungeListener {
    stop_flag: Arc<AtomicBool>,
}

impl LoungeListener {
    pub fn start<F>(
        http: Arc<dyn HttpClient>,
        screen_id: String,
        lounge_token: String,
        device_name: String,
        on_cmd: F,
    ) -> Self
    where
        F: Fn(LoungeCommand) + Send + 'static,
    {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_bg = stop_flag.clone();
        std::thread::spawn(move || {
            let mut token = lounge_token;
            let mut sid: Option<String> = None;
            let mut gsessionid: Option<String> = None;
            let mut aid: u64 = 0;
            let mut rid: u64 = 10_000;
            let mut backoff_ms: u64 = 1_000;

            while !stop_bg.load(Ordering::Relaxed) {
                if sid.is_none() || gsessionid.is_none() {
                    rid += 1;
                    let req = build_bind_handshake_request(&screen_id, &device_name, &token, rid);
                    match http.execute(&req) {
                        Ok(resp) if resp.status == 200 => {
                            let parsed = parse_bind_response(&resp.text().unwrap_or_default());
                            if parsed.sid.is_some() {
                                sid = parsed.sid;
                            }
                            if parsed.gsessionid.is_some() {
                                gsessionid = parsed.gsessionid;
                            }
                            if let Some(a) = parsed.last_aid {
                                aid = a;
                            }
                            for cmd in parsed.commands {
                                on_cmd(cmd);
                            }
                            backoff_ms = 1_000;
                        }
                        Ok(resp) if resp.status == 401 || resp.status == 403 => {
                            if let Ok(fresh) = get_lounge_token(&http, &screen_id) {
                                token = fresh;
                            }
                            sleep_interruptible(&stop_bg, backoff_ms);
                            backoff_ms = (backoff_ms * 2).min(15_000);
                        }
                        _ => {
                            sleep_interruptible(&stop_bg, backoff_ms);
                            backoff_ms = (backoff_ms * 2).min(15_000);
                        }
                    }
                    continue;
                }

                let cur_sid = match sid.as_deref() {
                    Some(s) => s,
                    None => continue,
                };
                let cur_gsid = match gsessionid.as_deref() {
                    Some(g) => g,
                    None => continue,
                };
                let req = build_bind_stream_request(&screen_id, &device_name, &token, cur_sid, cur_gsid, aid);
                match http.execute(&req) {
                    Ok(resp) if resp.status == 200 => {
                        let parsed = parse_bind_response(&resp.text().unwrap_or_default());
                        if let Some(a) = parsed.last_aid {
                            aid = a;
                        }
                        for cmd in parsed.commands {
                            on_cmd(cmd);
                        }
                        backoff_ms = 1_000;
                    }
                    Ok(resp) if resp.status == 400 || resp.status == 410 => {
                        // Session expired, re-handshake
                        sid = None;
                        gsessionid = None;
                        aid = 0;
                    }
                    Ok(resp) if resp.status == 401 || resp.status == 403 => {
                        sid = None;
                        gsessionid = None;
                        if let Ok(fresh) = get_lounge_token(&http, &screen_id) {
                            token = fresh;
                        }
                        sleep_interruptible(&stop_bg, backoff_ms);
                        backoff_ms = (backoff_ms * 2).min(15_000);
                    }
                    _ => {
                        // Long-poll timeout or transient network error; retry cleanly
                        sleep_interruptible(&stop_bg, 500);
                    }
                }
            }
        });
        Self { stop_flag }
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}

impl Drop for LoungeListener {
    fn drop(&mut self) {
        self.stop();
    }
}

fn sleep_interruptible(stop: &AtomicBool, total_ms: u64) {
    let mut waited = 0u64;
    while waited < total_ms && !stop.load(Ordering::Relaxed) {
        let step = (total_ms - waited).min(100);
        std::thread::sleep(Duration::from_millis(step));
        waited += step;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_pairing_code() {
        assert_eq!(format_pairing_code("123456789012"), "123 456 789 012");
        assert_eq!(format_pairing_code("123-456-789-012"), "123 456 789 012");
        assert_eq!(format_pairing_code(""), "");
    }

    #[test]
    fn test_parse_lounge_token() {
        let json = r#"{"screens":[{"screenId":"abc","loungeToken":"tok_xyz_123"}]}"#;
        assert_eq!(parse_lounge_token(json).unwrap(), "tok_xyz_123");
    }

    #[test]
    fn test_parse_bind_response_events() {
        let raw = concat!(
            "140\n",
            "[[0,[\"c\",\"SID12345\",\"\",8]],[1,[\"S\",\"GSID999\"]]]\n",
            "180\n",
            "[[2,[\"setPlaylist\",{\"videoId\":\"dQw4w9WgXcQ\",\"currentTime\":\"42.5\",\"listId\":\"PL123\"}]],",
            "[3,[\"seekTo\",{\"newTime\":\"105.0\"}]],[4,[\"pause\"]],[5,[\"addVideo\",{\"videoId\":\"abc12345678\"}]]]"
        );
        let parsed = parse_bind_response(raw);
        assert_eq!(parsed.sid.as_deref(), Some("SID12345"));
        assert_eq!(parsed.gsessionid.as_deref(), Some("GSID999"));
        assert_eq!(parsed.last_aid, Some(5));
        assert_eq!(parsed.commands.len(), 4);
        assert_eq!(
            parsed.commands[0],
            LoungeCommand::PlayVideo {
                video_id: "dQw4w9WgXcQ".into(),
                start_secs: 42.5,
                list_id: Some("PL123".into()),
            }
        );
        assert_eq!(parsed.commands[1], LoungeCommand::SeekTo(105.0));
        assert_eq!(parsed.commands[2], LoungeCommand::Pause);
        assert_eq!(parsed.commands[3], LoungeCommand::QueueVideo("abc12345678".into()));
    }

    #[test]
    fn test_lounge_bind_requests_include_tv_headers() {
        let post_req = build_bind_handshake_request("scr1", "RustTube TV", "tok1", 10_001);
        let get_req = build_bind_stream_request("scr1", "RustTube TV", "tok1", "SID1", "GSID1", 3);

        for req in [&post_req, &get_req] {
            let ua = req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("User-Agent")).map(|(_, v)| v.as_str());
            let origin = req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("Origin")).map(|(_, v)| v.as_str());
            let referer = req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("Referer")).map(|(_, v)| v.as_str());
            assert_eq!(ua, Some(ClientProfile::TvHtml5.user_agent()));
            assert_eq!(origin, Some("https://www.youtube.com"));
            assert_eq!(referer, Some("https://www.youtube.com/tv"));
        }
        let ct = post_req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Content-Type"))
            .map(|(_, v)| v.as_str());
        assert_eq!(ct, Some("application/x-www-form-urlencoded"));
    }
}
