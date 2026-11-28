//! Turns events into overlay messages, following the overlay settings.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::config::{AlertTemplate, AlertsOverlay};
use super::hub::OverlayHub;
use super::message::{Channel, Outgoing};
use crate::core::engine::EventEngine;
use crate::core::event::{ChatPayload, EventKind, EventLimits, EventSource, EventUser, GiftPayload, LikePayload, LiveEvent};
use crate::core::text::clean_text;
use crate::interaction::rule::{render_template, ExecContext};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

pub fn next_alert_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed) + 1
}

fn chat_message(event: &LiveEvent) -> Option<Outgoing> {
    let EventKind::Chat(chat) = &event.kind else { return None };
    let user = event.user.as_ref()?;
    Some(Outgoing::Chat {
        id: event.id.clone(),
        user: user.username.clone(),
        nickname: user.nickname.clone().unwrap_or_else(|| user.username.clone()),
        avatar: user.avatar_url.clone(),
        text: chat.message.clone(),
    })
}

fn template_for<'a>(kind: &EventKind, alerts: &'a AlertsOverlay) -> Option<(&'static str, &'a AlertTemplate)> {
    match kind {
        EventKind::Gift(_) => Some(("gift", &alerts.gift)),
        EventKind::Follow => Some(("follow", &alerts.follow)),
        EventKind::Share => Some(("share", &alerts.share)),
        EventKind::Like(_) => Some(("like", &alerts.like)),
        _ => None,
    }
}

fn build_alert(event: &LiveEvent, kind: &'static str, template: &AlertTemplate) -> Outgoing {
    let ctx = ExecContext::from_event(event);
    Outgoing::Alert {
        id: event.id.clone(),
        kind,
        title: clean_text(&render_template(&template.title, &ctx), 80),
        text: clean_text(&render_template(&template.text, &ctx), 200),
        avatar: event.user.as_ref().and_then(|u| u.avatar_url.clone()),
    }
}

/// The built-in alert for an event, if alerts of that kind are on (and, for likes, large enough).
fn alert_message(event: &LiveEvent, alerts: &AlertsOverlay) -> Option<Outgoing> {
    let (kind, template) = template_for(&event.kind, alerts)?;
    if !template.enabled {
        return None;
    }
    if let EventKind::Like(like) = &event.kind {
        if like.count < template.min_count {
            return None;
        }
    }
    Some(build_alert(event, kind, template))
}

/// Sends the overlay messages an event should produce.
pub fn route(hub: &OverlayHub, event: &LiveEvent) {
    let (chat, alert) = {
        let config = hub.read_config();
        let chat = if config.chat.enabled { chat_message(event) } else { None };
        (chat, alert_message(event, &config.alerts))
    };
    if let Some(chat) = chat {
        hub.publish(Channel::Chat, &chat);
    }
    if let Some(alert) = alert {
        hub.publish(Channel::Alerts, &alert);
    }
}

fn sample_event(kind: &str) -> Option<LiveEvent> {
    let mut user = EventUser::new("rlive_tester");
    user.nickname = Some("RLive Tester".into());
    let kind = match kind {
        "chat" => EventKind::Chat(ChatPayload { message: "Hello from the RLive overlay test!".into() }),
        "gift" => EventKind::Gift(GiftPayload { gift_id: None, gift_name: "Rose".into(), count: 3, diamond_value: Some(3) }),
        "follow" => EventKind::Follow,
        "like" => EventKind::Like(LikePayload { count: 25, total_likes: None }),
        "share" => EventKind::Share,
        _ => return None,
    };
    LiveEvent::new(EventSource::Manual, Some(user), kind, &EventLimits::default()).ok()
}

