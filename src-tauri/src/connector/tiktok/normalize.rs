//! Converts TikTok messages into RLive's normalised [`LiveEvent`]. Pure functions, no I/O.
//!
//! Rules (every one of them depends on TikTok's payloads, so they are kept explicit and tested):
//! - username is the `@handle` (`displayId`); events without one are counted as invalid.
//! - the message id (`common.msgId`) becomes the dedup key, so a resent message is dropped.
//! - gifts that can be sent in a streak are reported once, when the streak ends (`repeatEnd`),
//!   otherwise every increment would inflate totals.
//! - follow and share arrive as the same "social" message and are told apart by the display key
//!   TikTok attaches (`...follow...` / `...share...`). Anything else is counted as unmapped,
//!   never guessed.
//! - message kinds RLive does not model (rankings, polls, banners...) are ignored silently.
//! - TikTok's own timestamps are not used; events are stamped when received.

use protobuf::MessageField;
use tiktoklive::generated::events::TikTokLiveEvent;
use tiktoklive::generated::messages::data::{Common, User};
use tiktoklive::generated::messages::enums::{ControlAction, MemberMessageAction};

use crate::core::event::{
    ChatPayload, EventError, EventKind, EventLimits, EventSource, EventUser, GiftPayload, LikePayload, LiveEvent,
    RoomState, RoomStatusPayload,
};

pub enum Normalized {
    Event(Box<LiveEvent>),
    /// A message RLive deliberately does not turn into an event.
    Ignored,
    /// A message of a modelled kind that could not be classified.
    Unmapped,
    /// A message that failed validation.
    Invalid(EventError),
}

/// `GiftStruct.type` value for gifts that can be sent in a streak.
const STREAKABLE_GIFT_TYPE: i32 = 1;

pub fn normalize(event: &TikTokLiveEvent, limits: &EventLimits) -> Normalized {
    match event {
        TikTokLiveEvent::OnChat(e) => {
            let m = &e.raw_data;
            build(&m.common, user(&m.user), EventKind::Chat(ChatPayload { message: m.content.clone() }), limits)
        }
        TikTokLiveEvent::OnGift(e) => {
            let m = &e.raw_data;
            let gift = m.gift.as_ref();
            let streakable = gift.is_some_and(|g| g.type_ == STREAKABLE_GIFT_TYPE);
            if streakable && m.repeatEnd == 0 {
                return Normalized::Ignored; // streak still running; the final message carries the total
            }
            let count = u32::try_from(m.repeatCount.max(1)).unwrap_or(1);
            let unit = gift.map_or(0, |g| u64::try_from(g.diamondCount).unwrap_or(0));
            let payload = GiftPayload {
                gift_id: u64::try_from(m.giftId).ok().filter(|id| *id > 0),
                gift_name: gift.map(|g| g.name.clone()).unwrap_or_default(),
                count,
                diamond_value: (unit > 0).then(|| unit * u64::from(count)),
            };
            build(&m.common, user(&m.user), EventKind::Gift(payload), limits)
        }
        TikTokLiveEvent::OnLike(e) => {
            let m = &e.raw_data;
            let payload = LikePayload {
                count: u32::try_from(m.count).unwrap_or(0),
                total_likes: u64::try_from(m.total).ok().filter(|t| *t > 0),
            };
            build(&m.common, user(&m.user), EventKind::Like(payload), limits)
        }
        TikTokLiveEvent::OnSocial(e) => {
            let m = &e.raw_data;
            let key = display_key(&m.common);
            let kind = if key.contains("follow") {
                EventKind::Follow
            } else if key.contains("share") {
                EventKind::Share
            } else {
                return Normalized::Unmapped;
            };
            build(&m.common, user(&m.user), kind, limits)
        }
        TikTokLiveEvent::OnMember(e) => {
            let m = &e.raw_data;
            match m.action.enum_value() {
                Ok(MemberMessageAction::JOINED) => build(&m.common, user(&m.user), EventKind::Join, limits),
                Ok(MemberMessageAction::SUBSCRIBED) => Normalized::Ignored, // subscriptions are not modelled yet
                _ => Normalized::Unmapped,
            }
        }
        TikTokLiveEvent::OnControl(e) => {
            let m = &e.raw_data;
            match m.action.enum_value() {
                Ok(ControlAction::STREAM_ENDED) => {
                    let kind = EventKind::RoomStatus(RoomStatusPayload { state: RoomState::Ended, viewer_count: None });
                    build(&m.common, None, kind, limits)
                }
                _ => Normalized::Ignored,
            }
        }
        _ => Normalized::Ignored,
    }
}

