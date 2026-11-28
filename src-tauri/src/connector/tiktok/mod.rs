//! Adapter around the (locally patched, unofficial) `tiktoklive` crate.
//!
//! Known limits, all outside RLive's control (details in vendor/tiktoklive/RLIVE_PATCHES.md):
//! - TikTok has no official API for LIVE events; this client is reverse engineered and can break
//!   whenever TikTok changes its protocol.
//! - Connecting requires a signature from the third-party EulerStream service. Free use is heavily
//!   rate limited. An API key can be supplied with the `RLIVE_SIGN_API_KEY` environment variable
//!   (it is never stored, shown or logged).
//! - Which messages arrive, and how follow/share are told apart, depends on TikTok's payloads.

pub mod normalize;

use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt;
use tiktoklive::core::live_client::TikTokLiveClient;
use tiktoklive::errors::LibError;
use tiktoklive::generated::events::TikTokLiveEvent;
use tiktoklive::TikTokLive;

use super::{ConnectorError, ConnectorFuture, ConnectorLink, LiveConnector};
use normalize::{normalize, Normalized};

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const API_KEY_ENV: &str = "RLIVE_SIGN_API_KEY";

#[derive(Default)]
pub struct TikTokAdapter;

impl TikTokAdapter {
    pub fn new() -> Self {
        Self
    }
}

impl LiveConnector for TikTokAdapter {
    fn name(&self) -> &'static str {
        "tiktok"
    }

    fn run<'a>(&'a self, target: &'a str, link: ConnectorLink) -> ConnectorFuture<'a, Result<(), ConnectorError>> {
        Box::pin(async move {
            let client = build_client(target, link);
            // Defence in depth: the client is unofficial third-party code. A panic inside it becomes a
            // retryable error instead of ending the whole session.
            match std::panic::AssertUnwindSafe(client.connect()).catch_unwind().await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(e)) => Err(classify(&e)),
                Err(_) => Err(ConnectorError::Transient("Unexpected internal error in the TikTok client.".into())),
            }
        })
    }
}

pub(crate) fn build_client(target: &str, link: ConnectorLink) -> TikTokLiveClient {
    let api_key = std::env::var(API_KEY_ENV).unwrap_or_default();
    let handler_link = link;
    TikTokLive::new_client(target)
        .configure(move |settings| {
            settings.sign_api_key = api_key;
            settings.http_data.time_out = HTTP_TIMEOUT;
        })
        .on_event(Arc::new(move |_client, event| handle_event(event, &handler_link)))
        .build()
}

fn handle_event(event: &TikTokLiveEvent, link: &ConnectorLink) {
    if matches!(event, TikTokLiveEvent::OnConnected(_)) {
        link.connected();
        return;
    }
    match normalize(event, link.limits()) {
        Normalized::Event(event) => link.emit(*event),
        Normalized::Ignored => {}
        Normalized::Unmapped => link.count_unmapped(),
        Normalized::Invalid(_) => link.count_invalid(),
    }
}