/// Shows a sample on the matching overlay regardless of the on/off switches, so the look can be
/// checked without going LIVE. Returns how many pages received it.
pub fn send_test(hub: &OverlayHub, kind: &str) -> Result<usize, String> {
    let event = sample_event(kind).ok_or_else(|| "Unknown test type.".to_string())?;
    let (channel, message) = {
        let config = hub.read_config();
        if kind == "chat" {
            (Channel::Chat, chat_message(&event))
        } else {
            let (name, template) = template_for(&event.kind, &config.alerts).ok_or("Unknown test type.")?;
            (Channel::Alerts, Some(build_alert(&event, name, template)))
        }
    };
    let message = message.ok_or_else(|| "Could not build the test message.".to_string())?;
    Ok(hub.publish(channel, &message))
}

pub struct OverlayRouter {
    shutdown_tx: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl OverlayRouter {
    /// Starts listening to the event engine. Must be called inside a Tokio runtime.
    pub fn start(events: Arc<EventEngine>, hub: Arc<OverlayHub>) -> Arc<Self> {
        let (shutdown_tx, mut shutdown) = watch::channel(false);
        let mut rx = events.subscribe();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown.changed() => break,
                    message = rx.recv() => match message {
                        Ok(event) => route(&hub, &event),
                        Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    },
                }
            }
        });
        Arc::new(Self { shutdown_tx, task: Mutex::new(Some(task)) })
    }

    pub async fn shutdown(&self) {
        self.shutdown_tx.send_replace(true);
        let handle = self.task.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = handle {
            let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, handle).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::config::OverlayConfig;

    fn event(kind: EventKind) -> LiveEvent {
        let mut user = EventUser::new("amy");
        user.nickname = Some("Amy".into());
        user.avatar_url = Some("https://cdn.example/a.png".into());
        LiveEvent::new(EventSource::TikTok, Some(user), kind, &EventLimits::default()).unwrap()
    }

    fn config() -> OverlayConfig {
        let mut c = OverlayConfig::default();
        c.validate();
        c
    }

    #[test]
    fn chat_events_become_chat_messages() {
        let e = event(EventKind::Chat(ChatPayload { message: "hi <b>x</b>".into() }));
        let json = chat_message(&e).unwrap().to_json();
        assert!(json.contains(r#""nickname":"Amy""#) && json.contains(r#""avatar":"https://cdn.example/a.png""#));
        assert!(json.contains(r#""text":"hi <b>x</b>""#), "text is passed as plain text; pages never use innerHTML");
        assert!(chat_message(&event(EventKind::Follow)).is_none());
    }

    #[test]
    fn built_in_alerts_follow_the_switches_and_templates() {
        let c = config();
        let gift = event(EventKind::Gift(GiftPayload { gift_id: None, gift_name: "Rose".into(), count: 3, diamond_value: None }));
        let json = alert_message(&gift, &c.alerts).unwrap().to_json();
        assert!(json.contains(r#""kind":"gift""#) && json.contains(r#""title":"amy""#) && json.contains("sent 3 × Rose"), "{json}");
        assert!(alert_message(&event(EventKind::Follow), &c.alerts).is_some());
        assert!(alert_message(&event(EventKind::Share), &c.alerts).is_none(), "share alerts are off by default");
        assert!(alert_message(&event(EventKind::Join), &c.alerts).is_none());

        let mut off = config();
        off.alerts.gift.enabled = false;
        assert!(alert_message(&gift, &off.alerts).is_none());
    }

    #[test]
    fn like_alerts_need_to_be_on_and_large_enough() {
        let mut c = config();
        c.alerts.like.enabled = true;
        c.alerts.like.min_count = 10;
        let likes = |n| event(EventKind::Like(LikePayload { count: n, total_likes: None }));
        assert!(alert_message(&likes(9), &c.alerts).is_none());
        assert!(alert_message(&likes(10), &c.alerts).unwrap().to_json().contains("sent 10 likes"));
    }

    #[test]
    fn samples_cover_every_test_kind() {
        for kind in ["chat", "gift", "follow", "like", "share"] {
            assert!(sample_event(kind).is_some(), "{kind}");
        }
        assert!(sample_event("explode").is_none());
    }
}
