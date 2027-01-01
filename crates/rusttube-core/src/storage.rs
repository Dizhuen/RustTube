//! Persistent local user data storage for LG webOS 3.5:
//! Watch History (with resume timestamps), Watch Later, Liked Videos,
//! Local Subscriptions, Search History, and Multi-Account OAuth2 Tokens.
//!
//! All routine UI-thread saves go through `AsyncDiskWriter` (single persistent
//! background thread with path-level coalescing and ~1.5s debounce) so `fsync()`
//! never stalls the Wayland/GLES2 UI loop on slow eMMC. Synchronous `flush_sync()`
//! is reserved for app exit.

use crate::json::JsonValue;
use crate::models::{AuthTokens, VideoItem};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct WatchHistoryEntry {
    pub video: VideoItem,
    pub position_secs: f64,
}

#[derive(Debug, Clone, Default)]
pub struct UserStore {
    dir: PathBuf,
    pub history: Vec<WatchHistoryEntry>,
    pub watch_later: Vec<VideoItem>,
    pub liked_ids: HashSet<String>,
    pub liked_videos: Vec<VideoItem>,
    pub hidden_video_ids: HashSet<String>,
    pub subscribed_channels: HashMap<String, String>,
    pub search_history: Vec<String>,
    pub auth_tokens: Option<AuthTokens>,
    pub accounts: Vec<AuthTokens>,
    pub active_account_idx: Option<usize>,
}

impl UserStore {
    pub fn load(dir: impl AsRef<Path>) -> Self {
        let dir = dir.as_ref().to_path_buf();
        let mut s = Self { dir: dir.clone(), ..Self::default() };
        if let Ok(raw) = fs::read_to_string(dir.join("user_data.json")) {
            if let Ok(root) = JsonValue::parse(&raw) {
                if let Some(arr) = root.get("history").and_then(JsonValue::as_array) {
                    for e in arr {
                        if let Some(v) = parse_video_json(e) {
                            let pos = e.get("position_secs").and_then(JsonValue::as_f64).unwrap_or(0.0);
                            s.history.push(WatchHistoryEntry { video: v, position_secs: pos });
                        }
                    }
                }
                if let Some(arr) = root.get("watch_later").and_then(JsonValue::as_array) {
                    for e in arr {
                        if let Some(v) = parse_video_json(e) { s.watch_later.push(v); }
                    }
                }
                if let Some(arr) = root.get("liked_videos").and_then(JsonValue::as_array) {
                    for e in arr {
                        if let Some(v) = parse_video_json(e) {
                            s.liked_ids.insert(v.video_id.clone());
                            s.liked_videos.push(v);
                        }
                    }
                }
                if let Some(arr) = root.get("search_history").and_then(JsonValue::as_array) {
                    for e in arr {
                        if let Some(q) = e.as_str() { s.search_history.push(q.to_string()); }
                    }
                }
                if let Some(arr) = root.get("hidden_video_ids").and_then(JsonValue::as_array) {
                    for e in arr {
                        if let Some(id) = e.as_str() { s.hidden_video_ids.insert(id.to_string()); }
                    }
                }
                if let Some(obj) = root.get("subscribed_channels").and_then(JsonValue::as_object) {
                    for (k, v) in obj {
                        if let Some(name) = v.as_str() { s.subscribed_channels.insert(k.clone(), name.to_string()); }
                    }
                }
                if let Some(arr) = root.get("accounts").and_then(JsonValue::as_array) {
                    for tok in arr {
                        if let Some(a) = parse_auth_json(tok) {
                            s.accounts.push(a);
                        }
                    }
                }
                if let Some(idx) = root.get("active_account_idx").and_then(JsonValue::as_u64) {
                    let i = idx as usize;
                    if i < s.accounts.len() {
                        s.active_account_idx = Some(i);
                        s.auth_tokens = Some(s.accounts[i].clone());
                    }
                }
                if s.accounts.is_empty() {
                    if let Some(tok) = root.get("auth_tokens").and_then(parse_auth_json) {
                        s.accounts.push(tok.clone());
                        s.active_account_idx = Some(0);
                        s.auth_tokens = Some(tok);
                    }
                }
            }
        }
        s
    }

