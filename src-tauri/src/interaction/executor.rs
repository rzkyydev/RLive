//! Runs rules. Subscribes to the event engine; every matching rule runs in its own task, so one
//! slow rule (a long delay, a stuck sound) never holds up the others or the event pipeline.
//!
//! Safety limits: at most 16 rule executions at once (more are recorded as skipped), an optional
//! per-rule cooldown, and a bounded in-memory log of recent executions.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::FutureExt;
use serde::Serialize;
use tokio::sync::{broadcast::error::RecvError, watch, Semaphore};
use tokio::task::JoinHandle;

use super::rule::{render_template, CounterAction, ExecContext, Interaction, Rule};
use crate::audio::{PlayRequest, SoundPlayer};
use crate::core::engine::EventEngine;
use crate::core::event::{EventKind, LiveEvent};
use crate::core::text::clean_text;
use crate::overlay::OverlayPort;
use crate::tts::{SpeakOutcome, TtsQueue};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct ResolvedSound {
    pub path: PathBuf,
    /// 0-100.
    pub volume: u8,
}

/// Finds a sound in the library by id.
pub type SoundResolver = Arc<dyn Fn(&str) -> Option<ResolvedSound> + Send + Sync>;

#[derive(Debug, Clone, Copy)]
pub struct ExecLimits {
    pub max_concurrent: usize,
    pub log_capacity: usize,
}

