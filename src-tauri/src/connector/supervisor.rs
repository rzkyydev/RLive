//! Connection lifecycle shared by every connector: connect, disconnect, status, automatic
//! reconnect with exponential backoff, and giving up when retrying is pointless.
//!
//! Policy (see `Timing`): after a failure the next attempt waits 2 s, 4 s, 8 s ... up to 60 s
//! (+-20 % jitter). A user who is not live waits at least 30 s. A connection that stayed up for
//! 30 s resets the failure count and is retried almost at once (0.5 s), so an occasional drop of a
//! healthy connection costs a moment, not seconds. After 5 consecutive failures the supervisor stops and reports
//! `failed`; hammering a service that is rate limiting or blocking us would only make things worse.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinHandle};

use super::{
    ConnectionState, ConnectionStatus, ConnectorError, ConnectorLink, ConnectorStats, LinkCounters, LiveConnector,
    RetryPolicy,
};
use crate::core::diagnostics::{global as log, LogLevel};
use crate::core::engine::{EventEngine, SubmitOutcome};
use crate::core::event::EventLimits;

const FORWARD_CAPACITY: usize = 1024;
const FORWARD_DRAIN: Duration = Duration::from_secs(2);
const STOP_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub base_delay: Duration,
    pub max_delay: Duration,
    /// Minimum wait when the user is not live.
    pub offline_min_delay: Duration,
    /// A connection that lasted this long counts as healthy and resets the failure counter.
    pub stable_after: Duration,
    /// Wait before reconnecting after a connection that had been healthy.
    pub quick_retry: Duration,
    pub max_failures: u32,
    pub jitter: bool,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            base_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(60),
            offline_min_delay: Duration::from_secs(30),
            stable_after: Duration::from_secs(30),
            quick_retry: Duration::from_millis(500),
            max_failures: 5,
            jitter: true,
        }
    }
}

impl Timing {
    /// Delay before retry number `failures` (1 = first retry), without jitter.
    pub fn backoff(&self, failures: u32, policy: RetryPolicy) -> Duration {
        let exponent = failures.saturating_sub(1).min(16);
        let mut delay = self.base_delay.saturating_mul(1u32 << exponent).min(self.max_delay);
        if policy == RetryPolicy::Slow {
            delay = delay.max(self.offline_min_delay);
        }
        delay
    }

    fn delay_with_jitter(&self, failures: u32, policy: RetryPolicy) -> Duration {
        let delay = self.backoff(failures, policy);
        if !self.jitter {
            return delay;
        }
        // +-20 %, from the clock's sub-second noise; no randomness dependency needed.
        let noise = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0) % 401;
        delay.mul_f64(0.8 + f64::from(noise) / 1000.0)
    }
}

struct Session {
    cancel: watch::Sender<bool>,
    abort: AbortHandle,
    watcher: JoinHandle<()>,
}

pub struct ConnectorSupervisor {
    connector: Arc<dyn LiveConnector>,
    engine: Arc<EventEngine>,
    state: watch::Sender<ConnectionState>,
    counters: Arc<LinkCounters>,
    timing: Timing,
    session: tokio::sync::Mutex<Option<Session>>,
}

impl ConnectorSupervisor {
    pub fn new(connector: Arc<dyn LiveConnector>, engine: Arc<EventEngine>, timing: Timing) -> Arc<Self> {
        let (state, _) = watch::channel(ConnectionState::disconnected());
        Arc::new(Self {
            connector,
            engine,
            state,
            counters: Arc::new(LinkCounters::default()),
            timing,
            session: tokio::sync::Mutex::new(None),
        })
    }

    pub fn state(&self) -> ConnectionState {
        self.state.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<ConnectionState> {
        self.state.subscribe()
    }

    pub fn stats(&self) -> ConnectorStats {
        self.counters.snapshot()
    }

    pub fn connector_name(&self) -> &'static str {
        self.connector.name()
    }

