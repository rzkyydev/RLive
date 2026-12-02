//! A small, bounded log of what the connection did and why it ended.
//!
//! The TikTok client reports the reason for every disconnect (idle too long, server closed the
//! connection, read error...) as `tracing` events. Without a collector those reasons vanish, so
//! [`Diagnostics`] doubles as a `tracing` subscriber for that client and keeps the lines in memory
//! (last 300) and in `logs/app.log` (rotated at 1 MB). RLive's own connection steps are added with
//! [`Diagnostics::log`]. Cookies and tokens are scrubbed before anything is stored.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

const MAX_LINES: usize = 300;
const MAX_LINE_CHARS: usize = 300;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Only the TikTok client's own events are collected from `tracing`.
const CLIENT_TARGET: &str = "piratetok_live_rs";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LogLine {
    pub at_ms: u64,
    pub level: LogLevel,
    pub text: String,
}

struct FileSink {
    path: PathBuf,
    file: File,
    written: u64,
}

#[derive(Default)]
struct State {
    lines: VecDeque<LogLine>,
    file: Option<FileSink>,
}

pub struct Diagnostics {
    state: Mutex<State>,
    next_span: AtomicU64,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Replaces the value after `key` (up to the next space, `;` or `,`) with `…`.
fn redact(text: &str, key: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(key) {
        let (head, tail) = rest.split_at(i + key.len());
        out.push_str(head);
        let end = tail.find([' ', ';', ',', '&', '"', '\'']).unwrap_or(tail.len());
        out.push('…');
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Single line, no control characters, no cookie/token values, bounded length.
pub fn scrub(text: &str) -> String {
    let flat: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let flat = redact(&redact(&redact(&flat, "ttwid="), "token="), "msToken=");
    flat.trim().chars().take(MAX_LINE_CHARS).collect()
}

/// `2026-11-30 10:11:12` in UTC.
pub fn format_utc(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

impl Diagnostics {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(State::default()), next_span: AtomicU64::new(0) })
    }

    /// Also appends to `path` (created if needed). A file that is already large is moved to
    /// `<name>.old` first. Failing to open the file only disables the file; the memory log stays.
    pub fn with_file(self: &Arc<Self>, path: PathBuf) {
        if fs::metadata(&path).map(|m| m.len() > MAX_FILE_BYTES).unwrap_or(false) {
            let _ = fs::rename(&path, path.with_extension("log.old"));
        }
        let opened = OpenOptions::new().create(true).append(true).open(&path);
        let written = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if let Ok(file) = opened {
            self.lock().file = Some(FileSink { path, file, written });
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn log(&self, level: LogLevel, text: &str) {
        let line = LogLine { at_ms: now_ms(), level, text: scrub(text) };
        if line.text.is_empty() {
            return;
        }
        let mut state = self.lock();
        if let Some(sink) = state.file.as_mut() {
            let entry = format!("{} {} {}\n", format_utc(line.at_ms), level.label(), line.text);
            if sink.written + entry.len() as u64 > MAX_FILE_BYTES {
                let _ = fs::rename(&sink.path, sink.path.with_extension("log.old"));
                if let Ok(file) = OpenOptions::new().create(true).append(true).open(&sink.path) {
                    sink.file = file;
                    sink.written = 0;
                }
            }
            if sink.file.write_all(entry.as_bytes()).is_ok() {
                sink.written += entry.len() as u64;
            }
        }
        state.lines.push_back(line);
        while state.lines.len() > MAX_LINES {
            state.lines.pop_front();
        }
    }

    /// The newest `limit` lines, newest first.
    pub fn snapshot(&self, limit: usize) -> Vec<LogLine> {
        self.lock().lines.iter().rev().take(limit).cloned().collect()
    }

    /// The most recent line from the TikTok client at or after `since_ms` that explains why a
    /// connection ended.
    pub fn last_client_reason_since(&self, since_ms: u64) -> Option<String> {
        const MARKERS: [&str; 7] =
            ["stale", "close frame", "stream ended", "read error", "heartbeat send failed", "DEVICE_BLOCKED", "websocket error"];
        self.lock()
            .lines
            .iter()
            .rev()
            .take_while(|l| l.at_ms >= since_ms)
            .find(|l| MARKERS.iter().any(|m| l.text.contains(m)))
            .map(|l| l.text.clone())
    }

    pub fn subscriber(self: &Arc<Self>) -> impl Subscriber + Send + Sync + 'static {
        Collector(self.clone())
    }
}

/// The process-wide log used by the app.
pub fn global() -> &'static Arc<Diagnostics> {
    static GLOBAL: OnceLock<Arc<Diagnostics>> = OnceLock::new();
    GLOBAL.get_or_init(Diagnostics::new)
}

/// Starts collecting the TikTok client's `tracing` events into [`global`]. Safe to call twice.
pub fn install_tracing() {
    let _ = tracing::subscriber::set_global_default(global().subscriber());
}

struct Collector(Arc<Diagnostics>);

#[derive(Default)]
struct Fields {
    message: String,
    rest: Vec<String>,
}

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            self.rest.push(format!("{}={value:?}", field.name()));
        }
    }
}

