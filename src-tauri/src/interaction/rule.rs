//! Rule model: what triggers a rule, which conditions must hold, and what it does.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::core::event::{EventKind, LiveEvent};
use crate::core::text::clean_text;

pub const MAX_RULES: usize = 200;
const MAX_CONDITIONS: usize = 10;
const MAX_INTERACTIONS: usize = 20;
const MAX_VALUE_CHARS: usize = 100;
const MAX_KEYWORDS: usize = 20;
const MAX_KEYWORD_CHARS: usize = 50;
const MAX_TEMPLATE_CHARS: usize = 300;
const MAX_COUNTER_NAME_CHARS: usize = 40;
const MAX_DELAY_MS: u32 = 60_000;
const MAX_TOTAL_DELAY_MS: u32 = 120_000;
const MAX_COOLDOWN_MS: u32 = 3_600_000;
const MAX_COUNTER_AMOUNT: i64 = 1_000_000_000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct RuleError(pub String);

fn err<T>(message: impl Into<String>) -> Result<T, RuleError> {
    Err(RuleError(message.into()))
}

// ---------------------------------------------------------------------------------------------
// Activity
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    ChatReceived,
    GiftReceived,
    FollowReceived,
    LikeReceived,
    ShareReceived,
    UserJoined,
    /// Never triggered by events; run on demand from the dashboard.
    ManualTrigger,
}

impl Activity {
    pub fn matches(self, kind: &EventKind) -> bool {
        matches!(
            (self, kind),
            (Self::ChatReceived, EventKind::Chat(_))
                | (Self::GiftReceived, EventKind::Gift(_))
                | (Self::FollowReceived, EventKind::Follow)
                | (Self::LikeReceived, EventKind::Like(_))
                | (Self::ShareReceived, EventKind::Share)
                | (Self::UserJoined, EventKind::Join)
        )
    }
}

// ---------------------------------------------------------------------------------------------
// Conditions
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NumberMode {
    AtLeast,
    Exactly,
}

