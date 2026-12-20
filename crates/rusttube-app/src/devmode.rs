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
    if s.starts_with(concat!("https", "://")) || s.starts_with(concat!("http", "://")) {
        if let Some(pos) = s.find("sessionToken=") {
            let after = &s[pos + "sessionToken=".len()..];
            let token_part = after.split('&').next().unwrap_or("");
            if !token_part.is_empty()
                && s.contains(concat!("developer.lge.com", "/secure/ResetDevModeSession.dev"))
            {
                return Some(s.to_string());
            }
        }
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

pub struct LocalPairingServer {
    pub local_url: String,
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
        let local_url = format!("http://{}:{}/", detect_lan_ip(), port);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let flag_bg = stop_flag.clone();

        std::thread::spawn(move || {
            while !flag_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        handle_client(&mut stream, &on_cmd);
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

fn handle_client<F>(stream: &mut TcpStream, on_cmd: &F)
where
    F: Fn(RemoteCommand) + Send + 'static,
{
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));

    let mut buf: Vec<u8> = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    let mut header_end: Option<usize> = None;

    while buf.len() < 16384 {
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
    let path = parts.next().unwrap_or("/");

    let mut content_length: usize = 0;
    for line in lines {
        if let Some(colon) = line.find(':') {
            let name = line[..colon].trim();
            if name.eq_ignore_ascii_case("Content-Length") {
                if let Ok(len) = line[colon + 1..].trim().parse::<usize>() {
                    content_length = len.min(8192);
                }
            }
        }
    }

    let body_start = h_end + 4;
    while buf.len() < body_start + content_length {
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

    if method == "GET" && (path == "/" || path.starts_with("/?")) {
        send_http_response(stream, "200 OK", web_remote_html());
    } else if method == "GET" && (path == "/logs" || path.starts_with("/logs?")) {
        let html = logs_viewer_html();
        send_http_response(stream, "200 OK", &html);
    } else if method == "GET" && path == "/logs/download" {
        let text = rusttube_core::logger::recent_logs();
        send_plain_download(stream, &text);
    } else if method == "POST" && path == "/remote/search" {
        let q = parse_form_field(&body, "query");
        if !q.trim().is_empty() {
            on_cmd(RemoteCommand::Search(q.trim().to_string()));
        }
        send_redirect_home(stream);
    } else if method == "POST" && (path == "/remote/play" || path == "/remote/queue") {
        let raw = parse_form_field(&body, "url");
        if let Some(vid) = extract_youtube_video_id(&raw) {
            if path == "/remote/queue" {
                on_cmd(RemoteCommand::QueueVideo(vid));
            } else {
                on_cmd(RemoteCommand::PlayVideo(vid));
            }
            send_redirect_home(stream);
        } else {
            send_http_response(stream, "400 Bad Request", remote_video_error_html());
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
        send_redirect_home(stream);
    } else if method == "POST" && path == "/save" {
        let raw_url = parse_form_field(&body, "url");
        if let Some(clean_url) = normalize_devmode_url(&raw_url) {
            on_cmd(RemoteCommand::DevModeUrl(clean_url));
            send_http_response(stream, "200 OK", pairing_success_html());
        } else {
            send_http_response(stream, "400 Bad Request", pairing_error_html());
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

fn send_redirect_home(stream: &mut TcpStream) {
    let resp = "HTTP/1.1 303 See Other\r\nLocation: /\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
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

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn logs_viewer_html() -> String {
    let raw = rusttube_core::logger::recent_logs();
    let count = raw.lines().count();
    let path_str = rusttube_core::logger::current_log_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "(in-memory)".into());
    let body = html_escape(&raw);
    format!(
        r#"<!DOCTYPE html><html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>RustTube — Журнал событий</title><style>body{{background:#0f0f0f;color:#f1f1f1;font-family:monospace;margin:0;padding:16px}}.bar{{display:flex;gap:10px;align-items:center;margin-bottom:12px;flex-wrap:wrap;font-family:sans-serif}}a.btn{{background:#272727;color:#f1f1f1;text-decoration:none;padding:8px 14px;border-radius:8px;font-weight:700}}a.btn.red{{background:#ff0000}}pre{{background:#161616;border:1px solid #2b2b2b;border-radius:10px;padding:12px;overflow:auto;max-height:80vh;font-size:12px;line-height:1.45;white-space:pre-wrap;word-break:break-word}}</style></head><body><div class="bar"><a class="btn" href="/">← Пульт</a><a class="btn red" href="/logs">Обновить ({})</a><a class="btn" href="/logs/download">Скачать .log</a><span style="color:#aaa;font-size:12px">{}</span></div><pre>{}</pre><div class="card"><h1>Диагностика</h1><a href="/logs" style="display:block;text-align:center;background:#272727;color:#f1f1f1;text-decoration:none;padding:11px;border-radius:10px;font-weight:700">Открыть журнал событий (/logs)</a></div></body></html>"#,
        count,
        html_escape(&path_str),
        body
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

fn web_remote_html() -> &'static str {
    r#"<!DOCTYPE html>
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
<form method="POST" action="/remote/search">
<input type="text" name="query" placeholder="Введите поисковый запрос..." required>
<button type="submit">Искать на ТВ</button>
</form>
</div>
<div class="card">
<h1>Открыть видео YouTube</h1>
<form method="POST" action="/remote/play">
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
<form method="POST" action="/remote/cmd"><input type="hidden" name="action" value="back_10"><button class="sec" type="submit">-10 сек</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="action" value="play_pause"><button type="submit">Пауза / Плей</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="action" value="fwd_10"><button class="sec" type="submit">+10 сек</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="action" value="prev"><button class="sec" type="submit">Пред.</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="action" value="back"><button class="sec" type="submit">Назад</button></form>
<form method="POST" action="/remote/cmd"><input type="hidden" name="action" value="next"><button class="sec" type="submit">След.</button></form>
</div>
</div>
<div class="card">
<h1>Продление LG DevMode</h1>
<p>Вставьте ссылку <code>ResetDevModeSession</code> из письма LG или <code>sessionToken</code>.</p>
<form method="POST" action="/save">
<input type="text" name="url" placeholder="Вставьте ссылку ResetDevModeSession или sessionToken" required>
<button type="submit" class="sec">Сохранить и продлить</button>
</form>
</div>
</body>
</html>"#
}

fn remote_video_error_html() -> &'static str {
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
<p><a href="/">Вернуться к пульту</a></p>
</div>
</body>
</html>"#
}

fn pairing_success_html() -> &'static str {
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
<p><a href="/">Вернуться к веб-пульту</a></p>
</div>
</body>
</html>"#
}

fn pairing_error_html() -> &'static str {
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
<p><a href="/">Попробовать снова</a></p>
</div>
</body>
</html>"#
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
        assert_eq!(normalize_devmode_url(&http_url).as_deref(), Some(http_url.as_str()));
        assert_eq!(normalize_devmode_url("shorttoken"), None);
        assert_eq!(normalize_devmode_url(concat!("https", "://", "example.com/")), None);
    }
}
