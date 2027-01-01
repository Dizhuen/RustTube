//! Comprehensive thread-safe rotating file + ring-buffer logger — pure `std`, `rustc < 1.70` compatible.
//!
//! Writes timestamped structured logs to `<persistent_dir>/rusttube.log` (rotating at 2 MB)
//! and keeps the latest 500 lines in memory for live viewing/downloading via the Web Remote (`/logs`).
//! Defaults to `INFO` level (drops `DEBUG` before formatting and without locking `LOGGER`);
//! set `RUSTTUBE_LOG=debug` to enable verbose debug logging.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::Instant;

const MAX_LOG_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_RING_LINES: usize = 500;
const INFO_FLUSH_BATCH_LINES: u32 = 32;

const LEVEL_DEBUG: u8 = 0;
const LEVEL_INFO: u8 = 1;
const LEVEL_WARN: u8 = 2;
const LEVEL_ERROR: u8 = 3;

static LOG_LEVEL: AtomicU8 = AtomicU8::new(LEVEL_INFO);

struct LoggerState {
    started_at: Instant,
    log_path: PathBuf,
    file: Option<File>,
    written_bytes: u64,
    ring: VecDeque<String>,
    pending_flushes: u32,
}

static LOGGER: Mutex<Option<LoggerState>> = Mutex::new(None);

fn parse_env_log_level() -> u8 {
    match std::env::var("RUSTTUBE_LOG") {
        Ok(v) => {
            let low = v.trim().to_ascii_lowercase();
            match low.as_str() {
                "debug" | "trace" => LEVEL_DEBUG,
                "warn" | "warning" => LEVEL_WARN,
                "error" => LEVEL_ERROR,
                _ => LEVEL_INFO,
            }
        }
        Err(_) => LEVEL_INFO,
    }
}

#[inline]
pub fn debug_enabled() -> bool {
    LOG_LEVEL.load(Ordering::Relaxed) == LEVEL_DEBUG
}

pub fn set_debug_enabled(enabled: bool) {
    LOG_LEVEL.store(
        if enabled { LEVEL_DEBUG } else { LEVEL_INFO },
        Ordering::Relaxed,
    );
}

#[inline]
fn level_rank(level: &str) -> u8 {
    match level {
        "DEBUG" => LEVEL_DEBUG,
        "INFO" => LEVEL_INFO,
        "WARN" => LEVEL_WARN,
        "ERROR" => LEVEL_ERROR,
        _ => LEVEL_INFO,
    }
}

/// Initializes the global logger at `dir/rusttube.log` (rotating existing file if > 2 MB).
pub fn init(dir: &Path) -> PathBuf {
    LOG_LEVEL.store(parse_env_log_level(), Ordering::Relaxed);
    let _ = fs::create_dir_all(dir);
    let log_path = dir.join("rusttube.log");
    let old_path = dir.join("rusttube.log.old");

    if let Ok(meta) = fs::metadata(&log_path) {
        if meta.len() >= MAX_LOG_FILE_BYTES {
            let _ = fs::rename(&log_path, &old_path);
        }
    }

    let existing_len = fs::metadata(&log_path).map(|m| m.len()).unwrap_or(0);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok();

    if let Ok(mut guard) = LOGGER.lock() {
        *guard = Some(LoggerState {
            started_at: Instant::now(),
            log_path: log_path.clone(),
            file,
            written_bytes: existing_len,
            ring: VecDeque::with_capacity(MAX_RING_LINES),
            pending_flushes: 0,
        });
    }
    log_line("INFO", "logger", &format!("=== RustTube session started (log: {}) ===", log_path.display()));
    log_path
}

pub fn log_line(level: &str, module: &str, msg: &str) {
    if level_rank(level) < LOG_LEVEL.load(Ordering::Relaxed) {
        return;
    }
    let mut guard = match LOGGER.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let elapsed_secs = guard
        .as_ref()
        .map(|s| s.started_at.elapsed().as_secs_f64())
        .unwrap_or(0.0);
    let formatted = format!("[+{:08.3}s][{}][{}] {}", elapsed_secs, level, module, msg);
    eprintln!("{}", formatted);

    if let Some(ref mut st) = *guard {
        if st.ring.len() >= MAX_RING_LINES {
            st.ring.pop_front();
        }
        st.ring.push_back(formatted.clone());

        if let Some(ref mut f) = st.file {
            let _ = writeln!(f, "{}", formatted);
            st.written_bytes += (formatted.len() + 1) as u64;
            st.pending_flushes += 1;
            if level == "ERROR" || level == "WARN" || st.pending_flushes >= INFO_FLUSH_BATCH_LINES {
                let _ = f.flush();
                st.pending_flushes = 0;
            }
            if st.written_bytes >= MAX_LOG_FILE_BYTES {
                let _ = f.flush();
                let old_path = st.log_path.with_extension("log.old");
                let _ = fs::rename(&st.log_path, &old_path);
                st.file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&st.log_path)
                    .ok();
                st.written_bytes = 0;
            }
        }
    }
}

pub fn flush() {
    if let Ok(mut guard) = LOGGER.lock() {
        if let Some(ref mut st) = *guard {
            if let Some(ref mut f) = st.file {
                let _ = f.flush();
            }
            st.pending_flushes = 0;
        }
    }
}

/// Returns the recent in-memory log lines joined by newlines (for Web Remote `/logs`).
pub fn recent_logs() -> String {
    if let Ok(guard) = LOGGER.lock() {
        if let Some(ref st) = *guard {
            let mut out = String::with_capacity(st.ring.len() * 80);
            for line in &st.ring {
                out.push_str(line);
                out.push('\n');
            }
            return out;
        }
    }
    String::new()
}

pub fn current_log_path() -> Option<PathBuf> {
    LOGGER
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.log_path.clone()))
}

#[macro_export]
macro_rules! rt_info {
    ($mod:expr, $($arg:tt)*) => {
        $crate::logger::log_line("INFO", $mod, &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! rt_warn {
    ($mod:expr, $($arg:tt)*) => {
        $crate::logger::log_line("WARN", $mod, &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! rt_error {
    ($mod:expr, $($arg:tt)*) => {
        $crate::logger::log_line("ERROR", $mod, &format!($($arg)*))
    };
}

#[macro_export]
macro_rules! rt_debug {
    ($mod:expr, $($arg:tt)*) => {
        if $crate::logger::debug_enabled() {
            $crate::logger::log_line("DEBUG", $mod, &format!($($arg)*));
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_logger_ring_and_file() {
        let dir = std::env::temp_dir().join("rusttube_logger_test");
        let path = init(&dir);
        log_line("INFO", "test", "hello world");
        flush();
        let mem = recent_logs();
        assert!(mem.contains("[INFO][test] hello world"));
        let disk = fs::read_to_string(&path).unwrap_or_default();
        assert!(disk.contains("[INFO][test] hello world"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_debug_filtered_by_default() {
        set_debug_enabled(false);
        assert!(!debug_enabled());
        let mut evaluated = false;
        crate::rt_debug!("test", "{}", { evaluated = true; "secret" });
        assert!(!evaluated, "rt_debug! must not format arguments when DEBUG is disabled");
    }
}