    pub fn serialize_json(&self) -> String {
        let hist_json = JsonValue::Array(self.history.iter().take(60).map(|h| {
            let mut fields = video_to_fields(&h.video);
            fields.push(("position_secs", JsonValue::Number(h.position_secs)));
            JsonValue::object(fields)
        }).collect());
        let wl_json = JsonValue::Array(self.watch_later.iter().take(80).map(|v| JsonValue::object(video_to_fields(v))).collect());
        let liked_json = JsonValue::Array(self.liked_videos.iter().take(80).map(|v| JsonValue::object(video_to_fields(v))).collect());
        let sh_json = JsonValue::Array(self.search_history.iter().take(20).map(|q| JsonValue::String(q.clone())).collect());
        let subs_json = JsonValue::object(
            self.subscribed_channels.iter().map(|(k, v)| (k.as_str(), JsonValue::String(v.clone()))).collect()
        );
        let accs_json = JsonValue::Array(self.accounts.iter().map(auth_to_json).collect());
        let mut root_fields = vec![
            ("history", hist_json),
            ("watch_later", wl_json),
            ("liked_videos", liked_json),
            ("search_history", sh_json),
            ("subscribed_channels", subs_json),
            ("accounts", accs_json),
        ];
        if let Some(idx) = self.active_account_idx {
            root_fields.push(("active_account_idx", JsonValue::Number(idx as f64)));
        }
        if let Some(t) = &self.auth_tokens {
            root_fields.push(("auth_tokens", auth_to_json(t)));
        }
        let hidden_json = JsonValue::Array(
            self.hidden_video_ids.iter().take(500).map(|id| JsonValue::String(id.clone())).collect(),
        );
        root_fields.push(("hidden_video_ids", hidden_json));
        JsonValue::object(root_fields).to_json_string()
    }

    /// Non-blocking save: enqueues the latest `user_data.json` snapshot to the background
    /// coalescing `AsyncDiskWriter` (zero `fsync()` on the UI thread).
    pub fn save(&self) {
        let out = self.serialize_json();
        let final_path = self.dir.join("user_data.json");
        async_write_private(final_path, out.into_bytes());
    }

    /// Synchronous flush reserved for application shutdown (`PlatformEvent::Quit` / exit).
    pub fn flush_sync(&self) {
        flush_async_writes_sync();
    }

    pub fn add_or_update_account(&mut self, tokens: AuthTokens) -> usize {
        if let Some(pos) = self.accounts.iter().position(|a| {
            (a.account_name.is_some() && a.account_name == tokens.account_name)
                || (a.refresh_token.is_some() && a.refresh_token == tokens.refresh_token)
        }) {
            self.accounts[pos] = tokens.clone();
            self.active_account_idx = Some(pos);
            self.auth_tokens = Some(tokens);
            self.save();
            pos
        } else {
            self.accounts.push(tokens.clone());
            let idx = self.accounts.len() - 1;
            self.active_account_idx = Some(idx);
            self.auth_tokens = Some(tokens);
            self.save();
            idx
        }
    }

    pub fn select_account(&mut self, idx: Option<usize>) {
        match idx {
            Some(i) if i < self.accounts.len() => {
                self.active_account_idx = Some(i);
                self.auth_tokens = Some(self.accounts[i].clone());
            }
            _ => {
                self.active_account_idx = None;
                self.auth_tokens = None;
            }
        }
        self.save();
    }

    pub fn remove_account(&mut self, idx: usize) {
        if idx < self.accounts.len() {
            self.accounts.remove(idx);
            if self.active_account_idx == Some(idx) {
                self.active_account_idx = None;
                self.auth_tokens = None;
            } else if let Some(cur) = self.active_account_idx {
                if cur > idx {
                    self.active_account_idx = Some(cur - 1);
                }
            }
            self.save();
        }
    }

    pub fn record_watch(&mut self, mut video: VideoItem, position_secs: f64, duration_secs: f64) {
        let existing = self.history.iter().find(|h| h.video.video_id == video.video_id).cloned();
        let (final_pos, prog) = if duration_secs > 5.0 {
            let p = (position_secs / duration_secs).clamp(0.0, 1.0) as f32;
            (position_secs.max(0.0), p)
        } else if let Some(prev) = existing {
            if position_secs <= 1.0 && prev.video.watched_progress > 0.0 {
                (prev.position_secs, prev.video.watched_progress)
            } else {
                (position_secs.max(0.0), prev.video.watched_progress)
            }
        } else {
            (position_secs.max(0.0), 0.0)
        };
        if duration_secs > 1.0 && video.duration_secs.is_none() {
            video.duration_secs = Some(duration_secs.round() as u64);
        }
        video.watched_progress = prog;
        self.history.retain(|h| h.video.video_id != video.video_id);
        self.history.insert(0, WatchHistoryEntry { video, position_secs: final_pos });
        self.history.truncate(60);
        self.save();
    }

    pub fn hide_video(&mut self, video_id: &str) {
        if !video_id.is_empty() {
            self.hidden_video_ids.insert(video_id.to_string());
            self.save();
        }
    }

