//! Adapter around the `piratetok-live-rs` client.
//!
//! How it connects (all of it talks to TikTok only; there is no third-party service and no key):
//! 1. the username is resolved to a room id with an anonymous request to tiktok.com;
//! 2. an anonymous `ttwid` cookie is fetched from tiktok.com;
//! 3. a WebSocket to TikTok's webcast servers delivers protobuf messages.
//!
//! RLive owns reconnecting (backoff, give-up rules, status), so the client's own reconnect loop is
//! switched off (`max_retries(0)`): every session end is reported to the supervisor, which starts a
//! fresh session with a fresh cookie.
//!
//! Limits that are outside RLive's control:
//! - TikTok has no official API for LIVE events. This client is reverse engineered and can break
//!   whenever TikTok changes its web protocol, or be blocked by rate limits, regions or networks.
//! - It identifies itself like a web browser; TikTok may treat that as it likes.
//! - The client reports the failure *reason* only for the lookup phase (user not found, not live,
//!   blocked...). If the socket drops later, only "the connection ended" is known.

pub mod normalize;

use std::time::Duration;

use piratetok_live_rs::errors::TikTokLiveError;
use piratetok_live_rs::structs::config::Endpoints;
use piratetok_live_rs::structs::TikTokLiveEvent;
use piratetok_live_rs::TikTokLive;

use crate::core::diagnostics::global as diagnostics;
use super::{ConnectorError, ConnectorFuture, ConnectorLink, LiveConnector};
use normalize::{normalize, Normalized};

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// A session that survives this long after the room lookup counts as connected even if the room is
/// quiet (the client does not announce when the socket is really open).
const CONNECT_GRACE: Duration = Duration::from_secs(3);
/// The client closes a connection that received nothing for this long. Its default (60 s) is short
/// for a quiet room; a genuinely dead connection is also caught by failing heartbeats.
const STALE_AFTER: Duration = Duration::from_secs(180);

pub struct TikTokAdapter {
    /// `None` = the real TikTok. Tests point this at a local fake.
    endpoints: Option<Endpoints>,
    grace: Duration,
}

impl Default for TikTokAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl TikTokAdapter {
    pub fn new() -> Self {
        Self { endpoints: None, grace: CONNECT_GRACE }
    }

    async fn session(&self, target: &str, link: ConnectorLink) -> Result<(), ConnectorError> {
        let mut builder = TikTokLive::builder(target).max_retries(0).timeout(HTTP_TIMEOUT).stale_timeout(STALE_AFTER);
        if let Some(endpoints) = &self.endpoints {
            builder = builder.endpoints(endpoints.clone());
        }
        let mut stream = builder.connect().await.map_err(|e| classify(&e))?;

        let started_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let grace = tokio::time::sleep(self.grace);
        tokio::pin!(grace);
        let mut connected = false;
        loop {
            tokio::select! {
                next = stream.next_event() => match next {
                    Err(_) | Ok(TikTokLiveEvent::Disconnected) => {
                        let why = diagnostics().last_client_reason_since(started_ms).and_then(|l| humanize_reason(&l));
                        return Err(ConnectorError::Transient(match (connected, why) {
                            (true, Some(why)) => format!("The LIVE connection was closed: {why}."),
                            (true, None) => "The LIVE connection was closed.".into(),
                            (false, Some(why)) => format!("Could not open the LIVE connection: {why}."),
                            (false, None) => "Could not open the LIVE connection. TikTok may be blocking this network.".into(),
                        }));
                    }
                    Ok(TikTokLiveEvent::Connected { .. } | TikTokLiveEvent::Reconnecting { .. }) => {}
                    Ok(event) => {
                        if !connected {
                            connected = true;
                            link.connected();
                        }
                        handle_event(&event, &link);
                    }
                },
                _ = &mut grace, if !connected => {
                    connected = true;
                    link.connected();
                }
            }
        }
    }
}