impl Default for ExecLimits {
    fn default() -> Self {
        Self { max_concurrent: 16, log_capacity: 200 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecStatus {
    Running,
    Succeeded,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExecutionRecord {
    pub id: u64,
    pub rule_id: String,
    pub rule_name: String,
    /// What started it, for example "gift from @amy" or "manual run".
    pub trigger: String,
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
    pub status: ExecStatus,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InteractionSnapshot {
    /// Newest first.
    pub executions: Vec<ExecutionRecord>,
    pub counters: BTreeMap<String, i64>,
}

#[derive(Default)]
struct ExecLog {
    next_id: u64,
    entries: VecDeque<ExecutionRecord>,
}

pub struct InteractionEngine {
    rules: RwLock<Arc<Vec<Rule>>>,
    counters: Mutex<BTreeMap<String, i64>>,
    log: Mutex<ExecLog>,
    log_capacity: usize,
    changes: watch::Sender<u64>,
    cooldowns: Mutex<HashMap<String, Instant>>,
    permits: Arc<Semaphore>,
    player: Arc<dyn SoundPlayer>,
    tts: Arc<TtsQueue>,
    overlay: Arc<dyn OverlayPort>,
    sounds: SoundResolver,
    shutdown_tx: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl InteractionEngine {
    /// Starts listening to `events`. Must be called inside a Tokio runtime.
    pub fn start(
        events: Arc<EventEngine>,
        player: Arc<dyn SoundPlayer>,
        tts: Arc<TtsQueue>,
        overlay: Arc<dyn OverlayPort>,
        sounds: SoundResolver,
        rules: Vec<Rule>,
        limits: ExecLimits,
    ) -> Arc<Self> {
        let (changes, _) = watch::channel(0);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let engine = Arc::new(Self {
            rules: RwLock::new(Arc::new(rules)),
            counters: Mutex::new(BTreeMap::new()),
            log: Mutex::new(ExecLog::default()),
            log_capacity: limits.log_capacity.max(1),
            changes,
            cooldowns: Mutex::new(HashMap::new()),
            permits: Arc::new(Semaphore::new(limits.max_concurrent.max(1))),
            player,
            tts,
            overlay,
            sounds,
            shutdown_tx,
            task: Mutex::new(None),
        });
        let rx = events.subscribe();
        let task = tokio::spawn(engine.clone().listen(rx, shutdown_rx));
        *lock(&engine.task) = Some(task);
        engine
    }

    async fn listen(
        self: Arc<Self>,
        mut rx: tokio::sync::broadcast::Receiver<Arc<LiveEvent>>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                message = rx.recv() => match message {
                    Ok(event) => self.dispatch(&event),
                    // Missed events cannot be replayed; keep going with the next ones.
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break,
                },
            }
        }
    }

    fn dispatch(self: &Arc<Self>, event: &LiveEvent) {
        let rules = self.rules();
        for rule in rules.iter().filter(|r| r.enabled && r.matches(event)) {
            let trigger = describe_trigger(event);
            self.launch(rule.clone(), ExecContext::from_event(event), trigger, true);
        }
    }

    pub fn rules(&self) -> Arc<Vec<Rule>> {
        self.rules.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_rules(&self, rules: Vec<Rule>) {
        *self.rules.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(rules);
    }

    pub fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn snapshot(&self, limit: usize) -> InteractionSnapshot {
        let executions = lock(&self.log).entries.iter().rev().take(limit).cloned().collect();
        InteractionSnapshot { executions, counters: lock(&self.counters).clone() }
    }

    pub fn reset_counters(&self) {
        lock(&self.counters).clear();
        self.bump();
    }

    /// Runs a rule's interactions now with sample values, whether or not it is enabled and
    /// ignoring its conditions and cooldown. Used for "test" and for manual-trigger rules.
    pub fn run_rule(self: &Arc<Self>, rule_id: &str) -> Result<(), String> {
        let rule = self
            .rules()
            .iter()
            .find(|r| r.id == rule_id)
            .cloned()
            .ok_or_else(|| "That rule no longer exists.".to_string())?;
        self.launch(rule, ExecContext::sample(), "manual run".into(), false);
        Ok(())
    }

    fn launch(self: &Arc<Self>, rule: Rule, ctx: ExecContext, trigger: String, respect_cooldown: bool) {
        if respect_cooldown && rule.cooldown_ms > 0 {
            let mut cooldowns = lock(&self.cooldowns);
            let wait = Duration::from_millis(u64::from(rule.cooldown_ms));
            if cooldowns.get(&rule.id).is_some_and(|last| last.elapsed() < wait) {
                return;
            }
            cooldowns.insert(rule.id.clone(), Instant::now());
        }
        let permit = match self.permits.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) => {
                self.record_skipped(&rule, &trigger, "Too many rules were running at once.");
                return;
            }
        };
        let id = self.begin(&rule, &trigger);
        let me = self.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let outcome = AssertUnwindSafe(me.execute(&rule, &ctx)).catch_unwind().await;
            let (status, message) = outcome.unwrap_or((ExecStatus::Failed, Some("Internal error while running the rule.".into())));
            me.finish(id, status, message);
        });
    }

    async fn execute(&self, rule: &Rule, ctx: &ExecContext) -> (ExecStatus, Option<String>) {
        let mut failures: Vec<String> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut shutdown = self.shutdown_tx.subscribe();

        for interaction in &rule.interactions {
            match interaction {
                Interaction::PlaySound { sound_id } => match (self.sounds)(sound_id) {
                    None => failures.push("The sound is no longer in the soundboard.".into()),
                    Some(sound) => {
                        if let Err(e) = self.player.play(PlayRequest { path: sound.path, volume: sound.volume }).await {
                            failures.push(e.to_string());
                        }
                    }
                },
                Interaction::Speak { text } => {
                    match self.tts.submit(&render_template(text, ctx)) {
                        SpeakOutcome::Queued => {}
                        SpeakOutcome::Disabled => notes.push("Speech is turned off.".into()),
                        SpeakOutcome::Empty => notes.push("There was nothing to say.".into()),
                        SpeakOutcome::Blacklisted => notes.push("Speech skipped: blocked by the blacklist.".into()),
                        SpeakOutcome::Duplicate => notes.push("Speech skipped: the same text was spoken recently.".into()),
                        SpeakOutcome::QueueFull => failures.push("The speech queue is full.".into()),
                        SpeakOutcome::NoProvider => failures.push("No speech engine is available on this system.".into()),
                    }
                }
                Interaction::ShowAlert { title, text } => {
                    let title = clean_text(&render_template(title, ctx), 80);
                    let text = clean_text(&render_template(text, ctx), 200);
                    match self.overlay.show_alert(&title, &text) {
                        Ok(0) => notes.push("No alerts overlay is connected in OBS.".into()),
                        Ok(_) => {}
                        Err(e) => failures.push(e),
                    }
                }
                Interaction::SendWebsocket { text } => {
                    let text = clean_text(&render_template(text, ctx), 300);
                    match self.overlay.send_message(&text) {
                        Ok(0) => notes.push("No custom overlay is connected.".into()),
                        Ok(_) => {}
                        Err(e) => failures.push(e),
                    }
                }
                Interaction::UpdateCounter { counter, action } => self.apply_counter(counter, action, ctx),
                Interaction::Delay { ms } => {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(u64::from(*ms))) => {}
                        _ = shutdown.changed() => return (ExecStatus::Skipped, Some("Stopped because RLive is closing.".into())),
                    }
                }
            }
        }

