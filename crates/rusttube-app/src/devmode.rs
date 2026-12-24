use rusttube_core::http::{HttpClient, HttpRequest};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum RemoteCommand {
    Search(String),
    PlayVideo(String),
    QueueVideo(String),
    PlayPause,
    SeekDelta(f64),
    Next,
    Previous,
    Back,
    DevModeUrl(String),
}

pub fn detect_lan_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_string()
}

pub fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let h1 = (bytes[i + 1] as char).to_digit(16);
                let h2 = (bytes[i + 2] as char).to_digit(16);
                if let (Some(a), Some(b)) = (h1, h2) {
                    out.push(((a << 4) | b) as u8);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_valid_yt_id(s: &str) -> bool {
    s.len() == 11
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Extracts an 11-character YouTube video ID from any standard URL or bare ID.
pub fn extract_youtube_video_id(input: &str) -> Option<String> {
    let s = input.trim();
    if is_valid_yt_id(s) {
        return Some(s.to_string());
    }
    // Check `v=` query parameter
    if let Some(pos) = s.find("v=") {
        let after = &s[pos + 2..];
        let cand: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if is_valid_yt_id(&cand) {
            return Some(cand);
        }
    }
    // Check short/path formats: youtu.be/<id>, /shorts/<id>, /live/<id>, /embed/<id>
    for marker in &["youtu.be/", "/shorts/", "/live/", "/embed/"] {
        if let Some(pos) = s.find(marker) {
            let after = &s[pos + marker.len()..];
            let cand: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if is_valid_yt_id(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

pub fn normalize_devmode_url(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix(concat!("https", "://")) {
        let authority = rest.split(&['/', '?', '#'][..]).next().unwrap_or("");
        if authority.contains('@') {
            return None;
        }
        let host = authority.split(':').next().unwrap_or("");
        if !host.eq_ignore_ascii_case("developer.lge.com") {
            return None;
        }
        let after_host = &rest[authority.len()..];
        let (path_part, query_part) = match after_host.find('?') {
            Some(q) => (&after_host[..q], &after_host[q + 1..]),
            None => return None,
        };
        if path_part != "/secure/ResetDevModeSession.dev" {
            return None;
        }
        for pair in query_part.split('&') {
            if let Some(token_part) = pair.strip_prefix("sessionToken=") {
                let tok = token_part.split('#').next().unwrap_or("");
                if !tok.is_empty() && tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    return Some(format!(
                        concat!(
                            "https",
                            "://",
                            "developer.lge.com",
                            "/secure/ResetDevModeSession.dev?sessionToken={}"
                        ),
                        tok
                    ));
                }
            }
        }
        return None;
    }
    if s.starts_with(concat!("http", "://")) {
        return None;
    }
    if s.len() >= 32 && s.len() <= 128 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(format!(
            concat!(
                "https",
                "://",
                "developer.lge.com",
                "/secure/ResetDevModeSession.dev?sessionToken={}"
            ),
            s
        ));
    }
    None
}

pub fn renew_session(http: &Arc<dyn HttpClient>, url: &str) -> Result<String, String> {
    let req = HttpRequest::get(url).with_timeout_ms(10000);
    match http.execute(&req) {
        Ok(resp) => {
            if resp.status == 200 {
                Ok("Сессия LG DevMode продлена!".into())
            } else {
                Err(format!("Ошибка DevMode HTTP {}", resp.status))
            }
        }
        Err(e) => Err(format!("Ошибка сети DevMode: {}", e)),
    }
}

fn generate_session_pin() -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    std::process::id().hash(&mut h);
    if let Ok(d) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        d.as_nanos().hash(&mut h);
    }
    let val = h.finish() % 1_000_000;
    format!("{:06}", val)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..ab.len() {
        diff |= ab[i] ^ bb[i];
    }
    diff == 0
}

pub struct LocalPairingServer {
    pub local_url: String,
    #[allow(dead_code)]
    pub session_pin: String,
    stop_flag: Arc<AtomicBool>,
}

impl LocalPairingServer {
    pub fn start_with_remote<F>(on_cmd: F) -> std::io::Result<Self>
    where
        F: Fn(RemoteCommand) + Send + 'static,
    {
        let listener = TcpListener::bind("0.0.0.0:8765")
            .or_else(|_| TcpListener::bind("0.0.0.0:0"))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let lan_ip = detect_lan_ip();
        let session_pin = generate_session_pin();
        let local_url = format!("http://{}:{}/?token={}", lan_ip, port, session_pin);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let flag_bg = stop_flag.clone();
        let pin_bg = session_pin.clone();
        let lan_bg = lan_ip.clone();

        std::thread::spawn(move || {
            while !flag_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        handle_client(&mut stream, &on_cmd, &pin_bg, &lan_bg, port);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        });

        Ok(Self {
            local_url,
            session_pin,
            stop_flag,
        })
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Relaxed);
    }
}

impl Drop for LocalPairingServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn parse_form_field(body: &str, key: &str) -> String {
    for pair in body.split('&') {
        if let Some(eq) = pair.find('=') {
            if &pair[..eq] == key {
                return url_decode(&pair[eq + 1..]);
            }
        }
    }
    String::new()
}

fn is_allowed_host(host: &str, lan_ip: &str, port: u16) -> bool {
    let h = host.trim();
    if h.is_empty() {
        return false;
    }
    let allowed = [
        format!("{}:{}", lan_ip, port),
        format!("127.0.0.1:{}", port),
        format!("localhost:{}", port),
        lan_ip.to_string(),
        "127.0.0.1".to_string(),
        "localhost".to_string(),
    ];
    allowed.iter().any(|a| h.eq_ignore_ascii_case(a))
}

fn is_allowed_origin(origin: &str, lan_ip: &str, port: u16) -> bool {
    let o = origin.trim();
    if o.is_empty() {
        return true;
    }
    let rest = match o.strip_prefix("http://") {
        Some(r) => r,
        None => return false,
    };
    is_allowed_host(rest.trim_end_matches('/'), lan_ip, port)
}

fn handle_client<F>(stream: &mut TcpStream, on_cmd: &F, session_pin: &str, lan_ip: &str, port: u16)
where
    F: Fn(RemoteCommand) + Send + 'static,
{
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let _ = stream.set_nonblocking(false);

    let mut buf: Vec<u8> = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    let mut header_end: Option<usize> = None;

    while buf.len() < 16384 {
        let now = std::time::Instant::now();
        if now >= deadline {
            return;
        }
        let _ = stream.set_read_timeout(Some(deadline.saturating_duration_since(now)));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = find_header_end(&buf) {
                    header_end = Some(pos);
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let h_end = match header_end {
        Some(p) => p,
        None => return,
    };

    let headers_str = String::from_utf8_lossy(&buf[..h_end]).into_owned();
    let mut lines = headers_str.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("/");
    let (path, query_str) = match raw_path.find('?') {
        Some(q) => (&raw_path[..q], &raw_path[q + 1..]),
        None => (raw_path, ""),
    };

    let mut content_length: usize = 0;
    let mut host_hdr = String::new();
    let mut origin_hdr = String::new();
    let mut token_hdr = String::new();
    for line in lines {
        if let Some(colon) = line.find(':') {
            let name = line[..colon].trim();
            let val = line[colon + 1..].trim();
            if name.eq_ignore_ascii_case("Content-Length") {
                if let Ok(len) = val.parse::<usize>() {
                    content_length = len.min(8192);
                }
            } else if name.eq_ignore_ascii_case("Host") {
                host_hdr = val.to_string();
            } else if name.eq_ignore_ascii_case("Origin") {
                origin_hdr = val.to_string();
            } else if name.eq_ignore_ascii_case("X-RustTube-Token") {
                token_hdr = val.to_string();
            }
        }
    }

    if !is_allowed_host(&host_hdr, lan_ip, port) || !is_allowed_origin(&origin_hdr, lan_ip, port) {
        send_http_response(stream, "403 Forbidden", "<h1>403 Forbidden</h1>");
        return;
    }

    let body_start = h_end + 4;
    while buf.len() < body_start + content_length {
        let now = std::time::Instant::now();
        if now >= deadline {
            return;
        }
        let _ = stream.set_read_timeout(Some(deadline.saturating_duration_since(now)));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() >= body_start + content_length {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let body_end = (body_start + content_length).min(buf.len());
    let body = String::from_utf8_lossy(&buf[body_start..body_end]);

    let query_tok = parse_form_field(query_str, "token");
    let body_tok = parse_form_field(&body, "token");
    let authed = constant_time_eq(&query_tok, session_pin)
        || constant_time_eq(&token_hdr, session_pin)
        || constant_time_eq(&body_tok, session_pin);

    if !authed {
        send_http_response(stream, "401 Unauthorized", unauthorized_html());
        return;
    }

    if method == "GET" && path == "/" {
        let html = web_remote_html(session_pin);
        send_http_response(stream, "200 OK", &html);
    } else if method == "GET" && path == "/logs" {
        let html = logs_viewer_html(session_pin);
        send_http_response(stream, "200 OK", &html);
    } else if method == "GET" && path == "/logs/download" {
        let text = rusttube_core::logger::recent_logs();
        send_plain_download(stream, &text);
    } else if method == "POST" && path == "/remote/search" {
        let q = parse_form_field(&body, "query");
        if !q.trim().is_empty() {
            on_cmd(RemoteCommand::Search(q.trim().to_string()));
        }
        send_redirect_home(stream, session_pin);
    } else if method == "POST" && (path == "/remote/play" || path == "/remote/queue") {
        let raw = parse_form_field(&body, "url");
        if let Some(vid) = extract_youtube_video_id(&raw) {
            if path == "/remote/queue" {
                on_cmd(RemoteCommand::QueueVideo(vid));
            } else {
                on_cmd(RemoteCommand::PlayVideo(vid));
            }
            send_redirect_home(stream, session_pin);
        } else {
            send_http_response(stream, "400 Bad Request", &remote_video_error_html(session_pin));
        }
    } else if method == "POST" && path == "/remote/cmd" {
        let act = parse_form_field(&body, "action");
        match act.as_str() {
            "play_pause" => on_cmd(RemoteCommand::PlayPause),
            "back_10" => on_cmd(RemoteCommand::SeekDelta(-10.0)),
            "fwd_10" => on_cmd(RemoteCommand::SeekDelta(10.0)),
            "prev" => on_cmd(RemoteCommand::Previous),
            "next" => on_cmd(RemoteCommand::Next),
            "back" => on_cmd(RemoteCommand::Back),
            _ => {}
        }
        send_redirect_home(stream, session_pin);
    } else if method == "POST" && path == "/save" {
        let raw_url = parse_form_field(&body, "url");
        if let Some(clean_url) = normalize_devmode_url(&raw_url) {
            on_cmd(RemoteCommand::DevModeUrl(clean_url));
            send_http_response(stream, "200 OK", &pairing_success_html(session_pin));
        } else {
            send_http_response(stream, "400 Bad Request", &pairing_error_html(session_pin));
        }
    } else {
        send_http_response(stream, "404 Not Found", "<h1>404</h1>");
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    if buf.len() < 4 {
        return None;
    }
    let mut i = 0;
    while i + 3 < buf.len() {
        if buf[i] == b'\r' && buf[i + 1] == b'\n' && buf[i + 2] == b'\r' && buf[i + 3] == b'\n' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn send_redirect_home(stream: &mut TcpStream, token: &str) {
    let resp = format!(
        "HTTP/1.1 303 See Other\r\nLocation: /?token={}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        token
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn unauthorized_html() -> &'static str {
    r#"<!DOCTYPE html><html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>RustTube — Вход</title><style>body{background:#0f0f0f;color:#f1f1f1;font-family:sans-serif;display:flex;justify-content:center;padding:32px}.card{max-width:360px;width:100%;background:#1e1e1e;border-radius:14px;padding:20px}input,button{width:100%;box-sizing:border-box;padding:12px;border-radius:8px;margin-top:8px;font-size:15px}input{background:#121212;color:#fff;border:1px solid #383838}button{background:#ff0033;color:#fff;border:0;font-weight:bold}</style></head><body><div class="card"><h1>Введите 6-значный PIN с экрана ТВ</h1><form method="GET" action="/"><input type="text" name="token" placeholder="6-значный PIN" required><button type="submit">Войти</button></form></div></body></html>"#
}

fn send_plain_download(stream: &mut TcpStream, body: &str) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: attachment; filename=\"rusttube.log\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn logs_viewer_html(token: &str) -> String {
    let raw = rusttube_core::logger::recent_logs();
    let count = raw.lines().count();
    let path_str = rusttube_core::logger::current_log_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "(in-memory)".into());
    let body = html_escape(&raw);
    let tok = html_escape(token);
    format!(
        r#"<!DOCTYPE html><html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>RustTube — Журнал событий</title><style>body{{background:#0f0f0f;color:#f1f1f1;font-family:monospace;margin:0;padding:16px}}.bar{{display:flex;gap:10px;align-items:center;margin-bottom:12px;flex-wrap:wrap;font-family:sans-serif}}a.btn{{background:#272727;color:#f1f1f1;text-decoration:none;padding:8px 14px;border-radius:8px;font-weight:700}}a.btn.red{{background:#ff0000}}pre{{background:#161616;border:1px solid #2b2b2b;border-radius:10px;padding:12px;overflow:auto;max-height:80vh;font-size:12px;line-height:1.45;white-space:pre-wrap;word-break:break-word}}</style></head><body><div class="bar"><a class="btn" href="/?token={tok}">← Пульт</a><a class="btn red" href="/logs?token={tok}">Обновить ({cnt})</a><a class="btn" href="/logs/download?token={tok}">Скачать .log</a><span style="color:#aaa;font-size:12px">{path}</span></div><pre>{body}</pre></body></html>"#,
        tok = tok,
        cnt = count,
        path = html_escape(&path_str),
        body = body
    )
}

fn send_http_response(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn web_remote_html(token: &str) -> String {
    let tok = html_escape(token);
    let tmpl = r#"<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>RustTube — Веб-пульт и DevMode</title>
<style>
body{background:#0f0f0f;color:#f1f1f1;font-family:sans-serif;margin:0;padding:18px;display:flex;flex-direction:column;align-items:center;gap:16px}
.card{max-width:460px;width:100%;background:#1e1e1e;border-radius:14px;padding:18px;box-sizing:border-box}
h1{font-size:19px;margin:0 0 10px}
p{font-size:13px;color:#b8b8b8;line-height:1.45;margin:6px 0}
input{width:100%;box-sizing:border-box;padding:12px;border-radius:8px;border:1px solid #383838;background:#121212;color:#fff;font-size:15px;margin:8px 0}
button{width:100%;padding:12px;border:0;border-radius:8px;background:#ff0033;color:#fff;font-size:15px;font-weight:bold;cursor:pointer;margin-top:6px}
button.sec{background:#2d2d2d;color:#f1f1f1}
.grid{display:grid;grid-template-columns:repeat(3,1fr);gap:8px;margin-top:8px}
.row2{display:grid;grid-template-columns:1fr 1fr;gap:8px}
</style>
</head>
<body>
<div class="card">
<h1>Поиск на телевизоре</h1>
<form method="POST" action="/remote/search"><input type="hidden" name="token" value="__TOKEN__">
<input type="text" name="query" placeholder="Введите поисковый запрос..." required>
<button type="submit">Искать на ТВ</button>
</form>
</div>
<div class="card">
<h1>Открыть видео YouTube</h1>
<form method="POST" action="/remote/play"><input type="hidden" name="token" value="__TOKEN__">
<input type="text" name="url" placeholder="Ссылка youtube.com / youtu.be или ID видео" required>
<div class="row2">
<button type="submit">Воспроизвести</button>
<button type="submit" formaction="/remote/queue" class="sec">В очередь</button>
</div>
</form>
</div>
<div class="card">
<h1>Пульт плеера</h1>
<div class="grid">
<form method="POST" action="/remote/cmd"><input type="hidden" name="token" value="__TOKEN__"><input type="hidden" name="action" value="back_10"><button class="sec" type="submit">-10 сек</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="token" value="__TOKEN__"><input type="hidden" name="action" value="play_pause"><button type="submit">Пауза / Плей</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="token" value="__TOKEN__"><input type="hidden" name="action" value="fwd_10"><button class="sec" type="submit">+10 сек</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="token" value="__TOKEN__"><input type="hidden" name="action" value="prev"><button class="sec" type="submit">Пред.</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="token" value="__TOKEN__"><input type="hidden" name="action" value="back"><button class="sec" type="submit">Назад</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="token" value="__TOKEN__"><input type="hidden" name="action" value="next"><button class="sec" type="submit">След.</button></form>
</div>
</div>
<div class="card">
<h1>Продление LG DevMode</h1>
<p>Вставьте ссылку <code>ResetDevModeSession</code> из письма LG или <code>sessionToken</code>.</p>
<form method="POST" action="/save"><input type="hidden" name="token" value="__TOKEN__">
<input type="text" name="url" placeholder="Вставьте ссылку ResetDevModeSession или sessionToken" required>
<button type="submit" class="sec">Сохранить и продлить</button>
</form>
</div>
<div class="card"><h1>Диагностика</h1><a href="/logs?token=__TOKEN__" style="display:block;text-align:center;background:#272727;color:#f1f1f1;text-decoration:none;padding:11px;border-radius:10px;font-weight:700">Открыть журнал событий (/logs)</a></div>
</body>
</html>"#;
    tmpl.replace("__TOKEN__", &tok)
}

fn remote_video_error_html(token: &str) -> String {
    let tok = html_escape(token);
    r#"<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>RustTube — Ошибка</title>
<style>
body{background:#0f0f0f;color:#f1f1f1;font-family:sans-serif;margin:0;padding:24px;display:flex;justify-content:center}
.card{max-width:460px;width:100%;background:#1e1e1e;border-radius:14px;padding:22px;box-sizing:border-box}
h1{font-size:20px;color:#ff5252;margin:0 0 12px}
p{font-size:14px;color:#d0d0d0;line-height:1.45}
a{color:#3ea6ff}
</style>
</head>
<body>
<div class="card">
<h1>Видео не распознано</h1>
<p>Укажите корректную ссылку YouTube (<code>youtube.com/watch?v=...</code>, <code>youtu.be/...</code>) или 11-символьный ID видео.</p>
<p><a href="/?token=__TOKEN__">Вернуться к пульту</a></p>
</div>
</body>
</html>"#.replace("__TOKEN__", &tok)
}

fn pairing_success_html(token: &str) -> String {
    let tok = html_escape(token);
    r#"<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>RustTube — Готово</title>
<style>
body{background:#0f0f0f;color:#f1f1f1;font-family:sans-serif;margin:0;padding:24px;display:flex;justify-content:center}
.card{max-width:460px;width:100%;background:#1e1e1e;border-radius:14px;padding:22px;box-sizing:border-box}
h1{font-size:20px;color:#4caf50;margin:0 0 12px}
p{font-size:14px;color:#d0d0d0;line-height:1.45}
a{color:#3ea6ff}
</style>
</head>
<body>
<div class="card">
<h1>Ссылка сохранена!</h1>
<p>RustTube на ТВ уже продлевает сессию LG DevMode.</p>
<p><a href="/?token=__TOKEN__">Вернуться к веб-пульту</a></p>
</div>
</body>
</html>"#.replace("__TOKEN__", &tok)
}

fn pairing_error_html(token: &str) -> String {
    let tok = html_escape(token);
    r#"<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>RustTube — Ошибка</title>
<style>
body{background:#0f0f0f;color:#f1f1f1;font-family:sans-serif;margin:0;padding:24px;display:flex;justify-content:center}
.card{max-width:460px;width:100%;background:#1e1e1e;border-radius:14px;padding:22px;box-sizing:border-box}
h1{font-size:20px;color:#ff5252;margin:0 0 12px}
p{font-size:14px;color:#d0d0d0;line-height:1.45}
a{color:#3ea6ff}
</style>
</head>
<body>
<div class="card">
<h1>Некорректная ссылка</h1>
<p>Ожидается ссылка <code>ResetDevModeSession.dev?sessionToken=...</code> или hex-токен (32–128 символов).</p>
<p><a href="/?token=__TOKEN__">Попробовать снова</a></p>
</div>
</body>
</html>"#.replace("__TOKEN__", &tok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_url_decode() {
        assert_eq!(url_decode("hello+world"), "hello world");
        assert_eq!(url_decode("a%3Db%26c%3D1"), "a=b&c=1");
        assert_eq!(url_decode("%D0%9F%D1%80%D0%B8%D0%B2%D0%B5%D1%82"), "Привет");
    }

    #[test]
    fn test_extract_youtube_video_id() {
        assert_eq!(
            extract_youtube_video_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=12s").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            extract_youtube_video_id("https://youtu.be/dQw4w9WgXcQ?si=abc").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            extract_youtube_video_id("https://youtube.com/shorts/abc_123-XYZ").as_deref(),
            Some("abc_123-XYZ")
        );
        assert_eq!(
            extract_youtube_video_id("dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(extract_youtube_video_id("https://example.com/foo"), None);
    }

    #[test]
    fn test_normalize_devmode_url() {
        let token = "0123456789abcdef0123456789abcdef";
        let expected = format!(
            concat!(
                "https",
                "://",
                "developer.lge.com",
                "/secure/ResetDevModeSession.dev?sessionToken={}"
            ),
            token
        );
        assert_eq!(normalize_devmode_url(token).as_deref(), Some(expected.as_str()));
        assert_eq!(
            normalize_devmode_url(&format!("  {}  ", expected)).as_deref(),
            Some(expected.as_str())
        );
        let http_url = format!(
            concat!(
                "http",
                "://",
                "developer.lge.com",
                "/secure/ResetDevModeSession.dev?sessionToken={}"
            ),
            token
        );
        assert_eq!(normalize_devmode_url(&http_url), None);
        assert_eq!(normalize_devmode_url("shorttoken"), None);
        assert_eq!(normalize_devmode_url(concat!("https", "://", "example.com/")), None);
    }
}


#[cfg(test)]
mod p0_devmode_tests {
    use super::*;

    #[test]
    fn tz014_normalize_devmode_url_strict_https_and_host() {
        assert!(normalize_devmode_url("http://developer.lge.com/secure/ResetDevModeSession.dev?sessionToken=abc").is_none());
        assert!(normalize_devmode_url("https://evil.com/?developer.lge.com/secure/ResetDevModeSession.dev&sessionToken=abc").is_none());
        assert!(normalize_devmode_url("https://developer.lge.com@evil.com/secure/ResetDevModeSession.dev?sessionToken=abc").is_none());
        assert_eq!(
            normalize_devmode_url("https://developer.lge.com/secure/ResetDevModeSession.dev?sessionToken=abc123").as_deref(),
            Some("https://developer.lge.com/secure/ResetDevModeSession.dev?sessionToken=abc123")
        );
    }

    #[test]
    fn tz014_html_escape_escapes_quotes() {
        assert_eq!(html_escape(r#"<a href="x" title='y'>&"#), "&lt;a href=&quot;x&quot; title=&#39;y&#39;&gt;&amp;");
    }

    #[test]
    fn tz014_host_and_origin_validation() {
        assert!(is_allowed_host("192.168.1.50:8765", "192.168.1.50", 8765));
        assert!(!is_allowed_host("evil.example:8765", "192.168.1.50", 8765));
        assert!(is_allowed_origin("http://192.168.1.50:8765", "192.168.1.50", 8765));
        assert!(!is_allowed_origin("https://evil.example", "192.168.1.50", 8765));
    }
}