impl LiveConnector for TikTokAdapter {
    fn name(&self) -> &'static str {
        "tiktok"
    }

    // Dropping the future drops the client's stream, which aborts its task and closes the socket.
    fn run<'a>(&'a self, target: &'a str, link: ConnectorLink) -> ConnectorFuture<'a, Result<(), ConnectorError>> {
        Box::pin(self.session(target, link))
    }
}

/// Plain-language version of the client's own explanation for ending a connection.
fn humanize_reason(line: &str) -> Option<&'static str> {
    let reasons = [
        ("stale", "TikTok sent nothing for 3 minutes"),
        ("close frame", "TikTok closed the connection"),
        ("DEVICE_BLOCKED", "TikTok rejected this session"),
        ("heartbeat send failed", "the network stopped accepting data"),
        ("read error", "the network connection broke"),
        ("stream ended", "the connection ended"),
        ("websocket error", "the connection failed"),
    ];
    reasons.iter().find(|(marker, _)| line.contains(marker)).map(|(_, text)| *text)
}

fn handle_event(event: &TikTokLiveEvent, link: &ConnectorLink) {
    match normalize(event, link.limits()) {
        Normalized::Event(event) => link.emit(*event),
        Normalized::Ignored => {}
        Normalized::Unmapped => link.count_unmapped(),
        Normalized::Invalid(_) => link.count_invalid(),
    }
}