/// Turns the library's error into a retry decision with a message a streamer can act on.
pub(crate) fn classify(error: &LibError) -> ConnectorError {
    use ConnectorError::{Fatal, Offline, Transient};
    match error {
        LibError::UserNotFound | LibError::UserFieldMissing | LibError::UserDataFieldMissing => {
            Fatal("TikTok user not found. Check the username.".into())
        }
        LibError::HostNotOnline => Offline("This user is not live right now.".into()),
        LibError::UrlSigningFailed => Transient(
            "The signing service did not accept the request (it is a third-party service and may be rate limited)."
                .into(),
        ),
        LibError::HttpRequestFailed | LibError::HeaderNotReceived => {
            Transient("Could not reach TikTok. Check the internet connection.".into())
        }
        LibError::WebSocketConnectFailed => Transient("Could not open the LIVE connection.".into()),
        LibError::ConnectionClosed => Transient("The LIVE connection was closed.".into()),
        LibError::ConnectionIdle => Transient("No data was received for 2 minutes.".into()),
        LibError::WebSocketReadFailed => Transient("The LIVE connection was interrupted.".into()),
        LibError::HeartbeatFailed => Transient("The LIVE connection stopped responding.".into()),
        other => Transient(format!("Unexpected response from TikTok ({other}).")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connector::{ConnectorLink, LinkCounters, RetryPolicy};
    use crate::core::event::{EventKind, EventLimits, LiveEvent};
    use futures_util::{SinkExt, StreamExt};
    use protobuf::{Message as _, MessageField};
    use tiktoklive::data::live_common::ConnectionState as LibState;
    use tiktoklive::generated::messages::data::{Common, GiftStruct, Image, Text, User};
    use tiktoklive::generated::messages::enums::{ControlAction, MemberMessageAction};
    use tiktoklive::generated::messages::webcast::{
        webcast_response, WebcastChatMessage, WebcastControlMessage, WebcastGiftMessage, WebcastLikeMessage,
        WebcastMemberMessage, WebcastPushFrame, WebcastResponse, WebcastSocialMessage,
    };
    use tiktoklive::http::http_data::LiveConnectionDataResponse;
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    fn user(name: &str) -> MessageField<User> {
        let mut u = User::new();
        u.displayId = name.into();
        u.nickname = format!("Nick {name}");
        u.idStr = "12345".into();
        let mut img = Image::new();
        img.urlList = vec!["https://cdn.example/a.png".into()];
        u.avatarThumb = MessageField::some(img);
        MessageField::some(u)
    }

    fn common(msg_id: i64, key: &str) -> MessageField<Common> {
        let mut c = Common::new();
        c.msgId = msg_id;
        let mut t = Text::new();
        t.key = key.into();
        c.displayText = MessageField::some(t);
        MessageField::some(c)
    }

    fn message(method: &str, payload: Vec<u8>) -> webcast_response::Message {
        let mut m = webcast_response::Message::new();
        m.method = method.into();
        m.payload = payload;
        m
    }

    fn frame(messages: Vec<webcast_response::Message>) -> Vec<u8> {
        let mut response = WebcastResponse::new();
        response.messages = messages;
        let mut frame = WebcastPushFrame::new();
        frame.PayloadType = "msg".into();
        frame.Payload = response.write_to_bytes().unwrap();
        frame.write_to_bytes().unwrap()
    }

    fn sample_messages() -> Vec<webcast_response::Message> {
        let mut chat = WebcastChatMessage::new();
        chat.user = user("amy");
        chat.content = "hello <b>there</b>".into();
        chat.common = common(1001, "");

        let mut gift = WebcastGiftMessage::new();
        gift.user = user("bob");
        gift.repeatCount = 3;
        gift.repeatEnd = 1;
        gift.giftId = 5655;
        gift.common = common(1002, "");
        let mut g = GiftStruct::new();
        g.name = "Rose".into();
        g.id = 5655;
        g.diamondCount = 1;
        g.type_ = 1;
        gift.gift = MessageField::some(g);

        let mut streaking = gift.clone();
        streaking.repeatEnd = 0;
        streaking.common = common(1003, "");

        let mut like = WebcastLikeMessage::new();
        like.user = user("cat");
        like.count = 5;
        like.total = 250;
        like.common = common(1004, "");

        let mut follow = WebcastSocialMessage::new();
        follow.user = user("dan");
        follow.common = common(1005, "pm_main_follow_message_viewer_2");

        let mut share = WebcastSocialMessage::new();
        share.user = user("eve");
        share.common = common(1006, "pm_mt_guidance_share");

        let mut unknown_social = WebcastSocialMessage::new();
        unknown_social.user = user("fay");
        unknown_social.common = common(1007, "something_else");

        let mut join = WebcastMemberMessage::new();
        join.user = user("gus");
        join.action = MemberMessageAction::JOINED.into();
        join.common = common(1008, "");

        let mut control = WebcastControlMessage::new();
        control.action = ControlAction::STREAM_ENDED.into();
        control.common = common(1009, "");

        vec![
            message("WebcastChatMessage", chat.write_to_bytes().unwrap()),
            message("WebcastGiftMessage", gift.write_to_bytes().unwrap()),
            message("WebcastGiftMessage", streaking.write_to_bytes().unwrap()),
            message("WebcastLikeMessage", like.write_to_bytes().unwrap()),
            message("WebcastSocialMessage", follow.write_to_bytes().unwrap()),
            message("WebcastSocialMessage", share.write_to_bytes().unwrap()),
            message("WebcastSocialMessage", unknown_social.write_to_bytes().unwrap()),
            message("WebcastMemberMessage", join.write_to_bytes().unwrap()),
            message("WebcastControlMessage", control.write_to_bytes().unwrap()),
            message("WebcastChatMessage", vec![0xff, 0xff, 0xff]), // malformed payload
        ]
    }

    async fn serve(listener: TcpListener, frames: Vec<Vec<u8>>, then_close: bool) {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        for bytes in frames {
            ws.send(WsMessage::Binary(bytes)).await.unwrap();
        }
        if then_close {
            let _ = ws.close(None).await;
        } else {
            // keep the connection open and drain whatever the client sends (heartbeats)
            while ws.next().await.is_some() {}
        }
    }

    fn connection_data(port: u16) -> LiveConnectionDataResponse {
        LiveConnectionDataResponse {
            web_socket_url: format!("ws://127.0.0.1:{port}/").parse().unwrap(),
            web_socket_timeout: Duration::from_secs(5),
            web_socket_cookies: String::new(),
        }
    }

    fn make_link() -> (ConnectorLink, mpsc::Receiver<LiveEvent>, Arc<LinkCounters>, Arc<std::sync::atomic::AtomicU32>) {
        let (tx, rx) = mpsc::channel(64);
        let counters = Arc::new(LinkCounters::default());
        let connected = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let c2 = connected.clone();
        let link = ConnectorLink::new(
            tx,
            Arc::new(move || {
                c2.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }),
            counters.clone(),
            EventLimits::default(),
        );
        (link, rx, counters, connected)
    }

    #[tokio::test]
    async fn real_protobuf_frames_become_normalised_events_and_a_closed_socket_ends_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve(listener, vec![frame(sample_messages())], true));

        let (link, mut rx, counters, connected) = make_link();
        let client = build_client("amy", link);
        let outcome = tokio::time::timeout(Duration::from_secs(5), client.connect_with_data(connection_data(port)))
            .await
            .expect("connection must end promptly after the server closes it (no busy loop)");
        assert!(matches!(outcome, Err(LibError::ConnectionClosed)), "got {outcome:?}");
        assert_eq!(connected.load(std::sync::atomic::Ordering::SeqCst), 1);

        let mut events = Vec::new();
        while let Ok(e) = rx.try_recv() {
            events.push(e);
        }
        let kinds: Vec<_> = events.iter().map(|e| e.kind.name()).collect();
        // chat, final gift (the in-progress streak message is skipped), like, follow, share, join, room end
        assert_eq!(kinds, vec!["chat", "gift", "like", "follow", "share", "join", "room_status"]);

        let chat = &events[0];
        assert_eq!(chat.user.as_ref().unwrap().username, "amy");
        assert_eq!(chat.user.as_ref().unwrap().nickname.as_deref(), Some("Nick amy"));
        assert_eq!(chat.user.as_ref().unwrap().avatar_url.as_deref(), Some("https://cdn.example/a.png"));
        assert_eq!(chat.dedup_key.as_deref(), Some("1001"));
        assert!(matches!(&chat.kind, EventKind::Chat(p) if p.message == "hello <b>there</b>"));
        assert!(matches!(&events[1].kind, EventKind::Gift(p) if p.gift_name == "Rose" && p.count == 3
            && p.gift_id == Some(5655) && p.diamond_value == Some(3)));
        assert!(matches!(&events[2].kind, EventKind::Like(p) if p.count == 5 && p.total_likes == Some(250)));
        assert!(events.iter().all(|e| e.source == crate::core::event::EventSource::TikTok));

        let stats = counters.snapshot();
        assert_eq!(stats.emitted, 7);
        assert_eq!(stats.unmapped, 1, "the unclassifiable social message is counted, not guessed");
    }

    #[tokio::test]
    async fn dropping_the_future_closes_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while ws.next().await.is_some() {}
            let _ = closed_tx.send(());
        });

        let (link, _rx, _counters, connected) = make_link();
        let client = build_client("amy", link);
        let attempt = tokio::time::timeout(Duration::from_millis(400), client.connect_with_data(connection_data(port)));
        assert!(attempt.await.is_err(), "should still be running when the timeout cancels it");
        assert_eq!(connected.load(std::sync::atomic::Ordering::SeqCst), 1);
        tokio::time::timeout(Duration::from_secs(3), closed_rx)
            .await
            .expect("server must see the socket close after the future is dropped")
            .unwrap();
    }

    #[test]
    fn signing_service_error_replies_are_errors_not_panics() {
        use tiktoklive::http::http_data_mappers::map_sign_server_response;
        for body in ["not json", "{}", r#"{"error":"rate limited"}"#, r#"{"signedUrl":"https://x"}"#] {
            assert!(matches!(map_sign_server_response(body.into()), Err(LibError::UrlSigningFailed)), "{body}");
        }
        let ok = map_sign_server_response(r#"{"signedUrl":"https://x/y","User-Agent":"UA"}"#.into()).unwrap();
        assert_eq!((ok.signed_url.as_str(), ok.user_agent.as_str()), ("https://x/y", "UA"));
    }

    #[test]
    fn library_errors_map_to_retry_policies() {
        assert_eq!(classify(&LibError::UserNotFound).retry_policy(), RetryPolicy::Never);
        assert_eq!(classify(&LibError::HostNotOnline).retry_policy(), RetryPolicy::Slow);
        assert_eq!(classify(&LibError::UrlSigningFailed).retry_policy(), RetryPolicy::Normal);
        assert_eq!(classify(&LibError::ConnectionClosed).retry_policy(), RetryPolicy::Normal);
        assert_eq!(classify(&LibError::ConnectionIdle).retry_policy(), RetryPolicy::Normal);
    }

    #[allow(dead_code)]
    fn _state_type_is_reachable(_: LibState) {}
}
