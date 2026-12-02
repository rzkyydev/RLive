//! Text-to-speech: a provider interface and the speech queue in front of it.
//!
//! The queue applies the rules that do not depend on any engine (on/off, maximum length, blacklist,
//! duplicate filtering, one utterance at a time, bounded size). An engine is a [`TtsProvider`].
//!
//! Engines: [`script::ScriptSpeaker`] drives the voices built into Windows (System.Speech / SAPI) through
//! one long-lived PowerShell process, offline and without any account. On other systems
//! [`NoProvider`] reports itself as unavailable, so a rule that speaks fails with a clear message.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

pub mod prepare;
pub mod script;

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
    /// The utterance was cut off on purpose (not a problem).
    #[error("Speech was stopped.")]
    Stopped,
}

/// An installed voice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VoiceInfo {
    pub name: String,
    /// Language tag such as `id-ID` or `en-US` (empty if unknown).
    pub language: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TtsCapabilities {
    pub volume: bool,
    pub voices: bool,
}

/// How one utterance should sound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeakOptions {
    /// 0-100.
    pub volume: u8,
    /// -10 (slowest) to 10 (fastest).
    pub rate: i32,
    /// Installed voice name; empty = default.
    pub voice: String,
}

/// A speech engine.
pub trait TtsProvider: Send + Sync {
    fn name(&self) -> &'static str;
    /// False if the engine cannot speak on this machine (not installed, no voices...).
    fn available(&self) -> bool;
    fn capabilities(&self) -> TtsCapabilities {
        TtsCapabilities::default()
    }
    /// Speaks `text` and returns when the utterance has finished.
    fn speak<'a>(&'a self, text: &'a str, options: &'a SpeakOptions) -> TtsFuture<'a, Result<(), TtsError>>;
    /// The installed voices (empty if the engine cannot list them).
    fn voices(&self) -> TtsFuture<'_, Result<Vec<VoiceInfo>, TtsError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    /// Something the user should know about how the engine is currently working.
    fn note(&self) -> Option<String> {
        None
    }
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
    fn speak<'a>(&'a self, _text: &'a str, _options: &'a SpeakOptions) -> TtsFuture<'a, Result<(), TtsError>> {
        Box::pin(async { Err(TtsError::Unavailable("No speech engine is available on this system.".into())) })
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
    /// The last problem the engine reported (cleared by the next successful utterance).
    pub last_error: Option<String>,
    /// For example "using the classic voices".
    pub note: Option<String>,
}