/// Turns the client's error into a retry decision with a message a streamer can act on.
pub(crate) fn classify(error: &TikTokLiveError) -> ConnectorError {
    use ConnectorError::{Fatal, Offline, Transient};
    use TikTokLiveError as E;
    match error {
        E::UserNotFound(_) | E::ProfileNotFound(_) => Fatal("TikTok user not found. Check the username.".into()),
        E::HostNotOnline(_) => Offline("This user is not live right now.".into()),
        E::AgeRestricted(_) => Fatal("This LIVE is age restricted (18+). RLive does not use TikTok logins, so it cannot join it.".into()),
        E::SessionRequired(_) => Fatal("TikTok requires a logged-in session for this LIVE. RLive does not use TikTok logins.".into()),
        E::TikTokBlocked(_) => Transient(
            "TikTok is blocking requests from this connection (rate limit, region or network). Wait a while or try another network."
                .into(),
        ),
        E::DeviceBlocked => Transient("TikTok rejected this connection. Trying again with a new session.".into()),
        E::Http(e) if e.is_timeout() => Transient("TikTok did not answer in time. Check the internet connection.".into()),
        E::Http(_) | E::Io(_) | E::WebSocket(_) => Transient("Could not reach TikTok. Check the internet connection.".into()),
        E::ConnectionClosed => Transient("The LIVE connection was closed.".into()),
        E::ApiError(code) => Transient(format!("TikTok answered with an error (code {code}).")),
        _ => Transient("TikTok sent an unexpected answer; its protocol may have changed.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connector::{ConnectorLink, LinkCounters, RetryPolicy};
    use crate::core::event::{EventKind, EventLimits, LiveEvent};
    use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
    use axum::extract::State;
    use axum::http::{header, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::get;
    use axum::Router;
    use piratetok_live_rs::structs::proto::{
        CommonMessageData, GiftDetails, UserIdentity, WebcastChatMessage, WebcastControlMessage, WebcastGiftMessage,
        WebcastLikeMessage, WebcastMemberMessage, WebcastMessage, WebcastPushFrame, WebcastResponse,
        WebcastSocialMessage,
    };
    use prost::Message as _;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use tokio::sync::{mpsc, oneshot};

    // ---- a fake TikTok: room lookup, ttwid cookie and a WebSocket that plays back real protobuf frames ----

    #[derive(Clone, Copy, PartialEq)]
    enum Room {
        Live,
        Offline,
        NotFound,
        Blocked,
    }

    struct Fake {
        room: Room,
        frames: Vec<Vec<u8>>,
        /// Close the socket after the frames (otherwise hold it open).
        close_after: bool,
        client_gone: std::sync::Mutex<Option<oneshot::Sender<()>>>,
    }

    async fn ttwid() -> Response {
        ([(header::SET_COOKIE, "ttwid=fake-ttwid; Path=/")], "ok").into_response()
    }

    async fn room(State(fake): State<Arc<Fake>>) -> Response {
        let body = match fake.room {
            Room::Live => r#"{"statusCode":0,"data":{"user":{"roomId":"7000001","id":"9","status":2},"liveRoom":{"status":2}}}"#,
            Room::Offline => r#"{"statusCode":0,"data":{"user":{"roomId":"0","id":"9","status":4}}}"#,
            Room::NotFound => r#"{"statusCode":19881007}"#,
            Room::Blocked => return (StatusCode::FORBIDDEN, "blocked").into_response(),
        };
        ([(header::CONTENT_TYPE, "application/json")], body).into_response()
    }

    async fn socket(upgrade: WebSocketUpgrade, State(fake): State<Arc<Fake>>) -> Response {
        upgrade.on_upgrade(move |ws| play(ws, fake))
    }

    async fn play(mut ws: WebSocket, fake: Arc<Fake>) {
        for frame in &fake.frames {
            if ws.send(Message::Binary(frame.clone().into())).await.is_err() {
                return;
            }
        }
        if fake.close_after {
            // Read what the client sent (heartbeat, enter-room) before closing; closing a socket with
            // unread data makes TCP reset the connection and the client would lose the frames above.
            let _ = tokio::time::timeout(Duration::from_millis(300), async { while ws.recv().await.is_some() {} }).await;
            let _ = ws.send(Message::Close(None)).await;
            let _ = tokio::time::timeout(Duration::from_millis(500), ws.recv()).await;
            return;
        }
        while ws.recv().await.is_some() {}
        if let Some(tx) = fake.client_gone.lock().unwrap().take() {
            let _ = tx.send(());
        }
    }

    async fn start_fake(fake: Fake) -> TikTokAdapter {
        let fake = Arc::new(fake);
        let app = Router::new()
            .route("/", get(ttwid))
            .route("/api-live/user/room", get(room))
            .fallback(socket)
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        TikTokAdapter {
            endpoints: Some(Endpoints {
                web: format!("http://127.0.0.1:{port}/"),
                webcast: format!("http://127.0.0.1:{port}/webcast/"),
                ws: Some(format!("ws://127.0.0.1:{port}")),
            }),
            grace: Duration::from_millis(150),
        }
    }

    fn fake(room: Room, frames: Vec<Vec<u8>>, close_after: bool) -> Fake {
        Fake { room, frames, close_after, client_gone: std::sync::Mutex::new(None) }
    }

    fn message(kind: &str, payload: Vec<u8>) -> WebcastMessage {
        WebcastMessage { r#type: kind.into(), payload, ..Default::default() }
    }

    fn frame(messages: Vec<WebcastMessage>) -> Vec<u8> {
        let response = WebcastResponse { messages, ..Default::default() };
        WebcastPushFrame { payload_type: "msg".into(), payload: response.encode_to_vec(), ..Default::default() }.encode_to_vec()
    }

    fn who(name: &str) -> Option<UserIdentity> {
        Some(UserIdentity { unique_id: name.into(), nickname: format!("Nick {name}"), user_id: 7, ..Default::default() })
    }

    fn common(id: i64) -> Option<CommonMessageData> {
        Some(CommonMessageData { msg_id: id, ..Default::default() })
    }

    fn scripted_frames() -> Vec<Vec<u8>> {
        let chat = WebcastChatMessage { user: who("amy"), comment: "hello".into(), common: common(1), ..Default::default() };
        let gift = |end: i32, count: i32, id: i64| WebcastGiftMessage {
            user: who("bob"),
            gift_id: 5655,
            repeat_count: count,
            repeat_end: end,
            common: common(id),
            gift_details: Some(GiftDetails { gift_name: "Rose".into(), gift_type: 1, diamond_count: 1, ..Default::default() }),
            ..Default::default()
        };
        let like = WebcastLikeMessage { user: who("cat"), like_count: 4, total_like_count: 99, common: common(4), ..Default::default() };
        let social = |action: i64, id: i64| WebcastSocialMessage { user: who("dan"), action, common: common(id), ..Default::default() };
        let join = WebcastMemberMessage { user: who("gus"), action: 1, common: common(7), ..Default::default() };
        let end = WebcastControlMessage { action: 3, common: common(8), ..Default::default() };
        let no_name = WebcastChatMessage { user: who(""), comment: "ghost".into(), ..Default::default() };
        vec![
            frame(vec![message("WebcastChatMessage", chat.encode_to_vec())]),
            frame(vec![
                message("WebcastGiftMessage", gift(0, 2, 2).encode_to_vec()), // streak still running: not reported
                message("WebcastGiftMessage", gift(1, 3, 3).encode_to_vec()),
            ]),
            frame(vec![message("WebcastLikeMessage", like.encode_to_vec())]),
            frame(vec![
                message("WebcastSocialMessage", social(1, 5).encode_to_vec()), // follow
                message("WebcastSocialMessage", social(3, 6).encode_to_vec()), // share
                message("WebcastSocialMessage", social(99, 9).encode_to_vec()), // unrecognised
            ]),
            frame(vec![message("WebcastMemberMessage", join.encode_to_vec())]),
            frame(vec![message("WebcastChatMessage", no_name.encode_to_vec())]),
            frame(vec![message("WebcastChatMessage", vec![0xff, 0xff, 0xff])]), // malformed payload
            frame(vec![message("WebcastControlMessage", end.encode_to_vec())]),
        ]
    }

    fn link() -> (ConnectorLink, mpsc::Receiver<LiveEvent>, Arc<LinkCounters>, Arc<AtomicU32>) {
        let (tx, rx) = mpsc::channel(64);
        let counters = Arc::new(LinkCounters::default());
        let connected = Arc::new(AtomicU32::new(0));
        let c = connected.clone();
        let link = ConnectorLink::new(tx, Arc::new(move || { c.fetch_add(1, Ordering::SeqCst); }), counters.clone(), EventLimits::default());
        (link, rx, counters, connected)
    }

    #[tokio::test]
    async fn real_protobuf_frames_become_normalised_events_and_a_closed_socket_ends_the_session() {
        let adapter = start_fake(fake(Room::Live, scripted_frames(), true)).await;
        let (link, mut rx, counters, connected) = link();
        let outcome = tokio::time::timeout(Duration::from_secs(10), adapter.run("amy", link)).await.expect("must end promptly");
        let error = outcome.unwrap_err();
        assert_eq!(error.retry_policy(), RetryPolicy::Normal);
        assert_eq!(connected.load(Ordering::SeqCst), 1, "connected is reported exactly once");

        let mut events = Vec::new();
        while let Ok(e) = rx.try_recv() {
            events.push(e);
        }
        let kinds: Vec<_> = events.iter().map(|e| e.kind.name()).collect();
        assert_eq!(kinds, vec!["chat", "gift", "like", "follow", "share", "join", "room_status"]);
        assert!(matches!(&events[1].kind, EventKind::Gift(p) if p.count == 3 && p.diamond_value == Some(3) && p.gift_id == Some(5655)));
        assert_eq!(events[0].dedup_key.as_deref(), Some("1"));
        assert_eq!(events[0].user.as_ref().unwrap().username, "amy");
        assert!(events.iter().all(|e| e.source == crate::core::event::EventSource::TikTok));

        let stats = counters.snapshot();
        assert_eq!(stats.emitted, 7);
        assert_eq!(stats.unmapped, 1, "the social message with an unknown action is counted, not guessed");
        assert_eq!(stats.invalid, 1, "the chat without a username is counted, not shown");
    }

    #[tokio::test]
    async fn a_quiet_room_still_counts_as_connected_after_the_grace_period() {
        let adapter = start_fake(fake(Room::Live, vec![], false)).await;
        let (link, _rx, _counters, connected) = link();
        let attempt = tokio::time::timeout(Duration::from_millis(900), adapter.run("amy", link)).await;
        assert!(attempt.is_err(), "the session must still be running");
        assert_eq!(connected.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn dropping_the_future_closes_the_socket() {
        let (tx, gone) = oneshot::channel();
        let mut f = fake(Room::Live, vec![], false);
        f.client_gone = std::sync::Mutex::new(Some(tx));
        let adapter = start_fake(f).await;
        let (link, _rx, _c, _connected) = link();
        let attempt = tokio::time::timeout(Duration::from_millis(500), adapter.run("amy", link)).await;
        assert!(attempt.is_err());
        tokio::time::timeout(Duration::from_secs(3), gone)
            .await
            .expect("the server must see the socket close once the session is cancelled")
            .unwrap();
    }

    #[tokio::test]
    async fn lookup_failures_are_classified_for_the_supervisor() {
        let cases = [
            (Room::Offline, RetryPolicy::Slow, "not live"),
            (Room::NotFound, RetryPolicy::Never, "not found"),
            (Room::Blocked, RetryPolicy::Normal, "blocking"),
        ];
        for (room, policy, text) in cases {
            let adapter = start_fake(fake(room, vec![], true)).await;
            let (link, _rx, _c, connected) = link();
            let error = tokio::time::timeout(Duration::from_secs(10), adapter.run("amy", link)).await.unwrap().unwrap_err();
            assert_eq!(error.retry_policy(), policy, "{error}");
            assert!(error.to_string().contains(text), "{error}");
            assert_eq!(connected.load(Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn the_clients_own_reason_becomes_a_plain_sentence() {
        assert_eq!(humanize_reason("stale: no data for 180s, closing"), Some("TikTok sent nothing for 3 minutes"));
        assert_eq!(humanize_reason("server sent close frame: Some(CloseFrame { code: Normal })"), Some("TikTok closed the connection"));
        assert_eq!(humanize_reason("websocket read error error=reset"), Some("the network connection broke"));
        assert_eq!(humanize_reason("something unrelated"), None);
    }

    #[tokio::test]
    async fn a_server_close_is_explained_in_the_error_when_logging_is_installed() {
        crate::core::diagnostics::install_tracing();
        let adapter = start_fake(fake(Room::Live, scripted_frames(), true)).await;
        let (link, _rx, _c, _connected) = link();
        let error = tokio::time::timeout(Duration::from_secs(10), adapter.run("amy", link)).await.unwrap().unwrap_err();
        assert!(error.to_string().contains("TikTok closed the connection"), "{error}");
    }

    #[test]
    fn client_errors_map_to_retry_policies() {
        assert_eq!(classify(&TikTokLiveError::UserNotFound("x".into())).retry_policy(), RetryPolicy::Never);
        assert_eq!(classify(&TikTokLiveError::AgeRestricted("x".into())).retry_policy(), RetryPolicy::Never);
        assert_eq!(classify(&TikTokLiveError::SessionRequired("x".into())).retry_policy(), RetryPolicy::Never);
        assert_eq!(classify(&TikTokLiveError::HostNotOnline("x".into())).retry_policy(), RetryPolicy::Slow);
        assert_eq!(classify(&TikTokLiveError::TikTokBlocked("x".into())).retry_policy(), RetryPolicy::Normal);
        assert_eq!(classify(&TikTokLiveError::DeviceBlocked).retry_policy(), RetryPolicy::Normal);
        assert_eq!(classify(&TikTokLiveError::ConnectionClosed).retry_policy(), RetryPolicy::Normal);
        assert_eq!(classify(&TikTokLiveError::ApiError(5)).retry_policy(), RetryPolicy::Normal);
        assert_eq!(classify(&TikTokLiveError::RoomIdMissing).retry_policy(), RetryPolicy::Normal);
    }
}