fn build(common: &MessageField<Common>, user: Option<EventUser>, kind: EventKind, limits: &EventLimits) -> Normalized {
    match LiveEvent::new(EventSource::TikTok, user, kind, limits) {
        Ok(event) => {
            let event = match msg_id(common) {
                Some(id) => event.with_dedup_key(&id),
                None => event,
            };
            Normalized::Event(Box::new(event))
        }
        Err(e) => Normalized::Invalid(e),
    }
}

fn msg_id(common: &MessageField<Common>) -> Option<String> {
    common.as_ref().map(|c| c.msgId).filter(|id| *id != 0).map(|id| id.to_string())
}

fn display_key(common: &MessageField<Common>) -> String {
    common
        .as_ref()
        .and_then(|c| c.displayText.as_ref())
        .map(|t| t.key.to_lowercase())
        .unwrap_or_default()
}

fn user(user: &MessageField<User>) -> Option<EventUser> {
    let u = user.as_ref()?;
    let non_empty = |s: &str| (!s.trim().is_empty()).then(|| s.to_string());
    Some(EventUser {
        username: u.displayId.clone(),
        nickname: non_empty(&u.nickname),
        user_id: non_empty(&u.idStr).or_else(|| (u.id != 0).then(|| u.id.to_string())),
        avatar_url: u.avatarThumb.as_ref().and_then(|img| img.urlList.iter().find(|url| url.starts_with("https://")).cloned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiktoklive::generated::events::{TikTokChatEvent, TikTokMemberEvent, TikTokSocialEvent};
    use tiktoklive::generated::messages::webcast::{WebcastChatMessage, WebcastMemberMessage, WebcastSocialMessage};

    fn limits() -> EventLimits {
        EventLimits::default()
    }

    fn chat(username: &str) -> TikTokLiveEvent {
        let mut m = WebcastChatMessage::new();
        let mut u = User::new();
        u.displayId = username.into();
        m.user = MessageField::some(u);
        m.content = "hi".into();
        TikTokLiveEvent::OnChat(TikTokChatEvent { raw_data: m })
    }

    #[test]
    fn missing_username_is_invalid_not_dropped_silently() {
        assert!(matches!(normalize(&chat(""), &limits()), Normalized::Invalid(EventError::EmptyUsername)));
        assert!(matches!(normalize(&chat("amy"), &limits()), Normalized::Event(_)));
    }

    #[test]
    fn unclassified_social_messages_are_unmapped() {
        let mut m = WebcastSocialMessage::new();
        let mut u = User::new();
        u.displayId = "amy".into();
        m.user = MessageField::some(u);
        let e = TikTokLiveEvent::OnSocial(TikTokSocialEvent { raw_data: m });
        assert!(matches!(normalize(&e, &limits()), Normalized::Unmapped));
    }

    #[test]
    fn subscriptions_are_ignored_and_unknown_member_actions_are_unmapped() {
        let member = |action: MemberMessageAction| {
            let mut m = WebcastMemberMessage::new();
            let mut u = User::new();
            u.displayId = "amy".into();
            m.user = MessageField::some(u);
            m.action = action.into();
            TikTokLiveEvent::OnMember(TikTokMemberEvent { raw_data: m })
        };
        assert!(matches!(normalize(&member(MemberMessageAction::SUBSCRIBED), &limits()), Normalized::Ignored));
        assert!(matches!(normalize(&member(MemberMessageAction::UNKNOWN), &limits()), Normalized::Unmapped));
        assert!(matches!(normalize(&member(MemberMessageAction::JOINED), &limits()), Normalized::Event(_)));
    }
}