    pub fn is_hidden(&self, video_id: &str) -> bool {
        self.hidden_video_ids.contains(video_id)
    }

    pub fn resume_position(&self, video_id: &str) -> f64 {
        self.history.iter().find(|h| h.video.video_id == video_id).map(|h| h.position_secs).unwrap_or(0.0)
    }

    pub fn watched_progress(&self, video_id: &str) -> f32 {
        self.history.iter().find(|h| h.video.video_id == video_id).map(|h| h.video.watched_progress).unwrap_or(0.0)
    }

    pub fn toggle_watch_later(&mut self, video: VideoItem) -> bool {
        if let Some(pos) = self.watch_later.iter().position(|v| v.video_id == video.video_id) {
            self.watch_later.remove(pos);
            self.save();
            false
        } else {
            self.watch_later.insert(0, video);
            self.save();
            true
        }
    }

    pub fn is_watch_later(&self, video_id: &str) -> bool {
        self.watch_later.iter().any(|v| v.video_id == video_id)
    }

    pub fn toggle_like(&mut self, video: VideoItem) -> bool {
        if self.liked_ids.remove(&video.video_id) {
            self.liked_videos.retain(|v| v.video_id != video.video_id);
            self.save();
            false
        } else {
            self.liked_ids.insert(video.video_id.clone());
            self.liked_videos.insert(0, video);
            self.save();
            true
        }
    }

    pub fn is_liked(&self, video_id: &str) -> bool {
        self.liked_ids.contains(video_id)
    }

    pub fn toggle_subscribe(&mut self, channel_id: &str, channel_name: &str) -> bool {
        if self.subscribed_channels.remove(channel_id).is_some() {
            self.save();
            false
        } else {
            self.subscribed_channels.insert(channel_id.to_string(), channel_name.to_string());
            self.save();
            true
        }
    }

    pub fn is_subscribed(&self, channel_id: &str) -> bool {
        self.subscribed_channels.contains_key(channel_id)
    }

    pub fn record_search(&mut self, query: &str) {
        let q = query.trim();
        if q.is_empty() { return; }
        self.search_history.retain(|x| !x.eq_ignore_ascii_case(q));
        self.search_history.insert(0, q.to_string());
        self.search_history.truncate(20);
        self.save();
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.search_history.clear();
        self.save();
    }

    pub fn sign_out(&mut self) {
        if let Some(idx) = self.active_account_idx {
            self.remove_account(idx);
        } else {
            self.auth_tokens = None;
            self.save();
        }
    }
}

fn auth_to_json(t: &AuthTokens) -> JsonValue {
    let mut tf = vec![
        ("access_token", JsonValue::String(t.access_token.clone())),
        ("expires_at_unix", JsonValue::Number(t.expires_at_unix as f64)),
    ];
    if let Some(r) = &t.refresh_token { tf.push(("refresh_token", JsonValue::String(r.clone()))); }
    if let Some(n) = &t.account_name { tf.push(("account_name", JsonValue::String(n.clone()))); }
    if let Some(h) = &t.account_handle { tf.push(("account_handle", JsonValue::String(h.clone()))); }
    if let Some(u) = &t.account_avatar_url { tf.push(("account_avatar_url", JsonValue::String(u.clone()))); }
    JsonValue::object(tf)
}

fn parse_auth_json(tok: &JsonValue) -> Option<AuthTokens> {
    let access = tok.get("access_token").and_then(JsonValue::as_str)?;
    if access.is_empty() { return None; }
    Some(AuthTokens {
        access_token: access.to_string(),
        refresh_token: tok.get("refresh_token").and_then(JsonValue::as_str).map(String::from),
        expires_at_unix: tok.get("expires_at_unix").and_then(JsonValue::as_u64).unwrap_or(0),
        account_name: tok.get("account_name").and_then(JsonValue::as_str).map(String::from),
        account_handle: tok.get("account_handle").and_then(JsonValue::as_str).map(String::from),
        account_avatar_url: tok.get("account_avatar_url").and_then(JsonValue::as_str).map(String::from),
    })
}