pub struct TtsQueue {
    provider: Arc<dyn TtsProvider>,
    settings: Mutex<TtsSettings>,
    recent: Mutex<VecDeque<(String, Instant)>>,
    tx: mpsc::Sender<String>,
    queued: Arc<AtomicUsize>,
    last_error: Mutex<Option<String>>,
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
            last_error: Mutex::new(None),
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
            last_error: self.last_error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            note: self.provider.note(),
        }
    }

    pub async fn voices(&self) -> Result<Vec<VoiceInfo>, TtsError> {
        self.provider.voices().await
    }

    /// Speaks right now, bypassing the queue and the text rules, and returns what the engine reported.
    /// Used by the "Test voice" button.
    pub async fn test_speak(&self, text: &str) -> Result<(), TtsError> {
        if !self.provider.available() {
            return Err(TtsError::Unavailable("No speech engine is available on this system.".into()));
        }
        let text = prepare::prepare_for_speech(&clean_text(text, 200));
        if text.is_empty() {
            return Err(TtsError::Failed("There is nothing to say.".into()));
        }
        let options = self.options();
        self.record(self.provider.speak(&text, &options).await)
    }

    fn options(&self) -> SpeakOptions {
        let s = self.settings();
        SpeakOptions { volume: s.volume, rate: s.rate, voice: s.voice }
    }

    /// Remembers the outcome of an utterance for the status display.
    fn record(&self, result: Result<(), TtsError>) -> Result<(), TtsError> {
        let mut slot = self.last_error.lock().unwrap_or_else(|e| e.into_inner());
        *slot = match &result {
            Err(TtsError::Stopped) | Ok(()) => None,
            Err(e) => Some(e.to_string()),
        };
        result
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
        // What is spoken is the cleaned-up text: no emoji, links or stretched words.
        let speakable = prepare::prepare_for_speech(&full);
        if speakable.is_empty() {
            return SpeakOutcome::Empty;
        }
        if self.is_duplicate(&speakable.to_lowercase(), settings.dedupe_window_secs) {
            return SpeakOutcome::Duplicate;
        }
        let spoken = clean_text(&speakable, settings.max_chars as usize);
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
        let options = queue.options();
        // Errors from the engine must not stop the queue; the next utterance still gets its turn.
        tokio::select! {
            result = queue.provider.speak(&text, &options) => { let _ = queue.record(result); }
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
        spoken: Mutex<Vec<(String, SpeakOptions)>>,
        gate: Option<Arc<Notify>>,
    }

    impl TtsProvider for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn available(&self) -> bool {
            true
        }
        fn speak<'a>(&'a self, text: &'a str, options: &'a SpeakOptions) -> TtsFuture<'a, Result<(), TtsError>> {
            Box::pin(async move {
                if let Some(gate) = &self.gate {
                    gate.notified().await;
                }
                self.spoken.lock().unwrap().push((text.to_string(), options.clone()));
                Ok(())
            })
        }
        fn stop(&self) {}
    }

    fn settings() -> TtsSettings {
        TtsSettings { dedupe_window_secs: 0, ..TtsSettings::default() }
    }

    async fn spoken(fake: &Fake, count: usize) -> Vec<(String, SpeakOptions)> {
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
        let queue = TtsQueue::start(fake.clone(), TtsSettings { volume: 40, rate: -3, voice: "Zira".into(), ..settings() });
        for t in ["one", "two", "three"] {
            assert_eq!(queue.submit(t), SpeakOutcome::Queued);
        }
        let got = spoken(&fake, 3).await;
        let options = SpeakOptions { volume: 40, rate: -3, voice: "Zira".into() };
        assert_eq!(got, vec![("one".into(), options.clone()), ("two".into(), options.clone()), ("three".into(), options)]);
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
        assert_eq!(queue.submit("😍🔥"), SpeakOutcome::Empty, "nothing speakable is left after cleaning");
        assert_eq!(queue.submit("This has a BadWord inside"), SpeakOutcome::Blacklisted);
        assert_eq!(queue.submit(&"abcdefghij ".repeat(10)), SpeakOutcome::Queued);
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

    struct Failing;

    impl TtsProvider for Failing {
        fn name(&self) -> &'static str {
            "failing"
        }
        fn available(&self) -> bool {
            true
        }
        fn speak<'a>(&'a self, text: &'a str, _o: &'a SpeakOptions) -> TtsFuture<'a, Result<(), TtsError>> {
            Box::pin(async move {
                if text.contains("boom") {
                    Err(TtsError::Failed("the engine broke".into()))
                } else {
                    Ok(())
                }
            })
        }
        fn stop(&self) {}
    }

    #[tokio::test]
    async fn engine_errors_are_remembered_for_the_status_and_cleared_by_the_next_success() {
        let queue = TtsQueue::start(Arc::new(Failing), settings());
        assert!(queue.test_speak("boom").await.is_err());
        assert_eq!(queue.status().last_error.as_deref(), Some("Speech failed: the engine broke"));
        assert_eq!(queue.submit("boom again"), SpeakOutcome::Queued);
        for _ in 0..100 {
            if queue.status().queued == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        queue.test_speak("fine").await.unwrap();
        assert_eq!(queue.status().last_error, None);
        assert!(matches!(queue.test_speak("   ").await, Err(TtsError::Failed(_))));
        queue.shutdown().await;
    }

    #[tokio::test]
    async fn without_an_engine_nothing_is_queued_and_the_reason_is_clear() {
        let queue = TtsQueue::start(Arc::new(NoProvider), settings());
        assert_eq!(queue.submit("hello"), SpeakOutcome::NoProvider);
        let status = queue.status();
        assert!(!status.available);
        assert_eq!(status.provider, "none");
        let options = SpeakOptions { volume: 1, rate: 0, voice: String::new() };
        assert!(matches!(NoProvider.speak("x", &options).await, Err(TtsError::Unavailable(_))));
        assert!(matches!(queue.test_speak("hello").await, Err(TtsError::Unavailable(_))));
        queue.shutdown().await;
    }
}
