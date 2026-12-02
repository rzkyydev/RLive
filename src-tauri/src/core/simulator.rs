//! Event simulator input. It only *describes* an event; the event is then built with
//! [`LiveEvent::new`] and submitted to the same engine entry point as real events,
//! so the simulator never has a separate processing path.

use serde::Deserialize;

use super::event::{
    ChatPayload, EventError, EventKind, EventLimits, EventSource, EventUser, GiftPayload, LikePayload, LiveEvent,
};

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SimulateRequest {
    Chat { username: String, message: String },
    Gift { username: String, gift_name: String, count: u32 },
    Follow { username: String },
    Like { username: String, count: u32 },
    Share { username: String },
    Join { username: String },
}

impl SimulateRequest {
    pub fn to_event(&self, limits: &EventLimits) -> Result<LiveEvent, EventError> {
        let (username, kind) = match self {
            Self::Chat { username, message } => (username, EventKind::Chat(ChatPayload { message: message.clone() })),
            Self::Gift { username, gift_name, count } => (
                username,
                EventKind::Gift(GiftPayload {
                    gift_id: None,
                    gift_name: gift_name.clone(),
                    count: *count,
                    diamond_value: None,
                }),
            ),
            Self::Follow { username } => (username, EventKind::Follow),
            Self::Like { username, count } => {
                (username, EventKind::Like(LikePayload { count: *count, total_likes: None }))
            }
            Self::Share { username } => (username, EventKind::Share),
            Self::Join { username } => (username, EventKind::Join),
        };
        LiveEvent::new(EventSource::Simulator, Some(EventUser::new(username.clone())), kind, limits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontend_json_and_builds_simulator_events() {
        let req: SimulateRequest =
            serde_json::from_str(r#"{"type":"gift","username":"amy","gift_name":"Rose","count":3}"#).unwrap();
        let ev = req.to_event(&EventLimits::default()).unwrap();
        assert_eq!(ev.source, EventSource::Simulator);
        assert_eq!(ev.kind.name(), "gift");
    }

    #[test]
    fn invalid_input_is_rejected_by_the_normal_validation() {
        let req = SimulateRequest::Chat { username: "amy".into(), message: "   ".into() };
        assert_eq!(req.to_event(&EventLimits::default()).unwrap_err(), EventError::EmptyMessage);
        let req = SimulateRequest::Like { username: "amy".into(), count: 0 };
        assert_eq!(req.to_event(&EventLimits::default()).unwrap_err(), EventError::InvalidCount);
        assert!(serde_json::from_str::<SimulateRequest>(r#"{"type":"explode","username":"x"}"#).is_err());
    }
}