fn video_to_fields(v: &VideoItem) -> Vec<(&'static str, JsonValue)> {
    let mut f = vec![
        ("video_id", JsonValue::String(v.video_id.clone())),
        ("title", JsonValue::String(v.title.clone())),
        ("channel_name", JsonValue::String(v.channel_name.clone())),
        ("thumbnail_url", JsonValue::String(v.thumbnail_url.clone())),
        ("watched_progress", JsonValue::Number(v.watched_progress as f64)),
        ("is_live", JsonValue::Bool(v.is_live)),
        ("is_short", JsonValue::Bool(v.is_short)),
        ("is_mix", JsonValue::Bool(v.is_mix)),
    ];
    if let Some(cid) = &v.channel_id { f.push(("channel_id", JsonValue::String(cid.clone()))); }
    if let Some(dt) = &v.duration_text { f.push(("duration_text", JsonValue::String(dt.clone()))); }
    if let Some(ds) = v.duration_secs { f.push(("duration_secs", JsonValue::Number(ds as f64))); }
    if let Some(vt) = &v.views_text { f.push(("views_text", JsonValue::String(vt.clone()))); }
    if let Some(pt) = &v.published_text { f.push(("published_text", JsonValue::String(pt.clone()))); }
    if let Some(pid) = &v.playlist_id { f.push(("playlist_id", JsonValue::String(pid.clone()))); }
    f
}

fn parse_video_json(e: &JsonValue) -> Option<VideoItem> {
    let video_id = e.get("video_id").and_then(JsonValue::as_str)?.to_string();
    Some(VideoItem {
        video_id,
        title: e.get("title").and_then(JsonValue::as_str).unwrap_or("").to_string(),
        channel_name: e.get("channel_name").and_then(JsonValue::as_str).unwrap_or("").to_string(),
        channel_id: e.get("channel_id").and_then(JsonValue::as_str).map(String::from),
        channel_avatar_url: None,
        thumbnail_url: e.get("thumbnail_url").and_then(JsonValue::as_str).unwrap_or("").to_string(),
        duration_text: e.get("duration_text").and_then(JsonValue::as_str).map(String::from),
        duration_secs: e.get("duration_secs").and_then(JsonValue::as_u64),
        views_text: e.get("views_text").and_then(JsonValue::as_str).map(String::from),
        published_text: e.get("published_text").and_then(JsonValue::as_str).map(String::from),
        is_live: e.get("is_live").and_then(JsonValue::as_bool).unwrap_or(false),
        is_short: e.get("is_short").and_then(JsonValue::as_bool).unwrap_or(false),
        is_mix: e.get("is_mix").and_then(JsonValue::as_bool).unwrap_or(false),
        playlist_id: e.get("playlist_id").and_then(JsonValue::as_str).map(String::from),
        watched_progress: e.get("watched_progress").and_then(JsonValue::as_f64).unwrap_or(0.0) as f32,
        badges: Vec::new(),
        feedback_token: None,
    })
}

const DEFAULT_DEBOUNCE_MS: u64 = 1500;

struct AsyncWriterInner {
    pending: HashMap<PathBuf, Vec<u8>>,
    last_enqueued: Option<Instant>,
    flush_waiters: Vec<std::sync::mpsc::Sender<()>>,
    shutdown: bool,
}

