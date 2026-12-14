use rusttube_core::http::{HttpClient, HttpRequest};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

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
    pub fn start<F>(on_url: F) -> std::io::Result<Self>
    where
        F: Fn(String) + Send + 'static,
    {
        let listener = TcpListener::bind("0.0.0.0:8765")
            .or_else(|_| TcpListener::bind("0.0.0.0:0"))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let local_url = format!("http://{}:{}/", detect_lan_ip(), port);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let flag_bg = stop_flag.clone();
        let cb = Arc::new(on_url);

        std::thread::spawn(move || {
            while !flag_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        handle_client(&mut stream, &cb);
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

fn handle_client<F>(stream: &mut TcpStream, cb: &Arc<F>)
where
    F: Fn(String) + Send + 'static,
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

    let headers_str = String::from_utf8_lossy(&buf[..h_end]);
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
        let html = pairing_form_html();
        send_http_response(stream, "200 OK", html);
    } else if method == "POST" && path == "/save" {
        let mut raw_url = String::new();
        for pair in body.split('&') {
            if let Some(eq) = pair.find('=') {
                let k = &pair[..eq];
                let v = &pair[eq + 1..];
                if k == "url" {
                    raw_url = url_decode(v);
                    break;
                }
            }
        }
        if let Some(clean_url) = normalize_devmode_url(&raw_url) {
            cb(clean_url);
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

fn pairing_form_html() -> &'static str {
    r#"<!DOCTYPE html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>RustTube — LG DevMode</title>
<style>
body{background:#0f0f0f;color:#f1f1f1;font-family:sans-serif;margin:0;padding:24px;display:flex;justify-content:center}
.card{max-width:460px;width:100%;background:#1e1e1e;border-radius:14px;padding:22px;box-sizing:border-box}
h1{font-size:20px;margin:0 0 12px}
p{font-size:14px;color:#b8b8b8;line-height:1.45}
input{width:100%;box-sizing:border-box;padding:12px;border-radius:8px;border:1px solid #383838;background:#121212;color:#fff;font-size:15px;margin:12px 0}
button{width:100%;padding:13px;border:0;border-radius:8px;background:#ff0033;color:#fff;font-size:16px;font-weight:bold;cursor:pointer}
</style>
</head>
<body>
<div class="card">
<h1>Продление LG DevMode</h1>
<p>Вставьте ссылку ResetDevModeSession из письма LG или <code>sessionToken</code>.</p>
<form method="POST" action="/save">
<input type="text" name="url" placeholder="Вставьте ссылку ResetDevModeSession или sessionToken" required>
<button type="submit">Сохранить и продлить</button>
</form>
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
</style>
</head>
<body>
<div class="card">
<h1>Ссылка сохранена!</h1>
<p>RustTube на ТВ уже продлевает сессию LG DevMode. Эту страницу можно закрыть.</p>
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
        assert_eq!(
            url_decode("a%3Db%26c%3D1"),
            "a=b&c=1"
        );
        assert_eq!(url_decode("%D0%9F%D1%80%D0%B8%D0%B2%D0%B5%D1%82"), "Привет");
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
