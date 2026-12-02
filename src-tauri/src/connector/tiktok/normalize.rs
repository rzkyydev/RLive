//! Converts events from the TikTok client into RLive's normalised [`LiveEvent`]. Pure functions.
//!
//! Rules:
//! - the username is the `@handle` (`unique_id`); events without one are counted as invalid.
//! - the message id (`common.msg_id`) becomes the dedup key, so a resent message is dropped.
//! - gifts that can be sent in a streak are reported once, when the streak ends, otherwise every
//!   increment would inflate totals (the client provides `is_streak_over`).
//! - follow, share and join come from the client's own routing of "social" and "member" messages.
//!   A social message with an action it does not route is counted as unrecognised.
//! - message kinds RLive does not model (rankings, polls, banners, subscriptions...) are ignored.
//! - TikTok's own timestamps are not used; events are stamped when received.

use piratetok_live_rs::structs::proto::{CommonMessageData, UserIdentity};
use piratetok_live_rs::structs::TikTokLiveEvent;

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

pub fn normalize(event: &TikTokLiveEvent, limits: &EventLimits) -> Normalized {
    match event {
        TikTokLiveEvent::Chat(m) => build(&m.common, user(&m.user), EventKind::Chat(ChatPayload { message: m.comment.clone() }), limits),
        TikTokLiveEvent::Gift(m) => {
            if !m.is_streak_over() {
                return Normalized::Ignored; // streak still running; the final message carries the total
            }
            let count = u32::try_from(m.repeat_count.max(1)).unwrap_or(1);
            let diamonds = u64::try_from(m.diamond_total()).unwrap_or(0);
            let payload = GiftPayload {
                gift_id: u64::try_from(m.gift_id).ok().filter(|id| *id > 0),
                gift_name: m.gift_details.as_ref().map(|g| g.gift_name.clone()).unwrap_or_default(),
                count,
                diamond_value: (diamonds > 0).then_some(diamonds),
            };
            build(&m.common, user(&m.user), EventKind::Gift(payload), limits)
        }
        TikTokLiveEvent::Like(m) => {
            let payload = LikePayload {
                count: u32::try_from(m.like_count).unwrap_or(0),
                total_likes: u64::try_from(m.total_like_count).ok().filter(|t| *t > 0),
            };
            build(&m.common, user(&m.user), EventKind::Like(payload), limits)
        }
        TikTokLiveEvent::Follow(m) => build(&m.common, user(&m.user), EventKind::Follow, limits),
        TikTokLiveEvent::Share(m) => build(&m.common, user(&m.user), EventKind::Share, limits),
        TikTokLiveEvent::Join(m) => build(&m.common, user(&m.user), EventKind::Join, limits),
        TikTokLiveEvent::LiveEnded(m) => {
            let kind = EventKind::RoomStatus(RoomStatusPayload { state: RoomState::Ended, viewer_count: None });
            build(&m.common, None, kind, limits)
        }
        // The raw message also arrives as Follow/Share when the client recognises its action.
        TikTokLiveEvent::Social(m) if !(1..=5).contains(&m.action) => Normalized::Unmapped,
        _ => Normalized::Ignored,
    }
}

fn build(common: &Option<CommonMessageData>, user: Option<EventUser>, kind: EventKind, limits: &EventLimits) -> Normalized {
    match LiveEvent::new(EventSource::TikTok, user, kind, limits) {
        Ok(event) => {
            let event = match common.as_ref().map(|c| c.msg_id).filter(|id| *id != 0) {
                Some(id) => event.with_dedup_key(&id.to_string()),
                None => event,
            };
            Normalized::Event(Box::new(event))
        }
        Err(e) => Normalized::Invalid(e),
    }
}