impl Subscriber for Collector {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with(CLIENT_TARGET) && *metadata.level() <= Level::INFO
    }

    fn new_span(&self, _attributes: &Attributes<'_>) -> Id {
        Id::from_u64(self.0.next_span.fetch_add(1, Ordering::Relaxed) + 1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}
    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
    fn enter(&self, _span: &Id) {}
    fn exit(&self, _span: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let mut text = fields.message;
        for extra in fields.rest {
            text.push(' ');
            text.push_str(&extra);
        }
        let level = match *event.metadata().level() {
            Level::ERROR => LogLevel::Error,
            Level::WARN => LogLevel::Warn,
            _ => LogLevel::Info,
        };
        self.0.log(level, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_scrubbed_and_lines_are_flat_and_bounded() {
        assert_eq!(scrub("cookie ttwid=abc123XYZ; Path=/ done"), "cookie ttwid=…; Path=/ done");
        assert_eq!(scrub("GET /ws?token=deadbeef&x=1"), "GET /ws?token=…&x=1");
        assert_eq!(scrub("a\nb\tc"), "a b c");
        assert_eq!(scrub(&"x".repeat(1000)).chars().count(), MAX_LINE_CHARS);
        assert_eq!(scrub("ttwid=secret"), "ttwid=…");
    }

    #[test]
    fn timestamps_format_as_utc() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00");
        assert_eq!(format_utc(1_709_164_800_000 + 3_661_000), "2024-02-29 01:01:01");
        assert_eq!(format_utc(1_798_761_599_000), "2026-12-31 23:59:59");
    }

    #[test]
    fn the_log_is_bounded_newest_first() {
        let d = Diagnostics::new();
        for i in 0..400 {
            d.log(LogLevel::Info, &format!("line {i}"));
        }
        let all = d.snapshot(1000);
        assert_eq!(all.len(), MAX_LINES);
        assert_eq!(all[0].text, "line 399");
        assert_eq!(d.snapshot(2).len(), 2);
    }

    #[test]
    fn client_events_are_collected_with_their_reason_and_other_crates_are_ignored() {
        let d = Diagnostics::new();
        tracing::subscriber::with_default(d.subscriber(), || {
            tracing::info!(target: "piratetok_live_rs::websocket::connection", "stale: no data for {:?}, closing", std::time::Duration::from_secs(180));
            tracing::error!(target: "piratetok_live_rs::client", error = %"boom", lived_secs = 12u64, "websocket error");
            tracing::info!(target: "piratetok_live_rs::http::ttwid", "got ttwid=SECRETVALUE");
            tracing::info!(target: "reqwest::connect", "something unrelated");
            tracing::debug!(target: "piratetok_live_rs::client", "too chatty");
        });
        let lines = d.snapshot(10);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts.len(), 3, "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("stale: no data for 180s")));
        assert!(texts.iter().any(|t| t.contains("websocket error") && t.contains("error=boom") && t.contains("lived_secs=12")));
        assert!(texts.iter().all(|t| !t.contains("SECRETVALUE")), "{texts:?}");
        assert_eq!(lines.iter().filter(|l| l.level == LogLevel::Error).count(), 1);
    }

    #[test]
    fn the_reason_for_a_disconnect_is_found_only_within_the_session() {
        let d = Diagnostics::new();
        d.log(LogLevel::Warn, "server sent close frame: Some(CloseFrame)");
        let mid = now_ms() + 1;
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert_eq!(d.last_client_reason_since(mid), None, "an older session's reason must not leak into this one");
        d.log(LogLevel::Info, "stale: no data for 180s, closing");
        d.log(LogLevel::Info, "something else");
        assert_eq!(d.last_client_reason_since(mid).as_deref(), Some("stale: no data for 180s, closing"));
    }

    #[test]
    fn the_file_log_appends_and_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.log");
        fs::write(&path, vec![b'x'; (MAX_FILE_BYTES + 10) as usize]).unwrap();
        let d = Diagnostics::new();
        d.with_file(path.clone());
        assert!(dir.path().join("app.log.old").exists(), "an oversized log is moved aside");
        d.log(LogLevel::Warn, "connection closed ttwid=SECRET");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("WARN connection closed ttwid=…"), "{text}");
        assert!(!text.contains("SECRET"));
        assert_eq!(text.lines().count(), 1);
    }
}