        match failures.split_first() {
            Some((first, rest)) if rest.is_empty() => (ExecStatus::Failed, Some(first.clone())),
            Some((first, rest)) => (ExecStatus::Failed, Some(format!("{first} (and {} more problems)", rest.len()))),
            None => (ExecStatus::Succeeded, (!notes.is_empty()).then(|| notes.join(" "))),
        }
    }

    fn apply_counter(&self, name: &str, action: &CounterAction, ctx: &ExecContext) {
        let mut counters = lock(&self.counters);
        let slot = counters.entry(name.to_string()).or_insert(0);
        match action {
            CounterAction::Add { amount, per } => {
                let factor = per.map_or(1, |unit| ctx.unit_value(unit));
                *slot = slot.saturating_add(amount.saturating_mul(factor));
            }
            CounterAction::Set { value } => *slot = *value,
            CounterAction::Reset => *slot = 0,
        }
        drop(counters);
        self.bump();
    }

    fn bump(&self) {
        self.changes.send_modify(|v| *v += 1);
    }

    fn begin(&self, rule: &Rule, trigger: &str) -> u64 {
        let id = self.push_record(rule, trigger, ExecStatus::Running, None);
        self.bump();
        id
    }

    fn record_skipped(&self, rule: &Rule, trigger: &str, why: &str) {
        self.push_record(rule, trigger, ExecStatus::Skipped, Some(why.to_string()));
        self.bump();
    }

    fn push_record(&self, rule: &Rule, trigger: &str, status: ExecStatus, message: Option<String>) -> u64 {
        let mut log = lock(&self.log);
        log.next_id += 1;
        let id = log.next_id;
        let finished = (status != ExecStatus::Running).then(now_ms);
        log.entries.push_back(ExecutionRecord {
            id,
            rule_id: rule.id.clone(),
            rule_name: rule.name.clone(),
            trigger: trigger.to_string(),
            started_ms: now_ms(),
            finished_ms: finished,
            status,
            message,
        });
        while log.entries.len() > self.log_capacity {
            log.entries.pop_front();
        }
        id
    }

    fn finish(&self, id: u64, status: ExecStatus, message: Option<String>) {
        {
            let mut log = lock(&self.log);
            if let Some(record) = log.entries.iter_mut().rev().find(|r| r.id == id) {
                record.status = status;
                record.message = message;
                record.finished_ms = Some(now_ms());
            }
        }
        self.bump();
    }

    pub async fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
        let handle = lock(&self.task).take();
        if let Some(handle) = handle {
            let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, handle).await;
        }
    }
}