    /// Starts (or restarts) a session for `target`. Returns immediately; progress is reported
    /// through [`ConnectorSupervisor::subscribe`].
    pub async fn connect(self: &Arc<Self>, target: String, limits: EventLimits) -> Result<(), ConnectorError> {
        let target = target.trim().to_string();
        if target.is_empty() {
            return Err(ConnectorError::InvalidTarget("Enter a TikTok username first".into()));
        }
        let mut slot = self.session.lock().await;
        if let Some(old) = slot.take() {
            Self::stop(old).await;
        }
        self.set(|s| {
            *s = ConnectionState {
                status: ConnectionStatus::Connecting,
                target: Some(target.clone()),
                attempt: 1,
                ..ConnectionState::disconnected()
            }
        });

        let (cancel, cancel_rx) = watch::channel(false);
        let me = self.clone();
        let inner = tokio::spawn(async move { me.run_session(target, limits, cancel_rx).await });
        let abort = inner.abort_handle();
        let me = self.clone();
        let watcher = tokio::spawn(async move {
            if let Err(e) = inner.await {
                if e.is_panic() {
                    me.set(|s| {
                        s.status = ConnectionStatus::Failed;
                        s.message = Some("Internal error in the connector".into());
                        s.retry_in_ms = None;
                        s.connected_at_ms = None;
                    });
                }
            }
        });
        *slot = Some(Session { cancel, abort, watcher });
        Ok(())
    }

    /// Stops the current session (if any) and waits until the connection is closed.
    pub async fn disconnect(&self) {
        let mut slot = self.session.lock().await;
        if let Some(old) = slot.take() {
            Self::stop(old).await;
        }
        self.set(|s| *s = ConnectionState::disconnected());
    }

    async fn stop(session: Session) {
        session.cancel.send_replace(true);
        if tokio::time::timeout(STOP_TIMEOUT, session.watcher).await.is_err() {
            session.abort.abort();
        }
    }

    fn set(&self, change: impl FnOnce(&mut ConnectionState)) {
        self.state.send_modify(change);
    }

    async fn run_session(self: Arc<Self>, target: String, limits: EventLimits, mut cancel: watch::Receiver<bool>) {
        let mut failures: u32 = 0;
        let mut attempt: u32 = 0;
        loop {
            attempt += 1;
            let reconnecting = attempt > 1;
            self.set(|s| {
                s.status = if reconnecting { ConnectionStatus::Reconnecting } else { ConnectionStatus::Connecting };
                s.attempt = attempt;
                s.retry_in_ms = None;
                s.connected_at_ms = None;
            });

            log().log(LogLevel::Info, &format!("Connecting to @{target} (attempt {attempt})"));
            let attempt_started = Instant::now();
            let (tx, rx) = mpsc::channel(FORWARD_CAPACITY);
            let forwarder = tokio::spawn(forward(rx, self.engine.clone()));
            let connected_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
            let on_connected: Arc<dyn Fn() + Send + Sync> = {
                let me = self.clone();
                let connected_at = connected_at.clone();
                let target = target.clone();
                Arc::new(move || {
                    *connected_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                    log().log(LogLevel::Info, &format!("Connected to @{target}"));
                    me.set(|s| {
                        s.status = ConnectionStatus::Connected;
                        s.message = None;
                        s.retry_in_ms = None;
                        s.connected_at_ms = Some(now_ms());
                    });
                })
            };
            let link = ConnectorLink::new(tx, on_connected, self.counters.clone(), limits);

            let outcome = tokio::select! {
                _ = cancelled(&mut cancel) => None,
                result = self.connector.run(&target, link) => Some(result),
            };
            // `run` was dropped or finished, so every sender is gone: the forwarder drains and ends.
            let _ = tokio::time::timeout(FORWARD_DRAIN, forwarder).await;

            let Some(result) = outcome else {
                log().log(LogLevel::Info, "Disconnected by the user");
                break;
            };
            let error = match result {
                Ok(()) => ConnectorError::Transient("The connection ended".into()),
                Err(e) => e,
            };

            let was_stable = connected_at
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some_and(|at| at.elapsed() >= self.timing.stable_after);
            let up_for = connected_at.lock().unwrap_or_else(|e| e.into_inner()).map(|at| at.elapsed());
            log().log(
                LogLevel::Warn,
                &match up_for {
                    Some(d) => format!("Connection to @{target} ended after {}s: {error}", d.as_secs()),
                    None => format!("Could not connect to @{target} ({}s): {error}", attempt_started.elapsed().as_secs()),
                },
            );
            if was_stable {
                failures = 0;
            }

            let policy = error.retry_policy();
            failures += 1;
            if policy == RetryPolicy::Never || failures >= self.timing.max_failures {
                let message = if policy == RetryPolicy::Never {
                    error.to_string()
                } else {
                    format!("Gave up after {failures} attempts. Last error: {error}")
                };
                log().log(LogLevel::Warn, &format!("Giving up: {message}"));
                self.set(|s| {
                    s.status = ConnectionStatus::Failed;
                    s.message = Some(message);
                    s.retry_in_ms = None;
                    s.connected_at_ms = None;
                });
                return;
            }

            let delay = if was_stable && policy == RetryPolicy::Normal {
                self.timing.quick_retry
            } else {
                self.timing.delay_with_jitter(failures, policy)
            };
            log().log(LogLevel::Info, &format!("Retrying in {} ms (failure {failures} of {})", delay.as_millis(), self.timing.max_failures));
            self.set(|s| {
                s.status = ConnectionStatus::Reconnecting;
                s.message = Some(error.to_string());
                s.retry_in_ms = Some(delay.as_millis() as u64);
                s.connected_at_ms = None;
            });
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = cancelled(&mut cancel) => break,
            }
        }
        self.set(|s| *s = ConnectionState::disconnected());
    }
}

