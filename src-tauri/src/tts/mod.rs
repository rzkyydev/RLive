//! Text-to-speech: a provider interface and the speech queue in front of it.
//!
//! The queue applies the rules that do not depend on any engine (on/off, maximum length, blacklist,
//! duplicate filtering, one utterance at a time, bounded size). An engine is a [`TtsProvider`].
//!
//! **Limitation:** this build ships no speech engine. [`NoProvider`] reports itself as unavailable,
//! so a rule that speaks is recorded as failed with a clear message. A real engine (for example
//! Windows SAPI) only has to implement `TtsProvider`; nothing else changes.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use crate::core::text::clean_text;
use crate::storage::files::TtsSettings;

const QUEUE_CAPACITY: usize = 50;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

pub type TtsFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TtsError {
    #[error("{0}")]
    Unavailable(String),
    #[error("Speech failed: {0}")]
    Failed(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TtsCapabilities {
    pub volume: bool,
    pub voices: bool,
}

/// A speech engine.
pub trait TtsProvider: Send + Sync {
    fn name(&self) -> &'static str;
    /// False if the engine cannot speak on this machine (not installed, no voices...).
    fn available(&self) -> bool;
    fn capabilities(&self) -> TtsCapabilities {
        TtsCapabilities::default()
    }
    /// Speaks `text` and returns when the utterance has finished. `volume` is 0-100.
    fn speak<'a>(&'a self, text: &'a str, volume: u8) -> TtsFuture<'a, Result<(), TtsError>>;
    /// Cuts off the utterance in progress, if any.
    fn stop(&self);
}

/// Used when no engine is installed.
pub struct NoProvider;

impl TtsProvider for NoProvider {
    fn name(&self) -> &'static str {
        "none"
    }
    fn available(&self) -> bool {
        false
    }
    fn speak<'a>(&'a self, _text: &'a str, _volume: u8) -> TtsFuture<'a, Result<(), TtsError>> {
        Box::pin(async { Err(TtsError::Unavailable("No speech engine is installed in this build.".into())) })
    }
    fn stop(&self) {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeakOutcome {
    Queued,
    Disabled,
    Empty,
    Blacklisted,
    Duplicate,
    QueueFull,
    NoProvider,
}

#[derive(Debug, Clone, Serialize)]
pub struct TtsStatus {
    pub provider: &'static str,
    pub available: bool,
    pub enabled: bool,
    pub queued: usize,
    pub capabilities: TtsCapabilities,
}

pub struct TtsQueue {
    provider: Arc<dyn TtsProvider>,
    settings: Mutex<TtsSettings>,
    recent: Mutex<VecDeque<(String, Instant)>>,
    tx: mpsc::Sender<String>,
    queued: Arc<AtomicUsize>,
    shutdown_tx: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl TtsQueue {
    /// Starts the worker. Must be called inside a Tokio runtime.
    pub fn start(provider: Arc<dyn TtsProvider>, settings: TtsSettings) -> Arc<Self> {
        let (tx, rx) = mpsc::channel(QUEUE_CAPACITY);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let queued = Arc::new(AtomicUsize::new(0));
        let queue = Arc::new(Self {
            provider,
            settings: Mutex::new(settings),
            recent: Mutex::new(VecDeque::new()),
            tx,
            queued: queued.clone(),
            shutdown_tx,
            task: Mutex::new(None),
        });
        let worker = tokio::spawn(run(queue.clone(), rx, shutdown_rx, queued));
        *queue.task.lock().unwrap_or_else(|e| e.into_inner()) = Some(worker);
        queue
    }

    pub fn update_settings(&self, settings: TtsSettings) {
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings;
    }

    pub fn status(&self) -> TtsStatus {
        TtsStatus {
            provider: self.provider.name(),
            available: self.provider.available(),
            enabled: self.settings().enabled,
            queued: self.queued.load(Ordering::Relaxed),
            capabilities: self.provider.capabilities(),
        }
    }

    fn settings(&self) -> TtsSettings {
        self.settings.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Applies the speech rules and queues the text. Never blocks.
    pub fn submit(&self, text: &str) -> SpeakOutcome {
        let settings = self.settings();
        if !settings.enabled {
            return SpeakOutcome::Disabled;
        }
        if !self.provider.available() {
            return SpeakOutcome::NoProvider;
        }
        let full = clean_text(text, 1000);
        if full.is_empty() {
            return SpeakOutcome::Empty;
        }
        let lowered = full.to_lowercase();
        if settings.blacklist.iter().any(|word| lowered.contains(word.as_str())) {
            return SpeakOutcome::Blacklisted;
        }
        if self.is_duplicate(&lowered, settings.dedupe_window_secs) {
            return SpeakOutcome::Duplicate;
        }
        let spoken = clean_text(&full, settings.max_chars as usize);
        match self.tx.try_send(spoken) {
            Ok(()) => {
                self.queued.fetch_add(1, Ordering::Relaxed);
                SpeakOutcome::Queued
            }
            Err(_) => SpeakOutcome::QueueFull,
        }
    }

    /// Records the text and tells whether it was already spoken within the window.
    fn is_duplicate(&self, lowered: &str, window_secs: u32) -> bool {
        if window_secs == 0 {
            return false;
        }
        let window = Duration::from_secs(u64::from(window_secs));
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        while recent.front().is_some_and(|(_, at)| at.elapsed() > window) {
            recent.pop_front();
        }
        if recent.iter().any(|(t, _)| t == lowered) {
            return true;
        }
        if recent.len() >= 200 {
            recent.pop_front();
        }
        recent.push_back((lowered.to_string(), Instant::now()));
        false
    }

    pub async fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
        self.provider.stop();
        let handle = self.task.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = handle {
            let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, handle).await;
        }
    }
}

async fn run(
    queue: Arc<TtsQueue>,
    mut rx: mpsc::Receiver<String>,
    mut shutdown: watch::Receiver<bool>,
    queued: Arc<AtomicUsize>,
) {
    loop {
        let text = tokio::select! {
            _ = shutdown.changed() => break,
            next = rx.recv() => match next {
                Some(text) => text,
                None => break,
            },
        };
        queued.fetch_sub(1, Ordering::Relaxed);
        let volume = queue.settings().volume;
        // Errors from the engine must not stop the queue; the next utterance still gets its turn.
        tokio::select! {
            _ = queue.provider.speak(&text, volume) => {}
            _ = shutdown.changed() => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::Notify;

    #[derive(Default)]
    struct Fake {
        spoken: Mutex<Vec<(String, u8)>>,
        gate: Option<Arc<Notify>>,
    }

    impl TtsProvider for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn available(&self) -> bool {
            true
        }
        fn speak<'a>(&'a self, text: &'a str, volume: u8) -> TtsFuture<'a, Result<(), TtsError>> {
            Box::pin(async move {
                if let Some(gate) = &self.gate {
                    gate.notified().await;
                }
                self.spoken.lock().unwrap().push((text.to_string(), volume));
                Ok(())
            })
        }
        fn stop(&self) {}
    }

    fn settings() -> TtsSettings {
        TtsSettings { dedupe_window_secs: 0, ..TtsSettings::default() }
    }

    async fn spoken(fake: &Fake, count: usize) -> Vec<(String, u8)> {
        for _ in 0..400 {
            if fake.spoken.lock().unwrap().len() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        fake.spoken.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn speaks_in_order_with_the_configured_volume() {
        let fake = Arc::new(Fake::default());
        let queue = TtsQueue::start(fake.clone(), TtsSettings { volume: 40, ..settings() });
        for t in ["one", "two", "three"] {
            assert_eq!(queue.submit(t), SpeakOutcome::Queued);
        }
        let got = spoken(&fake, 3).await;
        assert_eq!(got, vec![("one".into(), 40), ("two".into(), 40), ("three".into(), 40)]);
        queue.shutdown().await;
    }

    #[tokio::test]
    async fn rules_disabled_empty_blacklist_and_length() {
        let fake = Arc::new(Fake::default());
        let queue = TtsQueue::start(
            fake.clone(),
            TtsSettings { blacklist: vec!["badword".into()], max_chars: 20, ..settings() },
        );
        assert_eq!(queue.submit("  \n "), SpeakOutcome::Empty);
        assert_eq!(queue.submit("This has a BadWord inside"), SpeakOutcome::Blacklisted);
        assert_eq!(queue.submit(&"x".repeat(100)), SpeakOutcome::Queued);
        assert_eq!(spoken(&fake, 1).await[0].0.chars().count(), 20);

        queue.update_settings(TtsSettings { enabled: false, ..settings() });
        assert_eq!(queue.submit("hello"), SpeakOutcome::Disabled);
        assert!(!queue.status().enabled);
        queue.shutdown().await;
    }

    #[tokio::test]
    async fn duplicates_are_filtered_within_the_window_only() {
        let fake = Arc::new(Fake::default());
        let queue = TtsQueue::start(fake.clone(), TtsSettings { dedupe_window_secs: 60, ..settings() });
        assert_eq!(queue.submit("Hello there"), SpeakOutcome::Queued);
        assert_eq!(queue.submit("hello THERE"), SpeakOutcome::Duplicate);
        assert_eq!(queue.submit("something else"), SpeakOutcome::Queued);
        queue.update_settings(TtsSettings { dedupe_window_secs: 0, ..settings() });
        assert_eq!(queue.submit("hello there"), SpeakOutcome::Queued);
        queue.shutdown().await;
    }

    #[tokio::test]
    async fn the_queue_is_bounded() {
        let gate = Arc::new(Notify::new());
        let fake = Arc::new(Fake { gate: Some(gate.clone()), ..Default::default() });
        let queue = TtsQueue::start(fake.clone(), settings());
        let mut full = false;
        for i in 0..(QUEUE_CAPACITY + 5) {
            if queue.submit(&format!("line {i}")) == SpeakOutcome::QueueFull {
                full = true;
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(full, "a stalled engine must not let the queue grow without limit");
        assert!(queue.status().queued > 0);
        queue.shutdown().await;
    }

    #[tokio::test]
    async fn without_an_engine_nothing_is_queued_and_the_reason_is_clear() {
        let queue = TtsQueue::start(Arc::new(NoProvider), settings());
        assert_eq!(queue.submit("hello"), SpeakOutcome::NoProvider);
        let status = queue.status();
        assert!(!status.available);
        assert_eq!(status.provider, "none");
        assert!(matches!(NoProvider.speak("x", 1).await, Err(TtsError::Unavailable(_))));
        queue.shutdown().await;
    }
}
