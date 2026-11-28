//! The single normalised event model. Every source (TikTok connector, simulator, manual
//! triggers) must produce `LiveEvent` through [`LiveEvent::new`], which validates and
//! sanitises input so downstream modules can trust the data.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::text::{clean_text, sanitize_https_url};

pub const MAX_USERNAME_CHARS: usize = 64;
pub const MAX_NICKNAME_CHARS: usize = 64;
pub const MAX_USER_ID_CHARS: usize = 64;
pub const MAX_GIFT_NAME_CHARS: usize = 64;
pub const MAX_URL_CHARS: usize = 512;
pub const MAX_DEDUP_KEY_CHARS: usize = 128;
pub const MAX_COUNT: u32 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EventSource {
    #[serde(rename = "tiktok")]
    TikTok,
    #[serde(rename = "simulator")]
    Simulator,
    #[serde(rename = "manual")]
    Manual,
}

/// Used by the engine (Phase 2) to decide what to drop first under backpressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Low,
    Normal,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventUser {
    pub username: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

impl EventUser {
    pub fn new(username: impl Into<String>) -> Self {
        Self { username: username.into(), nickname: None, user_id: None, avatar_url: None }
    }

    fn sanitized(self) -> Result<Self, EventError> {
        let username = clean_text(&self.username, MAX_USERNAME_CHARS);
        if username.is_empty() {
            return Err(EventError::EmptyUsername);
        }
        let non_empty = |s: String| (!s.is_empty()).then_some(s);
        Ok(Self {
            username,
            nickname: self.nickname.and_then(|n| non_empty(clean_text(&n, MAX_NICKNAME_CHARS))),
            user_id: self.user_id.and_then(|n| non_empty(clean_text(&n, MAX_USER_ID_CHARS))),
            avatar_url: self.avatar_url.and_then(|u| sanitize_https_url(&u, MAX_URL_CHARS)),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatPayload {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiftPayload {
    /// Connector-provided gift identifier, when the source exposes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gift_id: Option<u64>,
    pub gift_name: String,
    pub count: u32,
    /// Value in diamonds, only if the source provides it. Never estimated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diamond_value: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LikePayload {
    pub count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_likes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomState {
    Live,
    Ended,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomStatusPayload {
    pub state: RoomState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_count: Option<u64>,
}

/// Event-specific data. Serialised as `{ "type": "...", "payload": { ... } }`.
///
/// Member/subscription events are deliberately absent: which of them a connector can really
/// deliver is decided in Phase 3, and nothing is modelled before it is confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum EventKind {
    Chat(ChatPayload),
    Gift(GiftPayload),
    Follow,
    Like(LikePayload),
    Share,
    Join,
    RoomStatus(RoomStatusPayload),
}

impl EventKind {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Chat(_) => "chat",
            Self::Gift(_) => "gift",
            Self::Follow => "follow",
            Self::Like(_) => "like",
            Self::Share => "share",
            Self::Join => "join",
            Self::RoomStatus(_) => "room_status",
        }
    }

    pub fn priority(&self) -> Priority {
        match self {
            Self::Gift(_) | Self::RoomStatus(_) => Priority::High,
            Self::Chat(_) | Self::Follow | Self::Share => Priority::Normal,
            Self::Like(_) | Self::Join => Priority::Low,
        }
    }

    fn sanitized(self, limits: &EventLimits) -> Result<Self, EventError> {
        Ok(match self {
            Self::Chat(p) => {
                let message = clean_text(&p.message, limits.max_message_chars);
                if message.is_empty() {
                    return Err(EventError::EmptyMessage);
                }
                Self::Chat(ChatPayload { message })
            }
            Self::Gift(p) => {
                let gift_name = clean_text(&p.gift_name, MAX_GIFT_NAME_CHARS);
                if gift_name.is_empty() {
                    return Err(EventError::EmptyGiftName);
                }
                if p.count == 0 {
                    return Err(EventError::InvalidCount);
                }
                Self::Gift(GiftPayload { count: p.count.min(MAX_COUNT), gift_name, ..p })
            }
            Self::Like(p) => {
                if p.count == 0 {
                    return Err(EventError::InvalidCount);
                }
                Self::Like(LikePayload { count: p.count.min(MAX_COUNT), ..p })
            }
            other => other,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventLimits {
    pub max_message_chars: usize,
}

impl Default for EventLimits {
    fn default() -> Self {
        Self { max_message_chars: 300 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EventError {
    #[error("event requires a user")]
    MissingUser,
    #[error("username is empty")]
    EmptyUsername,
    #[error("chat message is empty")]
    EmptyMessage,
    #[error("gift name is empty")]
    EmptyGiftName,
    #[error("count must be at least 1")]
    InvalidCount,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveEvent {
    /// Unique within a session.
    pub id: String,
    pub timestamp_ms: u64,
    pub source: EventSource,
    /// Present for every kind except `room_status`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<EventUser>,
    pub kind: EventKind,
    /// Source-provided message id used for duplicate prevention, when one exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_key: Option<String>,
}

impl LiveEvent {
    pub fn new(
        source: EventSource,
        user: Option<EventUser>,
        kind: EventKind,
        limits: &EventLimits,
    ) -> Result<Self, EventError> {
        let kind = kind.sanitized(limits)?;
        let user = match (&kind, user) {
            (EventKind::RoomStatus(_), user) => user.map(EventUser::sanitized).transpose()?,
            (_, Some(user)) => Some(user.sanitized()?),
            (_, None) => return Err(EventError::MissingUser),
        };
        Ok(Self { id: next_id(), timestamp_ms: now_ms(), source, user, kind, dedup_key: None })
    }

    /// Overrides the receive time with the time reported by the source.
    pub fn with_timestamp_ms(mut self, timestamp_ms: u64) -> Self {
        self.timestamp_ms = timestamp_ms;
        self
    }

    pub fn with_dedup_key(mut self, key: &str) -> Self {
        let key = clean_text(key, MAX_DEDUP_KEY_CHARS);
        self.dedup_key = (!key.is_empty()).then_some(key);
        self
    }

    pub fn priority(&self) -> Priority {
        self.kind.priority()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn next_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    format!("evt-{:x}-{:x}", now_ms(), SEQ.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn limits() -> EventLimits {
        EventLimits::default()
    }

    fn chat(msg: &str) -> EventKind {
        EventKind::Chat(ChatPayload { message: msg.into() })
    }

    #[test]
    fn chat_is_sanitised_and_truncated() {
        let ev = LiveEvent::new(
            EventSource::Simulator,
            Some(EventUser::new("  viewer\u{202E}1 ")),
            chat(&format!("hello\nworld{}", "x".repeat(500))),
            &limits(),
        )
        .unwrap();
        assert_eq!(ev.user.as_ref().unwrap().username, "viewer1");
        let EventKind::Chat(p) = &ev.kind else { panic!("not chat") };
        assert!(p.message.starts_with("hello world"));
        assert_eq!(p.message.chars().count(), 300);
    }

    #[test]
    fn user_is_required_except_for_room_status() {
        let room = EventKind::RoomStatus(RoomStatusPayload { state: RoomState::Ended, viewer_count: None });
        assert!(LiveEvent::new(EventSource::TikTok, None, room, &limits()).is_ok());
        assert_eq!(
            LiveEvent::new(EventSource::TikTok, None, chat("hi"), &limits()).unwrap_err(),
            EventError::MissingUser
        );
        assert_eq!(
            LiveEvent::new(EventSource::TikTok, Some(EventUser::new("  ")), EventKind::Follow, &limits())
                .unwrap_err(),
            EventError::EmptyUsername
        );
    }

    #[test]
    fn invalid_payloads_are_rejected_and_counts_clamped() {
        let u = || Some(EventUser::new("a"));
        assert_eq!(
            LiveEvent::new(EventSource::Simulator, u(), chat(" \n "), &limits()).unwrap_err(),
            EventError::EmptyMessage
        );
        let gift = |name: &str, count: u32| {
            EventKind::Gift(GiftPayload { gift_id: None, gift_name: name.into(), count, diamond_value: None })
        };
        assert_eq!(
            LiveEvent::new(EventSource::Simulator, u(), gift("Rose", 0), &limits()).unwrap_err(),
            EventError::InvalidCount
        );
        assert_eq!(
            LiveEvent::new(EventSource::Simulator, u(), gift("", 1), &limits()).unwrap_err(),
            EventError::EmptyGiftName
        );
        let ev = LiveEvent::new(EventSource::Simulator, u(), gift("Rose", u32::MAX), &limits()).unwrap();
        let EventKind::Gift(p) = ev.kind else { panic!("not gift") };
        assert_eq!(p.count, MAX_COUNT);
    }

    #[test]
    fn avatar_url_must_be_https() {
        let mut user = EventUser::new("a");
        user.avatar_url = Some("javascript:alert(1)".into());
        let ev = LiveEvent::new(EventSource::Simulator, Some(user), EventKind::Join, &limits()).unwrap();
        assert!(ev.user.unwrap().avatar_url.is_none());
    }

    #[test]
    fn ids_are_unique() {
        let ids: std::collections::HashSet<_> = (0..1000)
            .map(|_| {
                LiveEvent::new(EventSource::Simulator, Some(EventUser::new("a")), EventKind::Share, &limits())
                    .unwrap()
                    .id
            })
            .collect();
        assert_eq!(ids.len(), 1000);
    }

    #[test]
    fn json_shape_matches_frontend_types() {
        let mut ev = LiveEvent::new(
            EventSource::TikTok,
            Some(EventUser::new("amy")),
            EventKind::Gift(GiftPayload { gift_id: Some(5655), gift_name: "Rose".into(), count: 3, diamond_value: None }),
            &limits(),
        )
        .unwrap()
        .with_timestamp_ms(42)
        .with_dedup_key("msg-1");
        ev.id = "evt-test".into();
        assert_eq!(
            serde_json::to_value(&ev).unwrap(),
            json!({
                "id": "evt-test",
                "timestamp_ms": 42,
                "source": "tiktok",
                "user": { "username": "amy" },
                "kind": { "type": "gift", "payload": { "gift_id": 5655, "gift_name": "Rose", "count": 3 } },
                "dedup_key": "msg-1"
            })
        );
        let follow = LiveEvent::new(EventSource::Manual, Some(EventUser::new("amy")), EventKind::Follow, &limits()).unwrap();
        assert_eq!(serde_json::to_value(&follow).unwrap()["kind"], json!({ "type": "follow" }));
        let back: LiveEvent = serde_json::from_value(serde_json::to_value(&ev).unwrap()).unwrap();
        assert_eq!(back, ev);
    }

    #[test]
    fn gift_outranks_like() {
        assert!(EventKind::Gift(GiftPayload { gift_id: None, gift_name: "x".into(), count: 1, diamond_value: None })
            .priority() > EventKind::Like(LikePayload { count: 1, total_likes: None }).priority());
    }
}