async fn cancelled(rx: &mut watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Moves events from the connector's bounded queue into the engine, honouring its backpressure.
async fn forward(mut rx: mpsc::Receiver<crate::core::event::LiveEvent>, engine: Arc<EventEngine>) {
    while let Some(event) = rx.recv().await {
        if engine.submit(event).await == SubmitOutcome::Closed {
            break;
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connector::ConnectorFuture;
    use crate::core::engine::EngineConfig;
    use crate::core::event::{ChatPayload, EventKind, EventSource, EventUser, LiveEvent};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU32, Ordering};

    enum Step {
        Fail(ConnectorError),
        /// Connects, emits the events, then stays connected until dropped.
        Hold(Vec<LiveEvent>),
        /// Connects, stays up for `ms`, then fails.
        DropAfter(u64, ConnectorError),
        Panic,
    }

    struct DropCount(Arc<AtomicU32>);
    impl Drop for DropCount {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct Fake {
        steps: Mutex<VecDeque<Step>>,
        attempts: Arc<AtomicU32>,
        dropped: Arc<AtomicU32>,
    }

    impl Fake {
        fn new(steps: Vec<Step>) -> Arc<Self> {
            Arc::new(Self {
                steps: Mutex::new(steps.into()),
                attempts: Arc::new(AtomicU32::new(0)),
                dropped: Arc::new(AtomicU32::new(0)),
            })
        }
        fn attempts(&self) -> u32 {
            self.attempts.load(Ordering::SeqCst)
        }
    }

    impl LiveConnector for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn run<'a>(&'a self, _target: &'a str, link: ConnectorLink) -> ConnectorFuture<'a, Result<(), ConnectorError>> {
            let step = self
                .steps
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Step::Fail(ConnectorError::Transient("script exhausted".into())));
            self.attempts.fetch_add(1, Ordering::SeqCst);
            let guard = DropCount(self.dropped.clone());
            Box::pin(async move {
                let _guard = guard;
                match step {
                    Step::Fail(e) => Err(e),
                    Step::Hold(events) => {
                        link.connected();
                        for e in events {
                            link.emit(e);
                        }
                        std::future::pending::<()>().await;
                        Ok(())
                    }
                    Step::DropAfter(ms, e) => {
                        link.connected();
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                        Err(e)
                    }
                    Step::Panic => panic!("boom"),
                }
            })
        }
    }

    fn fast() -> Timing {
        Timing {
            base_delay: Duration::from_millis(10),
            max_delay: Duration::from_millis(40),
            offline_min_delay: Duration::from_millis(30),
            stable_after: Duration::from_millis(40),
            quick_retry: Duration::from_millis(3),
            max_failures: 3,
            jitter: false,
        }
    }

    fn transient() -> ConnectorError {
        ConnectorError::Transient("network down".into())
    }

    fn chat(msg: &str) -> LiveEvent {
        LiveEvent::new(
            EventSource::TikTok,
            Some(EventUser::new("amy")),
            EventKind::Chat(ChatPayload { message: msg.into() }),
            &EventLimits::default(),
        )
        .unwrap()
    }

    fn setup(steps: Vec<Step>, timing: Timing) -> (Arc<Fake>, Arc<ConnectorSupervisor>, Arc<EventEngine>) {
        let engine = EventEngine::start(EngineConfig::default());
        let fake = Fake::new(steps);
        let sup = ConnectorSupervisor::new(fake.clone(), engine.clone(), timing);
        (fake, sup, engine)
    }

    async fn wait_for(sup: &ConnectorSupervisor, what: &str, pred: impl Fn(&ConnectionState) -> bool) -> ConnectionState {
        let mut rx = sup.subscribe();
        let result = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let current = rx.borrow_and_update().clone();
                if pred(&current) {
                    return current;
                }
                rx.changed().await.expect("state channel closed");
            }
        })
        .await;
        result.unwrap_or_else(|_| panic!("timed out waiting for {what}; state: {:?}", sup.state()))
    }

    #[test]
    fn backoff_doubles_up_to_the_cap_and_offline_waits_longer() {
        let t = Timing::default();
        let secs: Vec<u64> = (1..=8).map(|n| t.backoff(n, RetryPolicy::Normal).as_secs()).collect();
        assert_eq!(secs, vec![2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(t.backoff(1, RetryPolicy::Slow).as_secs(), 30);
        assert_eq!(t.backoff(4, RetryPolicy::Slow).as_secs(), 30);
        assert_eq!(t.backoff(6, RetryPolicy::Slow).as_secs(), 60);
        assert_eq!(t.backoff(1000, RetryPolicy::Normal).as_secs(), 60);
    }

    #[tokio::test]
    async fn connects_forwards_events_and_disconnect_closes_the_connection() {
        let (fake, sup, engine) = setup(vec![Step::Hold(vec![chat("a"), chat("b")])], fast());
        sup.connect("amy".into(), EventLimits::default()).await.unwrap();
        let state = wait_for(&sup, "connected", |s| s.status == ConnectionStatus::Connected).await;
        assert_eq!(state.target.as_deref(), Some("amy"));
        assert!(state.connected_at_ms.is_some());
        for _ in 0..200 {
            if engine.stats().delivered == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(engine.stats().delivered, 2);
        assert_eq!(sup.stats().emitted, 2);

        sup.disconnect().await;
        assert_eq!(sup.state(), ConnectionState::disconnected());
        assert_eq!(fake.dropped.load(Ordering::SeqCst), 1, "connection future must be dropped");
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn transient_errors_retry_then_give_up() {
        let (fake, sup, engine) = setup(vec![], fast());
        sup.connect("amy".into(), EventLimits::default()).await.unwrap();
        let state = wait_for(&sup, "failed", |s| s.status == ConnectionStatus::Failed).await;
        assert_eq!(fake.attempts(), 3);
        assert!(state.message.unwrap().contains("Gave up after 3 attempts"));
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn fatal_errors_are_not_retried() {
        let (fake, sup, engine) = setup(vec![Step::Fail(ConnectorError::Fatal("user not found".into()))], fast());
        sup.connect("nobody".into(), EventLimits::default()).await.unwrap();
        let state = wait_for(&sup, "failed", |s| s.status == ConnectionStatus::Failed).await;
        assert_eq!(fake.attempts(), 1);
        assert_eq!(state.message.as_deref(), Some("user not found"));
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn reconnects_after_a_failure_and_recovers() {
        let (fake, sup, engine) = setup(vec![Step::Fail(transient()), Step::Hold(vec![])], fast());
        sup.connect("amy".into(), EventLimits::default()).await.unwrap();
        let state = wait_for(&sup, "connected", |s| s.status == ConnectionStatus::Connected).await;
        assert_eq!(state.attempt, 2);
        assert_eq!(fake.attempts(), 2);
        sup.disconnect().await;
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn a_stable_connection_resets_the_failure_counter() {
        // max_failures = 3. Without a reset the supervisor would give up at attempt 3 (the stable
        // connection counts as the third failure); with the reset it keeps going and gives up at
        // attempt 5 (failures: 1, 2, reset, 1, 2... then 3).
        let steps = vec![
            Step::Fail(transient()),
            Step::Fail(transient()),
            Step::DropAfter(120, transient()), // stable (>= 40 ms): counter resets
            Step::Fail(transient()),
            Step::Fail(transient()),
        ];
        let (fake, sup, engine) = setup(steps, fast());
        sup.connect("amy".into(), EventLimits::default()).await.unwrap();
        wait_for(&sup, "failed", |s| s.status == ConnectionStatus::Failed).await;
        assert_eq!(fake.attempts(), 5);
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn a_healthy_connection_that_drops_is_retried_almost_at_once() {
        let slow = Timing { base_delay: Duration::from_secs(30), max_delay: Duration::from_secs(60), ..fast() };
        let (fake, sup, engine) = setup(vec![Step::DropAfter(120, transient()), Step::Hold(vec![])], slow);
        sup.connect("amy".into(), EventLimits::default()).await.unwrap();
        let state = wait_for(&sup, "reconnecting", |s| s.status == ConnectionStatus::Reconnecting).await;
        assert_eq!(state.retry_in_ms, Some(3), "a stable session earns the quick retry, not the 30 s backoff");
        wait_for(&sup, "connected again", |s| s.status == ConnectionStatus::Connected && s.attempt == 2).await;
        assert_eq!(fake.attempts(), 2);
        sup.disconnect().await;
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn offline_users_are_retried_with_the_longer_delay() {
        let (_fake, sup, engine) =
            setup(vec![Step::Fail(ConnectorError::Offline("not live".into())), Step::Hold(vec![])], fast());
        sup.connect("amy".into(), EventLimits::default()).await.unwrap();
        let state = wait_for(&sup, "reconnecting", |s| s.status == ConnectionStatus::Reconnecting).await;
        assert_eq!(state.retry_in_ms, Some(30));
        assert_eq!(state.message.as_deref(), Some("not live"));
        sup.disconnect().await;
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn disconnect_cancels_a_pending_retry_immediately() {
        let slow = Timing { base_delay: Duration::from_secs(30), max_delay: Duration::from_secs(60), ..fast() };
        let (fake, sup, engine) = setup(vec![Step::Fail(transient())], slow);
        sup.connect("amy".into(), EventLimits::default()).await.unwrap();
        wait_for(&sup, "reconnecting", |s| s.status == ConnectionStatus::Reconnecting).await;
        let started = Instant::now();
        sup.disconnect().await;
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(sup.state(), ConnectionState::disconnected());
        assert_eq!(fake.attempts(), 1);
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn connecting_again_replaces_the_old_session() {
        let (fake, sup, engine) = setup(vec![Step::Hold(vec![]), Step::Hold(vec![])], fast());
        sup.connect("amy".into(), EventLimits::default()).await.unwrap();
        wait_for(&sup, "connected", |s| s.status == ConnectionStatus::Connected).await;
        sup.connect("bob".into(), EventLimits::default()).await.unwrap();
        let state = wait_for(&sup, "connected to bob", |s| {
            s.status == ConnectionStatus::Connected && s.target.as_deref() == Some("bob")
        })
        .await;
        assert_eq!(state.attempt, 1);
        assert_eq!(fake.attempts(), 2);
        assert_eq!(fake.dropped.load(Ordering::SeqCst), 1, "the first connection must have been closed");
        sup.disconnect().await;
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn a_panicking_connector_ends_in_failed_not_stuck() {
        let (_fake, sup, engine) = setup(vec![Step::Panic], fast());
        sup.connect("amy".into(), EventLimits::default()).await.unwrap();
        let state = wait_for(&sup, "failed", |s| s.status == ConnectionStatus::Failed).await;
        assert_eq!(state.message.as_deref(), Some("Internal error in the connector"));
        engine.shutdown().await;
    }

    #[tokio::test]
    async fn empty_target_is_rejected() {
        let (fake, sup, engine) = setup(vec![], fast());
        let err = sup.connect("   ".into(), EventLimits::default()).await.unwrap_err();
        assert!(matches!(err, ConnectorError::InvalidTarget(_)));
        assert_eq!(fake.attempts(), 0);
        assert_eq!(sup.state(), ConnectionState::disconnected());
        engine.shutdown().await;
    }
}