impl NumberMode {
    fn test(self, actual: u32, wanted: u32) -> bool {
        match self {
            Self::AtLeast => actual >= wanted,
            Self::Exactly => actual == wanted,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeywordMode {
    Any,
    All,
}

/// All conditions of a rule must hold (AND).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Condition {
    /// The sender's username equals this (case-insensitive, `@` ignored).
    Username { value: String },
    GiftId { value: u64 },
    /// The gift name equals this (case-insensitive).
    GiftName { value: String },
    GiftCount { mode: NumberMode, value: u32 },
    LikeCount { mode: NumberMode, value: u32 },
    /// At least this many diamonds. Only true if the source reported a value.
    DiamondValue { min: u64 },
    /// The message contains this text (case-insensitive).
    MessageContains { value: String },
    /// The message contains whole-word keywords or phrases.
    Keywords { values: Vec<String>, mode: KeywordMode },
    MessageExact {
        value: String,
        #[serde(default)]
        case_sensitive: bool,
    },
}

impl Condition {
    fn label(&self) -> &'static str {
        match self {
            Self::Username { .. } => "Username",
            Self::GiftId { .. } => "Gift ID",
            Self::GiftName { .. } => "Gift name",
            Self::GiftCount { .. } => "Gift count",
            Self::LikeCount { .. } => "Like count",
            Self::DiamondValue { .. } => "Diamond value",
            Self::MessageContains { .. } => "Message contains",
            Self::Keywords { .. } => "Keywords",
            Self::MessageExact { .. } => "Exact message",
        }
    }

    /// The activity this condition can be used with (`None` = any event activity).
    fn requires(&self) -> Option<Activity> {
        match self {
            Self::Username { .. } => None,
            Self::GiftId { .. } | Self::GiftName { .. } | Self::GiftCount { .. } | Self::DiamondValue { .. } => {
                Some(Activity::GiftReceived)
            }
            Self::LikeCount { .. } => Some(Activity::LikeReceived),
            Self::MessageContains { .. } | Self::Keywords { .. } | Self::MessageExact { .. } => {
                Some(Activity::ChatReceived)
            }
        }
    }

    pub fn matches(&self, event: &LiveEvent) -> bool {
        match (self, &event.kind) {
            (Self::Username { value }, _) => {
                event.user.as_ref().is_some_and(|u| u.username.eq_ignore_ascii_case(value))
            }
            (Self::GiftId { value }, EventKind::Gift(g)) => g.gift_id == Some(*value),
            (Self::GiftName { value }, EventKind::Gift(g)) => g.gift_name.to_lowercase() == value.to_lowercase(),
            (Self::GiftCount { mode, value }, EventKind::Gift(g)) => mode.test(g.count, *value),
            (Self::LikeCount { mode, value }, EventKind::Like(l)) => mode.test(l.count, *value),
            (Self::DiamondValue { min }, EventKind::Gift(g)) => g.diamond_value.is_some_and(|v| v >= *min),
            (Self::MessageContains { value }, EventKind::Chat(c)) => {
                c.message.to_lowercase().contains(&value.to_lowercase())
            }
            (Self::Keywords { values, mode }, EventKind::Chat(c)) => {
                let haystack = word_frame(&c.message);
                let has = |k: &String| haystack.contains(&word_frame(k));
                match mode {
                    KeywordMode::Any => values.iter().any(has),
                    KeywordMode::All => !values.is_empty() && values.iter().all(has),
                }
            }
            (Self::MessageExact { value, case_sensitive }, EventKind::Chat(c)) => {
                if *case_sensitive {
                    c.message.trim() == value
                } else {
                    c.message.trim().to_lowercase() == value.to_lowercase()
                }
            }
            _ => false,
        }
    }
}

/// " word word " with letters/digits only, so keyword matches respect word boundaries.
fn word_frame(text: &str) -> String {
    let words: Vec<String> = text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    format!(" {} ", words.join(" "))
}

// ---------------------------------------------------------------------------------------------
// Interactions
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CounterUnit {
    GiftCount,
    LikeCount,
    DiamondValue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum CounterAction {
    /// Adds `amount`, multiplied by the event's value if `per` is set (0 if the event has none).
    Add {
        amount: i64,
        #[serde(default)]
        per: Option<CounterUnit>,
    },
    Set { value: i64 },
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Interaction {
    PlaySound { sound_id: String },
    /// `text` may use `{username}`, `{nickname}`, `{message}`, `{gift}` and `{count}`.
    Speak { text: String },
    /// Shows an alert on the alerts overlay. Both texts accept the same placeholders as `Speak`.
    ShowAlert { title: String, text: String },
    /// Sends a text message to custom overlays connected to `/ws/custom`.
    SendWebsocket { text: String },
    UpdateCounter { counter: String, action: CounterAction },
    Delay { ms: u32 },
}

// ---------------------------------------------------------------------------------------------
// Rule
// ---------------------------------------------------------------------------------------------

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub activity: Activity,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    pub interactions: Vec<Interaction>,
    /// Minimum time between two automatic runs of this rule (0 = none).
    #[serde(default)]
    pub cooldown_ms: u32,
}

pub fn new_rule_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("rule-{ms:x}-{:x}", SEQ.fetch_add(1, Ordering::Relaxed))
}

fn clean_required(value: &str, max: usize, what: &str) -> Result<String, RuleError> {
    let cleaned = clean_text(value, max);
    if cleaned.is_empty() {
        return err(format!("{what} cannot be empty."));
    }
    Ok(cleaned)
}

impl Rule {
    /// Cleans every text field in place and checks the whole rule. `sound_exists` tells whether a
    /// sound id is in the library.
    pub fn validate(&mut self, sound_exists: &dyn Fn(&str) -> bool) -> Result<(), RuleError> {
        if self.id.trim().is_empty() {
            self.id = new_rule_id();
        } else {
            self.id = clean_text(&self.id, 64);
        }
        self.name = clean_required(&self.name, 80, "The rule name")?;
        self.cooldown_ms = self.cooldown_ms.min(MAX_COOLDOWN_MS);

        if self.activity == Activity::ManualTrigger && !self.conditions.is_empty() {
            return err("A manual rule runs on demand, so it cannot have conditions.");
        }
        if self.conditions.len() > MAX_CONDITIONS {
            return err(format!("A rule can have at most {MAX_CONDITIONS} conditions."));
        }
        for condition in &mut self.conditions {
            if let Some(required) = condition.requires() {
                if required != self.activity {
                    return err(format!("The condition \"{}\" does not apply to this activity.", condition.label()));
                }
            }
            clean_condition(condition)?;
        }

        if self.interactions.is_empty() {
            return err("Add at least one interaction.");
        }
        if self.interactions.len() > MAX_INTERACTIONS {
            return err(format!("A rule can have at most {MAX_INTERACTIONS} interactions."));
        }
        let mut total_delay: u32 = 0;
        for interaction in &mut self.interactions {
            match interaction {
                Interaction::PlaySound { sound_id } => {
                    *sound_id = clean_text(sound_id, 64);
                    if sound_id.is_empty() {
                        return err("Choose a sound.");
                    }
                    if !sound_exists(sound_id) {
                        return err("The chosen sound is no longer in the soundboard.");
                    }
                }
                Interaction::Speak { text } => *text = clean_required(text, MAX_TEMPLATE_CHARS, "The text to speak")?,
                Interaction::ShowAlert { title, text } => {
                    *title = clean_text(title, 80);
                    *text = clean_required(text, 160, "The alert text")?;
                }
                Interaction::SendWebsocket { text } => {
                    *text = clean_required(text, MAX_TEMPLATE_CHARS, "The WebSocket message")?
                }
                Interaction::UpdateCounter { counter, action } => {
                    *counter = clean_required(counter, MAX_COUNTER_NAME_CHARS, "The counter name")?;
                    match action {
                        CounterAction::Add { amount, .. } => {
                            *amount = (*amount).clamp(-MAX_COUNTER_AMOUNT, MAX_COUNTER_AMOUNT)
                        }
                        CounterAction::Set { value } => *value = (*value).clamp(-MAX_COUNTER_AMOUNT, MAX_COUNTER_AMOUNT),
                        CounterAction::Reset => {}
                    }
                }
                Interaction::Delay { ms } => {
                    if *ms > MAX_DELAY_MS {
                        return err(format!("A delay can be at most {} seconds.", MAX_DELAY_MS / 1000));
                    }
                    total_delay = total_delay.saturating_add(*ms);
                }
            }
        }
        if total_delay > MAX_TOTAL_DELAY_MS {
            return err(format!("The delays in one rule can add up to at most {} seconds.", MAX_TOTAL_DELAY_MS / 1000));
        }
        Ok(())
    }