/// Persistent single-thread background disk writer with path-level coalescing and debounce.
/// Eliminates synchronous `fsync()` stalls on the UI thread while preserving atomic `0600` writes.
pub struct AsyncDiskWriter {
    state: Arc<(Mutex<AsyncWriterInner>, Condvar)>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Default for AsyncDiskWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl AsyncDiskWriter {
    pub fn new() -> Self {
        Self::with_debounce(Duration::from_millis(DEFAULT_DEBOUNCE_MS))
    }

    pub fn with_debounce(debounce: Duration) -> Self {
        let state = Arc::new((
            Mutex::new(AsyncWriterInner {
                pending: HashMap::new(),
                last_enqueued: None,
                flush_waiters: Vec::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let st = Arc::clone(&state);
        let handle = std::thread::spawn(move || loop {
            let (batch, waiters) = {
                let mut guard = match st.0.lock() {
                    Ok(g) => g,
                    Err(_) => break,
                };
                loop {
                    if guard.pending.is_empty() && guard.flush_waiters.is_empty() {
                        if guard.shutdown {
                            return;
                        }
                        guard = match st.1.wait(guard) {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                        continue;
                    }
                    if guard.flush_waiters.is_empty() && !guard.shutdown {
                        if let Some(last) = guard.last_enqueued {
                            let elapsed = last.elapsed();
                            if elapsed < debounce {
                                let rem = debounce - elapsed;
                                guard = match st.1.wait_timeout(guard, rem) {
                                    Ok((g, _)) => g,
                                    Err(_) => return,
                                };
                                continue;
                            }
                        }
                    }
                    let mut drained: Vec<(PathBuf, Vec<u8>)> = Vec::with_capacity(guard.pending.len());
                    for (k, v) in guard.pending.drain() {
                        drained.push((k, v));
                    }
                    guard.last_enqueued = None;
                    let waiters = std::mem::take(&mut guard.flush_waiters);
                    break (drained, waiters);
                }
            };

            for (path, bytes) in batch {
                if let Err(e) = atomic_write_private(&path, &bytes) {
                    crate::rt_warn!(
                        "storage",
                        "async atomic_write_private({}) failed: {}",
                        path.display(),
                        e
                    );
                }
            }
            for tx in waiters {
                let _ = tx.send(());
            }
        });
        Self {
            state,
            worker: Mutex::new(Some(handle)),
        }
    }

    pub fn enqueue(&self, path: PathBuf, data: Vec<u8>) {
        if let Ok(mut guard) = self.state.0.lock() {
            guard.pending.insert(path, data);
            guard.last_enqueued = Some(Instant::now());
            self.state.1.notify_all();
        }
    }

    pub fn flush_sync(&self) {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let registered = if let Ok(mut guard) = self.state.0.lock() {
            if guard.shutdown {
                false
            } else {
                guard.flush_waiters.push(tx);
                self.state.1.notify_all();
                true
            }
        } else {
            false
        };
        if registered {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
    }
}

impl Drop for AsyncDiskWriter {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.0.lock() {
            guard.shutdown = true;
            self.state.1.notify_all();
        }
        if let Ok(mut w) = self.worker.lock() {
            if let Some(h) = w.take() {
                let _ = h.join();
            }
        }
    }
}

static GLOBAL_DISK_WRITER: Mutex<Option<Arc<AsyncDiskWriter>>> = Mutex::new(None);

fn global_disk_writer() -> Option<Arc<AsyncDiskWriter>> {
    let mut guard = GLOBAL_DISK_WRITER.lock().ok()?;
    if guard.is_none() {
        *guard = Some(Arc::new(AsyncDiskWriter::new()));
    }
    guard.clone()
}

/// Enqueues an atomic `0600` write onto the shared background `AsyncDiskWriter`.
pub fn async_write_private(path: PathBuf, data: Vec<u8>) {
    if let Some(w) = global_disk_writer() {
        w.enqueue(path, data);
    } else if let Err(e) = atomic_write_private(&path, &data) {
        crate::rt_warn!("storage", "fallback atomic_write_private({}) failed: {}", path.display(), e);
    }
}

/// Synchronously flushes all pending writes in the shared `AsyncDiskWriter`.
/// Intended to be called ONLY on application exit (`PlatformEvent::Quit` / shutdown).
pub fn flush_async_writes_sync() {
    let writer = GLOBAL_DISK_WRITER.lock().ok().and_then(|g| g.clone());
    if let Some(w) = writer {
        w.flush_sync();
    }
}

static ATOMIC_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Atomically writes `data` to `path` with mode `0600` on Unix and `sync_all()` before rename.
pub fn atomic_write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("data");
    let tmp_path = path.with_file_name(format!(".{}.tmp.{}.{}", file_name, pid, seq));

    let write_res = (|| -> std::io::Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp_path)?;
        f.write_all(data)?;
        f.sync_all()?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_async_disk_writer_coalesce_debounce_and_flush_sync_0600() {
        let dir = std::env::temp_dir().join(format!(
            "rusttube_async_writer_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("user_data.json");

        // Use a long debounce to prove flush_sync writes immediately and coalesces snapshots.
        let writer = AsyncDiskWriter::with_debounce(Duration::from_secs(5));
        writer.enqueue(path.clone(), b"{\"step\":1}".to_vec());
        writer.enqueue(path.clone(), b"{\"step\":2}".to_vec());
        writer.enqueue(path.clone(), b"{\"step\":3,\"ok\":true}".to_vec());
        assert!(!path.exists(), "write should be debounced before flush_sync");

        writer.flush_sync();
        let disk = fs::read_to_string(&path).expect("file must exist after flush_sync");
        assert_eq!(disk, "{\"step\":3,\"ok\":true}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "async_write_private must enforce 0600 permissions");
        }

        // Also test automatic debounced write without manual flush_sync.
        let path2 = dir.join("debounced.json");
        let fast_writer = AsyncDiskWriter::with_debounce(Duration::from_millis(60));
        fast_writer.enqueue(path2.clone(), b"{\"v\":10}".to_vec());
        fast_writer.enqueue(path2.clone(), b"{\"v\":20}".to_vec());
        std::thread::sleep(Duration::from_millis(180));
        let disk2 = fs::read_to_string(&path2).expect("debounced write should flush automatically");
        assert_eq!(disk2, "{\"v\":20}");

        drop(writer);
        drop(fast_writer);
        let _ = fs::remove_dir_all(&dir);
    }
}