fn user(user: &Option<UserIdentity>) -> Option<EventUser> {
    let u = user.as_ref()?;
    let non_empty = |s: &str| (!s.trim().is_empty()).then(|| s.to_string());
    Some(EventUser {
        username: u.unique_id.clone(),
        nickname: non_empty(&u.nickname),
        user_id: (u.user_id != 0).then(|| u.user_id.to_string()),
        avatar_url: u
            .avatar_thumb
            .as_ref()
            .and_then(|img| img.url_list.iter().find(|url| url.starts_with("https://")).cloned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use piratetok_live_rs::structs::proto::{
        GiftDetails, Image, WebcastChatMessage, WebcastControlMessage, WebcastGiftMessage, WebcastLikeMessage,
        WebcastMemberMessage, WebcastSocialMessage,
    };

    fn limits() -> EventLimits {
        EventLimits::default()
    }

    fn who(name: &str) -> Option<UserIdentity> {
        Some(UserIdentity {
            unique_id: name.into(),
            nickname: format!("Nick {name}"),
            user_id: 42,
            avatar_thumb: Some(Image { url_list: vec!["http://insecure/x.png".into(), "https://cdn.example/a.png".into()], ..Default::default() }),
            ..Default::default()
        })
    }

    fn common(id: i64) -> Option<CommonMessageData> {
        Some(CommonMessageData { msg_id: id, ..Default::default() })
    }

    fn event(n: Normalized) -> LiveEvent {
        match n {
            Normalized::Event(e) => *e,
            Normalized::Ignored => panic!("ignored"),
            Normalized::Unmapped => panic!("unmapped"),
            Normalized::Invalid(e) => panic!("invalid: {e}"),
        }
    }

    #[test]
    fn chat_carries_user_text_avatar_and_dedup_key() {
        let m = WebcastChatMessage { user: who("amy"), comment: "hello <b>x</b>".into(), common: common(1001), ..Default::default() };
        let e = event(normalize(&TikTokLiveEvent::Chat(m), &limits()));
        let u = e.user.as_ref().unwrap();
        assert_eq!((u.username.as_str(), u.nickname.as_deref(), u.user_id.as_deref()), ("amy", Some("Nick amy"), Some("42")));
        assert_eq!(u.avatar_url.as_deref(), Some("https://cdn.example/a.png"), "only https avatars are kept");
        assert_eq!(e.dedup_key.as_deref(), Some("1001"));
        assert_eq!(e.source, EventSource::TikTok);
        assert!(matches!(e.kind, EventKind::Chat(p) if p.message == "hello <b>x</b>"));
    }

    #[test]
    fn a_missing_username_is_invalid_not_dropped_silently() {
        let m = WebcastChatMessage { user: who(""), comment: "hi".into(), ..Default::default() };
        assert!(matches!(normalize(&TikTokLiveEvent::Chat(m), &limits()), Normalized::Invalid(EventError::EmptyUsername)));
        let none = WebcastChatMessage { user: None, comment: "hi".into(), ..Default::default() };
        assert!(matches!(normalize(&TikTokLiveEvent::Chat(none), &limits()), Normalized::Invalid(EventError::MissingUser)));
    }

    fn gift(combo: bool, repeat_end: i32, repeat_count: i32) -> WebcastGiftMessage {
        WebcastGiftMessage {
            user: who("bob"),
            gift_id: 5655,
            repeat_count,
            repeat_end,
            common: common(2002),
            gift_details: Some(GiftDetails { gift_name: "Rose".into(), gift_type: i32::from(combo), diamond_count: 1, ..Default::default() }),
            ..Default::default()
        }
    }

    #[test]
    fn streak_gifts_are_reported_once_when_the_streak_ends() {
        assert!(matches!(normalize(&TikTokLiveEvent::Gift(gift(true, 0, 2)), &limits()), Normalized::Ignored), "streak running");
        let done = event(normalize(&TikTokLiveEvent::Gift(gift(true, 1, 3)), &limits()));
        assert!(matches!(&done.kind, EventKind::Gift(p) if p.gift_name == "Rose" && p.count == 3
            && p.gift_id == Some(5655) && p.diamond_value == Some(3)), "{:?}", done.kind);
        let single = event(normalize(&TikTokLiveEvent::Gift(gift(false, 0, 1)), &limits()));
        assert!(matches!(&single.kind, EventKind::Gift(p) if p.count == 1), "a non-streak gift is reported immediately");
    }

    #[test]
    fn a_gift_without_details_is_invalid() {
        let mut g = gift(false, 0, 1);
        g.gift_details = None;
        assert!(matches!(normalize(&TikTokLiveEvent::Gift(g), &limits()), Normalized::Invalid(EventError::EmptyGiftName)));
    }

    #[test]
    fn likes_follow_share_join_and_live_end() {
        let like = WebcastLikeMessage { user: who("cat"), like_count: 5, total_like_count: 250, common: common(3), ..Default::default() };
        let e = event(normalize(&TikTokLiveEvent::Like(like), &limits()));
        assert!(matches!(e.kind, EventKind::Like(p) if p.count == 5 && p.total_likes == Some(250)));

        let social = WebcastSocialMessage { user: who("dan"), common: common(4), ..Default::default() };
        assert!(matches!(event(normalize(&TikTokLiveEvent::Follow(social.clone()), &limits())).kind, EventKind::Follow));
        assert!(matches!(event(normalize(&TikTokLiveEvent::Share(social), &limits())).kind, EventKind::Share));
        let member = WebcastMemberMessage { user: who("gus"), common: common(5), ..Default::default() };
        assert!(matches!(event(normalize(&TikTokLiveEvent::Join(member), &limits())).kind, EventKind::Join));

        let ended = event(normalize(&TikTokLiveEvent::LiveEnded(WebcastControlMessage { action: 3, ..Default::default() }), &limits()));
        assert!(ended.user.is_none());
        assert!(matches!(ended.kind, EventKind::RoomStatus(p) if p.state == RoomState::Ended));
    }

    #[test]
    fn raw_messages_that_also_arrive_as_convenience_events_are_not_counted_twice() {
        for action in 1..=5 {
            let raw = WebcastSocialMessage { user: who("a"), action, ..Default::default() };
            assert!(matches!(normalize(&TikTokLiveEvent::Social(raw), &limits()), Normalized::Ignored), "action {action}");
        }
        let odd = WebcastSocialMessage { user: who("a"), action: 99, ..Default::default() };
        assert!(matches!(normalize(&TikTokLiveEvent::Social(odd), &limits()), Normalized::Unmapped));
        let member = WebcastMemberMessage { user: who("a"), ..Default::default() };
        assert!(matches!(normalize(&TikTokLiveEvent::Member(member), &limits()), Normalized::Ignored));
        assert!(matches!(
            normalize(&TikTokLiveEvent::Unknown { method: "X".into(), payload: vec![] }, &limits()),
            Normalized::Ignored
        ));
    }
}
