//! The event engine: one bounded ingress queue, one processing task, fan-out to subscribers.
//!
//! ```text
//! producers (connector / simulator) --submit--> [bounded mpsc] --> dedup --> history (RAM ring)
//!                                                                      \--> broadcast --> subscribers
//! ```
//!
//! Design rules:
//! - **Backpressure:** when the ingress queue is full, `Low`/`Normal` events are dropped and counted;
//!   `High` events (gifts, room status) wait briefly for space before being dropped.
//! - **Isolation:** every subscriber has its own bounded broadcast buffer. A slow subscriber
//!   lags (and is told so) instead of slowing the engine or other subscribers.
//! - **Bounded memory:** history is a ring buffer; the dedup memory is capped.
//! - **Graceful shutdown:** queued events are drained before the task exits.
//!
//! `start` must be called from inside a Tokio runtime context.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinHandle;

use super::dedup::Deduper;
use super::event::{LiveEvent, Priority};

const HIGH_PRIORITY_WAIT: Duration = Duration::from_millis(250);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub ingress_capacity: usize,
    pub broadcast_capacity: usize,
    pub dedup_capacity: usize,
    pub history_limit: usize,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self { ingress_capacity: 1024, broadcast_capacity: 512, dedup_capacity: 4096, history_limit: 500 }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct EngineStats {
    /// Events offered to the engine.
    pub received: u64,
    /// Events that passed dedup and were dispatched.
    pub delivered: u64,
    /// Events discarded as duplicates.
    pub duplicates: u64,
    /// Events discarded because the queue was full.
    pub dropped: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitOutcome {
    Accepted,
    Dropped,
    Closed,
}

struct Shared {
    history: Mutex<VecDeque<Arc<LiveEvent>>>,
    history_limit: AtomicUsize,
    received: AtomicU64,
    delivered: AtomicU64,
    duplicates: AtomicU64,
    dropped: AtomicU64,
}

impl Shared {
    fn history(&self) -> std::sync::MutexGuard<'_, VecDeque<Arc<LiveEvent>>> {
        self.history.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct EventEngine {
    ingress: mpsc::Sender<LiveEvent>,
    shared: Arc<Shared>,
    dispatch: broadcast::Sender<Arc<LiveEvent>>,
    shutdown_tx: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl EventEngine {
    pub fn start(config: EngineConfig) -> Arc<Self> {
        let (ingress, rx) = mpsc::channel(config.ingress_capacity.max(1));
        let (dispatch, _) = broadcast::channel(config.broadcast_capacity.max(1));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let shared = Arc::new(Shared {
            history: Mutex::new(VecDeque::new()),
            history_limit: AtomicUsize::new(config.history_limit.max(1)),
            received: AtomicU64::new(0),
            delivered: AtomicU64::new(0),
            duplicates: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
        });
        let task = tokio::spawn(run(rx, shared.clone(), dispatch.clone(), shutdown_rx, config.dedup_capacity));
        Arc::new(Self { ingress, shared, dispatch, shutdown_tx, task: Mutex::new(Some(task)) })
    }

    /// The single entry point for every event source.
    pub async fn submit(&self, event: LiveEvent) -> SubmitOutcome {
        self.shared.received.fetch_add(1, Ordering::Relaxed);
        match self.ingress.try_send(event) {
            Ok(()) => SubmitOutcome::Accepted,
            Err(mpsc::error::TrySendError::Closed(_)) => SubmitOutcome::Closed,
            Err(mpsc::error::TrySendError::Full(event)) => {
                if event.priority() == Priority::High {
                    match tokio::time::timeout(HIGH_PRIORITY_WAIT, self.ingress.send(event)).await {
                        Ok(Ok(())) => return SubmitOutcome::Accepted,
                        Ok(Err(_)) => return SubmitOutcome::Closed,
                        Err(_) => {}
                    }
                }
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                SubmitOutcome::Dropped
            }
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<LiveEvent>> {
        self.dispatch.subscribe()
    }

    pub fn shutdown_signal(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    /// Recent events, oldest first.
    pub fn history(&self) -> Vec<LiveEvent> {
        self.shared.history().iter().map(|e| (**e).clone()).collect()
    }

    pub fn clear_history(&self) {
        self.shared.history().clear();
    }

    pub fn set_history_limit(&self, limit: usize) {
        let limit = limit.max(1);
        self.shared.history_limit.store(limit, Ordering::Relaxed);
        let mut history = self.shared.history();
        while history.len() > limit {
            history.pop_front();
        }
    }

    pub fn stats(&self) -> EngineStats {
        EngineStats {
            received: self.shared.received.load(Ordering::Relaxed),
            delivered: self.shared.delivered.load(Ordering::Relaxed),
            duplicates: self.shared.duplicates.load(Ordering::Relaxed),
            dropped: self.shared.dropped.load(Ordering::Relaxed),
        }
    }

    /// Stops accepting events, processes what is already queued, then ends the task.
    pub async fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
        let handle = self.task.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = handle {
            let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, handle).await;
        }
    }
}

async fn run(
    mut rx: mpsc::Receiver<LiveEvent>,
    shared: Arc<Shared>,
    dispatch: broadcast::Sender<Arc<LiveEvent>>,
    mut shutdown: watch::Receiver<bool>,
    dedup_capacity: usize,
) {
    let mut dedup = Deduper::new(dedup_capacity);
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            next = rx.recv() => match next {
                Some(event) => process(event, &shared, &dispatch, &mut dedup),
                None => break,
            },
        }
    }
    rx.close();
    while let Ok(event) = rx.try_recv() {
        process(event, &shared, &dispatch, &mut dedup);
    }
}

fn process(event: LiveEvent, shared: &Shared, dispatch: &broadcast::Sender<Arc<LiveEvent>>, dedup: &mut Deduper) {
    if let Some(key) = &event.dedup_key {
        if !dedup.insert(format!("{:?}:{key}", event.source)) {
            shared.duplicates.fetch_add(1, Ordering::Relaxed);
            return;
        }
    }
    let event = Arc::new(event);
    {
        let limit = shared.history_limit.load(Ordering::Relaxed);
        let mut history = shared.history();
        while history.len() >= limit {
            history.pop_front();
        }
        history.push_back(event.clone());
    }
    shared.delivered.fetch_add(1, Ordering::Relaxed);
    // An error only means nobody is subscribed right now.
    let _ = dispatch.send(event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::{ChatPayload, EventKind, EventLimits, EventSource, EventUser, GiftPayload, LikePayload};

    fn make(kind: EventKind) -> LiveEvent {
        LiveEvent::new(EventSource::Simulator, Some(EventUser::new("amy")), kind, &EventLimits::default()).unwrap()
    }

    fn chat(msg: &str) -> LiveEvent {
        make(EventKind::Chat(ChatPayload { message: msg.into() }))
    }

    fn like() -> LiveEvent {
        make(EventKind::Like(LikePayload { count: 1, total_likes: None }))
    }

    async fn wait_until(engine: &EventEngine, delivered: u64) {
        for _ in 0..400 {
            if engine.stats().delivered >= delivered {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("engine did not deliver {delivered} events: {:?}", engine.stats());
    }

    #[tokio::test]
    async fn events_flow_in_order_to_history_and_subscribers() {
        let engine = EventEngine::start(EngineConfig::default());
        let mut rx = engine.subscribe();
        for i in 0..5 {
            assert_eq!(engine.submit(chat(&format!("m{i}"))).await, SubmitOutcome::Accepted);
        }
        wait_until(&engine, 5).await;
        let history = engine.history();
        assert_eq!(history.len(), 5);
        for i in 0..5 {
            let got = rx.recv().await.unwrap();
            assert_eq!(got.id, history[i].id);
        }
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn duplicates_are_removed_by_source_key() {
        let engine = EventEngine::start(EngineConfig::default());
        engine.submit(chat("a").with_dedup_key("k1")).await;
        engine.submit(chat("a again").with_dedup_key("k1")).await;
        engine.submit(chat("b").with_dedup_key("k2")).await;
        engine.submit(chat("no key")).await;
        engine.submit(chat("no key")).await;
        wait_until(&engine, 4).await;
        let stats = engine.stats();
        assert_eq!((stats.received, stats.delivered, stats.duplicates), (5, 4, 1));
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn history_is_bounded_and_limit_can_shrink() {
        let engine = EventEngine::start(EngineConfig { history_limit: 3, ..Default::default() });
        for i in 0..10 {
            engine.submit(chat(&format!("m{i}"))).await;
        }
        wait_until(&engine, 10).await;
        assert_eq!(engine.history().len(), 3);
        engine.set_history_limit(1);
        assert_eq!(engine.history().len(), 1);
        engine.clear_history();
        assert!(engine.history().is_empty());
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn full_queue_drops_low_priority_but_high_priority_waits() {
        // On the single-threaded test runtime the consumer cannot run until we await, so the
        // queue (capacity 1) stays full during the loop below.
        let engine = EventEngine::start(EngineConfig { ingress_capacity: 1, ..Default::default() });
        let mut accepted = 0;
        let mut dropped = 0;
        for _ in 0..50 {
            match engine.submit(like()).await {
                SubmitOutcome::Accepted => accepted += 1,
                SubmitOutcome::Dropped => dropped += 1,
                SubmitOutcome::Closed => panic!("closed"),
            }
        }
        assert_eq!(accepted, 1);
        assert_eq!(dropped, 49);
        assert_eq!(engine.stats().dropped, 49);

        let gift = make(EventKind::Gift(GiftPayload {
            gift_id: None,
            gift_name: "Rose".into(),
            count: 1,
            diamond_value: None,
        }));
        engine.submit(like()).await; // refill the queue
        assert_eq!(engine.submit(gift).await, SubmitOutcome::Accepted);
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn shutdown_drains_queued_events_and_then_refuses_new_ones() {
        let engine = EventEngine::start(EngineConfig::default());
        for i in 0..3 {
            engine.submit(chat(&format!("m{i}"))).await;
        }
        engine.shutdown().await;
        assert_eq!(engine.history().len(), 3);
        assert_eq!(engine.submit(chat("late")).await, SubmitOutcome::Closed);
    }

    #[tokio::test]
    async fn a_slow_subscriber_lags_without_blocking_the_engine() {
        let engine = EventEngine::start(EngineConfig { broadcast_capacity: 4, ..Default::default() });
        let mut slow = engine.subscribe();
        let mut fast = engine.subscribe();
        for i in 0..20 {
            engine.submit(chat(&format!("m{i}"))).await;
            wait_until(&engine, i + 1).await;
            fast.recv().await.unwrap();
        }
        assert_eq!(engine.history().len(), 20);
        assert!(matches!(slow.recv().await, Err(broadcast::error::RecvError::Lagged(_))));
        engine.shutdown().await;
    }
}