    /// True if an event should trigger this rule (ignores `enabled` and the cooldown).
    pub fn matches(&self, event: &LiveEvent) -> bool {
        self.activity.matches(&event.kind) && self.conditions.iter().all(|c| c.matches(event))
    }
}

fn clean_condition(condition: &mut Condition) -> Result<(), RuleError> {
    match condition {
        Condition::Username { value } => {
            *value = clean_required(value.trim().trim_start_matches('@'), MAX_VALUE_CHARS, "The username")?
        }
        Condition::GiftName { value } => *value = clean_required(value, MAX_VALUE_CHARS, "The gift name")?,
        Condition::MessageContains { value } => *value = clean_required(value, MAX_VALUE_CHARS, "The text")?,
        Condition::MessageExact { value, .. } => *value = clean_required(value, MAX_VALUE_CHARS, "The exact message")?,
        Condition::Keywords { values, .. } => {
            if values.len() > MAX_KEYWORDS {
                return err(format!("Use at most {MAX_KEYWORDS} keywords."));
            }
            let cleaned: Vec<String> = values
                .iter()
                .map(|k| clean_text(k, MAX_KEYWORD_CHARS))
                .filter(|k| !word_frame(k).trim().is_empty())
                .collect();
            if cleaned.is_empty() {
                return err("Add at least one keyword.");
            }
            *values = cleaned;
        }
        Condition::GiftCount { value, .. } | Condition::LikeCount { value, .. } if *value == 0 => {
            return err("The count must be at least 1.")
        }
        _ => {}
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Execution context and text templates
// ---------------------------------------------------------------------------------------------

/// The facts about an event that interactions may use. Values are already sanitised.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecContext {
    pub event_id: Option<String>,
    pub username: String,
    pub nickname: String,
    pub message: String,
    pub gift: String,
    pub gift_count: u32,
    pub like_count: u32,
    pub diamonds: Option<u64>,
}

impl ExecContext {
    pub fn from_event(event: &LiveEvent) -> Self {
        let mut ctx = Self { event_id: Some(event.id.clone()), ..Self::default() };
        if let Some(user) = &event.user {
            ctx.username = user.username.clone();
            ctx.nickname = user.nickname.clone().unwrap_or_else(|| user.username.clone());
        }
        match &event.kind {
            EventKind::Chat(c) => ctx.message = c.message.clone(),
            EventKind::Gift(g) => {
                ctx.gift = g.gift_name.clone();
                ctx.gift_count = g.count;
                ctx.diamonds = g.diamond_value;
            }
            EventKind::Like(l) => ctx.like_count = l.count,
            _ => {}
        }
        ctx
    }

    /// Stand-in values for running a rule on demand.
    pub fn sample() -> Self {
        Self {
            event_id: None,
            username: "test_user".into(),
            nickname: "Test User".into(),
            message: "Hello from a test run".into(),
            gift: "Rose".into(),
            gift_count: 1,
            like_count: 1,
            diamonds: Some(1),
        }
    }

    fn count(&self) -> u32 {
        if self.gift_count > 0 {
            self.gift_count
        } else {
            self.like_count
        }
    }

    pub fn unit_value(&self, unit: CounterUnit) -> i64 {
        match unit {
            CounterUnit::GiftCount => i64::from(self.gift_count),
            CounterUnit::LikeCount => i64::from(self.like_count),
            CounterUnit::DiamondValue => self.diamonds.map_or(0, |d| i64::try_from(d).unwrap_or(i64::MAX)),
        }
    }
}

/// Replaces `{username}`, `{nickname}`, `{message}`, `{gift}` and `{count}` in one pass.
/// Unknown placeholders are left as written, and inserted values are never re-scanned.
pub fn render_template(template: &str, ctx: &ExecContext) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) if end <= 10 && !after[..end].contains('{') => {
                let value = match &after[..end] {
                    "username" => Some(ctx.username.clone()),
                    "nickname" => Some(ctx.nickname.clone()),
                    "message" => Some(ctx.message.clone()),
                    "gift" => Some(ctx.gift.clone()),
                    "count" => Some(ctx.count().to_string()),
                    _ => None,
                };
                match value {
                    Some(v) => out.push_str(&v),
                    None => out.push_str(&rest[start..start + end + 2]),
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::{
        ChatPayload, EventLimits, EventSource, EventUser, GiftPayload, LikePayload,
    };

    fn event(user: &str, kind: EventKind) -> LiveEvent {
        LiveEvent::new(EventSource::Simulator, Some(EventUser::new(user)), kind, &EventLimits::default()).unwrap()
    }

    fn chat(user: &str, msg: &str) -> LiveEvent {
        event(user, EventKind::Chat(ChatPayload { message: msg.into() }))
    }

    fn gift(name: &str, id: Option<u64>, count: u32, diamonds: Option<u64>) -> LiveEvent {
        event(
            "amy",
            EventKind::Gift(GiftPayload { gift_id: id, gift_name: name.into(), count, diamond_value: diamonds }),
        )
    }

    fn rule(activity: Activity, conditions: Vec<Condition>) -> Rule {
        Rule {
            id: String::new(),
            name: "r".into(),
            enabled: true,
            activity,
            conditions,
            interactions: vec![Interaction::Delay { ms: 0 }],
            cooldown_ms: 0,
        }
    }

    #[test]
    fn activity_must_match_the_event_kind() {
        let follow = event("a", EventKind::Follow);
        assert!(rule(Activity::FollowReceived, vec![]).matches(&follow));
        assert!(!rule(Activity::ShareReceived, vec![]).matches(&follow));
        assert!(!rule(Activity::ManualTrigger, vec![]).matches(&follow));
    }

    #[test]
    fn username_gift_and_count_conditions() {
        let r = rule(
            Activity::GiftReceived,
            vec![
                Condition::Username { value: "AMY".into() },
                Condition::GiftName { value: "rose".into() },
                Condition::GiftId { value: 5655 },
                Condition::GiftCount { mode: NumberMode::AtLeast, value: 3 },
                Condition::DiamondValue { min: 5 },
            ],
        );
        assert!(r.matches(&gift("Rose", Some(5655), 3, Some(5))));
        assert!(!r.matches(&gift("Rose", Some(5655), 2, Some(5)), ), "count too low");
        assert!(!r.matches(&gift("Rose", Some(1), 3, Some(5))), "wrong id");
        assert!(!r.matches(&gift("Rose", Some(5655), 3, None)), "unknown diamond value never satisfies a minimum");
        let exact = rule(Activity::GiftReceived, vec![Condition::GiftCount { mode: NumberMode::Exactly, value: 2 }]);
        assert!(exact.matches(&gift("x", None, 2, None)));
        assert!(!exact.matches(&gift("x", None, 3, None)));
    }

    #[test]
    fn like_count_condition() {
        let r = rule(Activity::LikeReceived, vec![Condition::LikeCount { mode: NumberMode::AtLeast, value: 10 }]);
        let like = |n| event("a", EventKind::Like(LikePayload { count: n, total_likes: None }));
        assert!(r.matches(&like(10)));
        assert!(!r.matches(&like(9)));
    }

    #[test]
    fn message_conditions() {
        let contains = rule(Activity::ChatReceived, vec![Condition::MessageContains { value: "HeLLo".into() }]);
        assert!(contains.matches(&chat("a", "oh hello there")));
        assert!(!contains.matches(&chat("a", "bye")));

        let exact = rule(Activity::ChatReceived, vec![Condition::MessageExact { value: "!Play".into(), case_sensitive: false }]);
        assert!(exact.matches(&chat("a", "  !play ")));
        assert!(!exact.matches(&chat("a", "!play now")));
        let strict = rule(Activity::ChatReceived, vec![Condition::MessageExact { value: "!Play".into(), case_sensitive: true }]);
        assert!(!strict.matches(&chat("a", "!play")));
        assert!(strict.matches(&chat("a", "!Play")));
    }

    #[test]
    fn keywords_respect_word_boundaries_and_modes() {
        let any = rule(
            Activity::ChatReceived,
            vec![Condition::Keywords { values: vec!["cat".into(), "good boy".into()], mode: KeywordMode::Any }],
        );
        assert!(any.matches(&chat("a", "I love my CAT!")));
        assert!(any.matches(&chat("a", "such a good, boy")));
        assert!(!any.matches(&chat("a", "category concatenate")), "'cat' inside other words must not match");

        let all = rule(
            Activity::ChatReceived,
            vec![Condition::Keywords { values: vec!["red".into(), "blue".into()], mode: KeywordMode::All }],
        );
        assert!(all.matches(&chat("a", "blue and red")));
        assert!(!all.matches(&chat("a", "only red")));
    }

    #[test]
    fn validation_cleans_and_rejects() {
        let none = |_: &str| false;
        let some = |id: &str| id == "snd-1";

        let mut ok = rule(Activity::ChatReceived, vec![Condition::Username { value: " @Amy ".into() }]);
        ok.name = "  My\nrule ".into();
        ok.interactions = vec![Interaction::PlaySound { sound_id: "snd-1".into() }];
        ok.validate(&some).unwrap();
        assert!(ok.id.starts_with("rule-"));
        assert_eq!(ok.name, "My rule");
        assert_eq!(ok.conditions, vec![Condition::Username { value: "Amy".into() }]);

        let mut missing_sound = ok.clone();
        assert!(missing_sound.validate(&none).unwrap_err().0.contains("sound"));

        let mut wrong_activity = rule(Activity::FollowReceived, vec![Condition::GiftName { value: "Rose".into() }]);
        assert!(wrong_activity.validate(&some).unwrap_err().0.contains("does not apply"));

        let mut manual = rule(Activity::ManualTrigger, vec![Condition::Username { value: "a".into() }]);
        assert!(manual.validate(&some).is_err());

        let mut empty = rule(Activity::ChatReceived, vec![]);
        empty.interactions.clear();
        assert!(empty.validate(&some).is_err());

        let mut no_name = rule(Activity::ChatReceived, vec![]);
        no_name.name = "  ".into();
        assert!(no_name.validate(&some).is_err());

        let mut long_delay = rule(Activity::ChatReceived, vec![]);
        long_delay.interactions = vec![Interaction::Delay { ms: 60_001 }];
        assert!(long_delay.validate(&some).is_err());
        let mut total_delay = rule(Activity::ChatReceived, vec![]);
        total_delay.interactions = vec![Interaction::Delay { ms: 60_000 }, Interaction::Delay { ms: 60_000 }, Interaction::Delay { ms: 1 }];
        assert!(total_delay.validate(&some).unwrap_err().0.contains("add up"));

        let mut zero_count = rule(Activity::GiftReceived, vec![Condition::GiftCount { mode: NumberMode::AtLeast, value: 0 }]);
        assert!(zero_count.validate(&some).is_err());
        let mut no_keywords = rule(Activity::ChatReceived, vec![Condition::Keywords { values: vec!["  ".into(), "!!".into()], mode: KeywordMode::Any }]);
        assert!(no_keywords.validate(&some).is_err());
    }

    #[test]
    fn overlay_actions_are_validated_and_round_trip() {
        let none = |_: &str| false;
        let mut ok = rule(Activity::FollowReceived, vec![]);
        ok.interactions = vec![
            Interaction::ShowAlert { title: " {username}\n".into(), text: "followed!".into() },
            Interaction::SendWebsocket { text: "ping".into() },
        ];
        ok.validate(&none).unwrap();
        assert_eq!(ok.interactions[0], Interaction::ShowAlert { title: "{username}".into(), text: "followed!".into() });
        let json = serde_json::to_string(&ok).unwrap();
        assert!(json.contains(r#""type":"show_alert""#) && json.contains(r#""type":"send_websocket""#));
        assert_eq!(serde_json::from_str::<Rule>(&json).unwrap(), ok);

        let mut no_text = rule(Activity::FollowReceived, vec![]);
        no_text.interactions = vec![Interaction::ShowAlert { title: "x".into(), text: "  ".into() }];
        assert!(no_text.validate(&none).is_err());
        let mut no_message = rule(Activity::FollowReceived, vec![]);
        no_message.interactions = vec![Interaction::SendWebsocket { text: "".into() }];
        assert!(no_message.validate(&none).is_err());
    }

    #[test]
    fn rules_round_trip_through_json_and_defaults_apply() {
        let json = r#"{"name":"Gifts","activity":"gift_received",
            "conditions":[{"type":"gift_count","mode":"at_least","value":5}],
            "interactions":[{"type":"update_counter","counter":"gifts","action":{"op":"add","amount":1,"per":"gift_count"}},
                            {"type":"speak","text":"Thanks {username}"}]}"#;
        let rule: Rule = serde_json::from_str(json).unwrap();
        assert!(rule.enabled);
        assert_eq!(rule.cooldown_ms, 0);
        assert_eq!(rule.id, "");
        let back: Rule = serde_json::from_str(&serde_json::to_string(&rule).unwrap()).unwrap();
        assert_eq!(back, rule);
        assert!(serde_json::from_str::<Rule>(r#"{"name":"x","activity":"explode","interactions":[]}"#).is_err());
    }

    #[test]
    fn templates_fill_known_placeholders_once() {
        let mut ctx = ExecContext::sample();
        ctx.message = "{username} injected".into();
        assert_eq!(
            render_template("{nickname} sent {count} {gift}: {message} {unknown} {", &ctx),
            "Test User sent 1 Rose: {username} injected {unknown} {"
        );
        ctx.gift_count = 0;
        ctx.like_count = 7;
        assert_eq!(render_template("{count} likes", &ctx), "7 likes");
        assert_eq!(render_template("no placeholders", &ctx), "no placeholders");
        assert_eq!(render_template("{{username}}", &ctx), "{test_user}");
    }

    #[test]
    fn context_from_events() {
        let g = ExecContext::from_event(&gift("Rose", Some(1), 3, Some(9)));
        assert_eq!((g.username.as_str(), g.gift.as_str(), g.gift_count, g.diamonds), ("amy", "Rose", 3, Some(9)));
        assert_eq!(g.unit_value(CounterUnit::GiftCount), 3);
        assert_eq!(g.unit_value(CounterUnit::DiamondValue), 9);
        assert_eq!(g.unit_value(CounterUnit::LikeCount), 0);
        let c = ExecContext::from_event(&chat("bob", "hi"));
        assert_eq!((c.message.as_str(), c.unit_value(CounterUnit::DiamondValue)), ("hi", 0));
    }
}