fn describe_trigger(event: &LiveEvent) -> String {
    let who = event.user.as_ref().map(|u| format!(" from @{}", u.username)).unwrap_or_default();
    let what = match &event.kind {
        EventKind::Chat(_) => "chat",
        EventKind::Gift(_) => "gift",
        EventKind::Follow => "follow",
        EventKind::Like(_) => "like",
        EventKind::Share => "share",
        EventKind::Join => "join",
        EventKind::RoomStatus(_) => "room update",
    };
    format!("{what}{who}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioError, AudioFuture};
    use crate::core::engine::EngineConfig;
    use crate::core::event::{ChatPayload, EventLimits, EventSource, EventUser, GiftPayload};
    use crate::interaction::rule::{Activity, Condition, CounterUnit, NumberMode};
    use crate::storage::files::TtsSettings;
    use crate::tts::{NoProvider, TtsError, TtsFuture, TtsProvider};

    #[derive(Default)]
    struct FakePlayer {
        played: Mutex<Vec<PlayRequest>>,
        fail: bool,
    }

    impl SoundPlayer for FakePlayer {
        fn play(&self, request: PlayRequest) -> AudioFuture<'_, Result<(), AudioError>> {
            Box::pin(async move {
                if self.fail {
                    return Err(AudioError::NoDevice("test".into()));
                }
                self.played.lock().unwrap().push(request);
                Ok(())
            })
        }
        fn stop_all(&self) {}
        fn set_master_volume(&self, _: u8) {}
    }

    #[derive(Default)]
    struct FakeVoice {
        spoken: Mutex<Vec<String>>,
    }

    impl TtsProvider for FakeVoice {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn available(&self) -> bool {
            true
        }
        fn speak<'a>(&'a self, text: &'a str, _options: &'a crate::tts::SpeakOptions) -> TtsFuture<'a, Result<(), TtsError>> {
            Box::pin(async move {
                self.spoken.lock().unwrap().push(text.to_string());
                Ok(())
            })
        }
        fn stop(&self) {}
    }

    #[derive(Default)]
    struct FakeOverlay {
        alerts: Mutex<Vec<(String, String)>>,
        messages: Mutex<Vec<String>>,
        /// Number of connected pages to report; `None` makes every call fail.
        connected: Mutex<Option<usize>>,
    }

    impl OverlayPort for FakeOverlay {
        fn show_alert(&self, title: &str, text: &str) -> Result<usize, String> {
            self.alerts.lock().unwrap().push((title.into(), text.into()));
            self.connected.lock().unwrap().ok_or_else(|| "The overlay server is not running.".to_string())
        }
        fn send_message(&self, text: &str) -> Result<usize, String> {
            self.messages.lock().unwrap().push(text.into());
            self.connected.lock().unwrap().ok_or_else(|| "The overlay server is not running.".to_string())
        }
    }

    struct Rig {
        events: Arc<EventEngine>,
        engine: Arc<InteractionEngine>,
        player: Arc<FakePlayer>,
        voice: Arc<FakeVoice>,
        overlay: Arc<FakeOverlay>,
    }

    fn rig_with(rules: Vec<Rule>, player: FakePlayer, limits: ExecLimits, provider: Option<Arc<dyn TtsProvider>>) -> Rig {
        let events = EventEngine::start(EngineConfig::default());
        let player = Arc::new(player);
        let voice = Arc::new(FakeVoice::default());
        let overlay = Arc::new(FakeOverlay { connected: Mutex::new(Some(1)), ..Default::default() });
        let provider: Arc<dyn TtsProvider> = provider.unwrap_or_else(|| voice.clone());
        let tts = TtsQueue::start(provider, TtsSettings { dedupe_window_secs: 0, ..TtsSettings::default() });
        let sounds: SoundResolver = Arc::new(|id| {
            (id == "snd-1").then(|| ResolvedSound { path: PathBuf::from("/sounds/one.wav"), volume: 80 })
        });
        let engine = InteractionEngine::start(events.clone(), player.clone(), tts, overlay.clone(), sounds, rules, limits);
        Rig { events, engine, player, voice, overlay }
    }

    fn rig(rules: Vec<Rule>) -> Rig {
        rig_with(rules, FakePlayer::default(), ExecLimits::default(), None)
    }

    fn make_rule(name: &str, activity: Activity, conditions: Vec<Condition>, interactions: Vec<Interaction>) -> Rule {
        Rule { id: name.into(), name: name.into(), enabled: true, activity, conditions, interactions, cooldown_ms: 0 }
    }

    fn sound() -> Interaction {
        Interaction::PlaySound { sound_id: "snd-1".into() }
    }

    fn gift(user: &str, name: &str, count: u32, diamonds: Option<u64>) -> LiveEvent {
        LiveEvent::new(
            EventSource::Simulator,
            Some(EventUser::new(user)),
            EventKind::Gift(GiftPayload { gift_id: None, gift_name: name.into(), count, diamond_value: diamonds }),
            &EventLimits::default(),
        )
        .unwrap()
    }

    fn chat(msg: &str) -> LiveEvent {
        LiveEvent::new(
            EventSource::Simulator,
            Some(EventUser::new("amy")),
            EventKind::Chat(ChatPayload { message: msg.into() }),
            &EventLimits::default(),
        )
        .unwrap()
    }

    async fn until(what: &str, cond: impl Fn() -> bool) {
        for _ in 0..600 {
            if cond() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("timed out waiting for: {what}");
    }

    async fn finished(r: &Rig, count: usize) -> Vec<ExecutionRecord> {
        until("executions to finish", || {
            let s = r.engine.snapshot(100);
            s.executions.len() >= count && s.executions.iter().all(|e| e.status != ExecStatus::Running)
        })
        .await;
        r.engine.snapshot(100).executions
    }

    #[tokio::test]
    async fn a_matching_gift_plays_the_sound_and_others_do_nothing() {
        let rule = make_rule(
            "big gifts",
            Activity::GiftReceived,
            vec![Condition::GiftName { value: "rose".into() }, Condition::GiftCount { mode: NumberMode::AtLeast, value: 5 }],
            vec![sound()],
        );
        let r = rig(vec![rule]);
        r.events.submit(gift("a", "Rose", 1, None)).await; // count too low
        r.events.submit(gift("a", "Lion", 9, None)).await; // wrong gift
        r.events.submit(chat("hello")).await; // wrong activity
        r.events.submit(gift("a", "Rose", 5, None)).await; // match
        let runs = finished(&r, 1).await;
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, ExecStatus::Succeeded);
        assert_eq!(runs[0].trigger, "gift from @a");
        let played = r.player.played.lock().unwrap();
        assert_eq!(played.len(), 1);
        assert_eq!((played[0].path.to_str(), played[0].volume), (Some("/sounds/one.wav"), 80));
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn interactions_run_in_order_and_counters_use_the_event_value() {
        let rule = make_rule(
            "tally",
            Activity::GiftReceived,
            vec![],
            vec![
                Interaction::UpdateCounter {
                    counter: "gifts".into(),
                    action: CounterAction::Add { amount: 1, per: Some(CounterUnit::GiftCount) },
                },
                Interaction::Delay { ms: 30 },
                Interaction::UpdateCounter { counter: "events".into(), action: CounterAction::Add { amount: 1, per: None } },
                Interaction::Speak { text: "Thanks {username} for {count} {gift}".into() },
            ],
        );
        let r = rig(vec![rule]);
        r.events.submit(gift("amy", "Rose", 3, None)).await;
        r.events.submit(gift("bob", "Rose", 2, None)).await;
        let runs = finished(&r, 2).await;
        assert!(runs.iter().all(|e| e.status == ExecStatus::Succeeded), "{runs:?}");
        let counters = r.engine.snapshot(10).counters;
        assert_eq!(counters.get("gifts"), Some(&5));
        assert_eq!(counters.get("events"), Some(&2));
        until("speech", || r.voice.spoken.lock().unwrap().len() == 2).await;
        let mut spoken = r.voice.spoken.lock().unwrap().clone();
        spoken.sort();
        assert_eq!(spoken, vec!["Thanks amy for 3 Rose", "Thanks bob for 2 Rose"]);

        r.engine.reset_counters();
        assert!(r.engine.snapshot(10).counters.is_empty());
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn counters_can_be_set_and_reset_by_rules() {
        let set = make_rule(
            "set",
            Activity::ManualTrigger,
            vec![],
            vec![
                Interaction::UpdateCounter { counter: "c".into(), action: CounterAction::Set { value: 42 } },
                Interaction::UpdateCounter { counter: "d".into(), action: CounterAction::Add { amount: 5, per: Some(CounterUnit::DiamondValue) } },
            ],
        );
        let reset = make_rule("reset", Activity::ManualTrigger, vec![], vec![Interaction::UpdateCounter { counter: "c".into(), action: CounterAction::Reset }]);
        let r = rig(vec![set, reset]);
        r.engine.run_rule("set").unwrap();
        finished(&r, 1).await;
        let c = r.engine.snapshot(10).counters;
        assert_eq!((c.get("c"), c.get("d")), (Some(&42), Some(&5)));
        r.engine.run_rule("reset").unwrap();
        finished(&r, 2).await;
        assert_eq!(r.engine.snapshot(10).counters.get("c"), Some(&0));
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn disabled_and_manual_rules_ignore_events_but_can_be_run_on_demand() {
        let mut disabled = make_rule("off", Activity::ChatReceived, vec![], vec![sound()]);
        disabled.enabled = false;
        let manual = make_rule("button", Activity::ManualTrigger, vec![], vec![sound()]);
        let r = rig(vec![disabled, manual]);
        r.events.submit(chat("hello")).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(r.engine.snapshot(10).executions.is_empty());

        r.engine.run_rule("off").unwrap(); // testing a disabled rule is allowed
        r.engine.run_rule("button").unwrap();
        let runs = finished(&r, 2).await;
        assert!(runs.iter().all(|e| e.trigger == "manual run" && e.status == ExecStatus::Succeeded));
        assert_eq!(r.player.played.lock().unwrap().len(), 2);
        assert!(r.engine.run_rule("missing").is_err());
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn cooldown_limits_automatic_runs_only() {
        let mut rule = make_rule("cool", Activity::ChatReceived, vec![], vec![sound()]);
        rule.cooldown_ms = 60_000;
        let r = rig(vec![rule]);
        for _ in 0..5 {
            r.events.submit(chat("hello")).await;
        }
        finished(&r, 1).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(r.engine.snapshot(10).executions.len(), 1);
        r.engine.run_rule("cool").unwrap(); // a manual run ignores the cooldown
        assert_eq!(finished(&r, 2).await.len(), 2);
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn one_failing_interaction_does_not_stop_the_rest_and_is_reported() {
        let rule = make_rule(
            "mixed",
            Activity::ChatReceived,
            vec![],
            vec![
                Interaction::PlaySound { sound_id: "snd-1".into() }, // device missing in this rig
                Interaction::UpdateCounter { counter: "after".into(), action: CounterAction::Add { amount: 1, per: None } },
            ],
        );
        let r = rig_with(vec![rule], FakePlayer { fail: true, ..Default::default() }, ExecLimits::default(), None);
        r.events.submit(chat("x")).await;
        let runs = finished(&r, 1).await;
        assert_eq!(runs[0].status, ExecStatus::Failed);
        assert!(runs[0].message.as_deref().unwrap().contains("No audio output device"));
        assert_eq!(r.engine.snapshot(10).counters.get("after"), Some(&1), "later interactions still ran");
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn overlay_actions_render_templates_and_report_missing_overlays_clearly() {
        let alert = make_rule(
            "alert",
            Activity::GiftReceived,
            vec![],
            vec![
                Interaction::ShowAlert { title: "{nickname}".into(), text: "sent {count} {gift}".into() },
                Interaction::SendWebsocket { text: "gift:{gift}:{count}".into() },
            ],
        );
        let r = rig(vec![alert]);
        r.events.submit(gift("amy", "Rose", 4, None)).await;
        let runs = finished(&r, 1).await;
        assert_eq!(runs[0].status, ExecStatus::Succeeded, "{runs:?}");
        assert_eq!(r.overlay.alerts.lock().unwrap().clone(), vec![("amy".to_string(), "sent 4 Rose".to_string())]);
        assert_eq!(r.overlay.messages.lock().unwrap().clone(), vec!["gift:Rose:4".to_string()]);

        // Server running but nothing connected: a note, not a failure.
        *r.overlay.connected.lock().unwrap() = Some(0);
        r.events.submit(gift("amy", "Rose", 1, None)).await;
        let runs = finished(&r, 2).await;
        let newest = &runs[0];
        assert_eq!(newest.status, ExecStatus::Succeeded);
        assert!(newest.message.as_deref().unwrap().contains("No alerts overlay is connected"));

        // Server not running: a failure with the reason.
        *r.overlay.connected.lock().unwrap() = None;
        r.events.submit(gift("amy", "Rose", 1, None)).await;
        let runs = finished(&r, 3).await;
        assert_eq!(runs[0].status, ExecStatus::Failed);
        assert!(runs[0].message.as_deref().unwrap().contains("overlay server is not running"));
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn unknown_sound_and_missing_speech_engine_are_clear_failures() {
        let ghost = make_rule("ghost", Activity::ManualTrigger, vec![], vec![Interaction::PlaySound { sound_id: "snd-gone".into() }]);
        let talk = make_rule("talk", Activity::ManualTrigger, vec![], vec![Interaction::Speak { text: "hi".into() }]);
        let r = rig_with(vec![ghost, talk], FakePlayer::default(), ExecLimits::default(), Some(Arc::new(NoProvider)));
        r.engine.run_rule("ghost").unwrap();
        r.engine.run_rule("talk").unwrap();
        let runs = finished(&r, 2).await;
        let message = |name: &str| runs.iter().find(|e| e.rule_name == name).unwrap().message.clone().unwrap();
        assert!(message("ghost").contains("no longer in the soundboard"));
        assert!(message("talk").contains("No speech engine"));
        assert!(runs.iter().all(|e| e.status == ExecStatus::Failed));
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn too_many_concurrent_runs_are_skipped_not_queued_forever() {
        let slow = make_rule("slow", Activity::ChatReceived, vec![], vec![Interaction::Delay { ms: 300 }]);
        let limits = ExecLimits { max_concurrent: 2, log_capacity: 200 };
        let r = rig_with(vec![slow], FakePlayer::default(), limits, None);
        for _ in 0..6 {
            r.events.submit(chat("x")).await;
        }
        let runs = finished(&r, 6).await;
        let skipped = runs.iter().filter(|e| e.status == ExecStatus::Skipped).count();
        let ok = runs.iter().filter(|e| e.status == ExecStatus::Succeeded).count();
        assert_eq!((ok, skipped), (2, 4), "{runs:?}");
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn the_log_is_bounded_and_newest_first() {
        let rule = make_rule("fast", Activity::ChatReceived, vec![], vec![Interaction::UpdateCounter { counter: "n".into(), action: CounterAction::Add { amount: 1, per: None } }]);
        let limits = ExecLimits { max_concurrent: 16, log_capacity: 5 };
        let r = rig_with(vec![rule], FakePlayer::default(), limits, None);
        for _ in 0..12 {
            r.events.submit(chat("x")).await;
        }
        until("all counted", || r.engine.snapshot(1).counters.get("n") == Some(&12)).await;
        let snap = r.engine.snapshot(100);
        assert_eq!(snap.executions.len(), 5);
        assert!(snap.executions[0].id > snap.executions[4].id);
        assert_eq!(r.engine.snapshot(2).executions.len(), 2);
        r.engine.shutdown().await;
        r.events.shutdown().await;
    }

    #[tokio::test]
    async fn rules_can_be_replaced_while_running_and_shutdown_stops_delays() {
        let r = rig(vec![]);
        r.events.submit(chat("nothing yet")).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(r.engine.snapshot(10).executions.is_empty());

        r.engine.set_rules(vec![make_rule("long", Activity::ChatReceived, vec![], vec![Interaction::Delay { ms: 60_000 }])]);
        r.events.submit(chat("start")).await;
        until("running", || r.engine.snapshot(1).executions.first().is_some_and(|e| e.status == ExecStatus::Running)).await;
        r.engine.shutdown().await;
        let runs = finished(&r, 1).await;
        assert_eq!(runs[0].status, ExecStatus::Skipped);
        assert!(runs[0].message.as_deref().unwrap().contains("closing"));
        r.events.shutdown().await;
    }
}
