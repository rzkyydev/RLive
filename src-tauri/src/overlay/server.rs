//! The local HTTP + WebSocket server behind the overlay URLs.
//!
//! - `GET /overlay/chat?token=...` and `GET /overlay/alerts?token=...` serve the pages OBS loads.
//! - `GET /ws/{chat|alerts|custom}?token=...` is the WebSocket those pages (or your own) connect to.
//! Nothing else is served. Requests without the right token, `Host` or `Origin` get 403.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, RawQuery, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use tokio::net::TcpListener;
use tokio::sync::{broadcast::error::RecvError, watch};
use tokio::task::JoinHandle;

use super::hub::{ClientGuard, OverlayHub};
use super::message::{Channel, Outgoing};

const CHAT_PAGE: &str = include_str!("../../../public/overlays/chat/index.html");
const ALERTS_PAGE: &str = include_str!("../../../public/overlays/alerts/index.html");

const PAGE_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
                        img-src https: data:; connect-src ws://127.0.0.1:* ws://localhost:*";
const PING_EVERY: Duration = Duration::from_secs(25);
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_TIMEOUT: Duration = Duration::from_secs(3);
/// Overlay pages only ever send pongs and close frames.
const MAX_INCOMING_BYTES: usize = 1024;

#[derive(Clone)]
struct Ctx {
    hub: Arc<OverlayHub>,
    port: u16,
    shutdown: watch::Receiver<bool>,
}

struct Running {
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}

pub struct OverlayServer {
    hub: Arc<OverlayHub>,
    running: tokio::sync::Mutex<Option<Running>>,
}

impl OverlayServer {
    pub fn new(hub: Arc<OverlayHub>) -> Arc<Self> {
        Arc::new(Self { hub, running: tokio::sync::Mutex::new(None) })
    }

    pub fn hub(&self) -> &Arc<OverlayHub> {
        &self.hub
    }

    /// Starts listening on `127.0.0.1:port` (0 = any free port) and returns the port in use.
    /// The new port is bound *before* the old server is stopped, so a taken port changes nothing.
    pub async fn start(&self, port: u16) -> Result<u16, String> {
        let mut slot = self.running.lock().await;
        if self.hub.read_config().token.is_empty() {
            let message = "The overlay access token is missing, so the overlay server is off.".to_string();
            self.hub.set_running(false, port, Some(message.clone()));
            return Err(message);
        }
        let listener = match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await {
            Ok(listener) => listener,
            Err(e) => {
                let message = format!("Port {port} could not be opened ({e}). Choose another port in Overlay Studio.");
                if slot.is_none() {
                    self.hub.set_running(false, port, Some(message.clone()));
                }
                return Err(message);
            }
        };
        let actual = listener.local_addr().map(|a| a.port()).map_err(|e| e.to_string())?;

        if let Some(old) = slot.take() {
            Self::stop_running(old).await;
        }
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let ctx = Ctx { hub: self.hub.clone(), port: actual, shutdown: shutdown_rx.clone() };
        let app = Router::new()
            .route("/overlay/{kind}", get(page))
            .route("/ws/{kind}", get(socket))
            .with_state(ctx);
        let hub = self.hub.clone();
        let mut stop = shutdown_rx;
        let task = tokio::spawn(async move {
            let served = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = stop.wait_for(|v| *v).await;
                })
                .await;
            if let Err(e) = served {
                hub.set_running(false, actual, Some(format!("The overlay server stopped: {e}")));
            }
        });
        *slot = Some(Running { shutdown: shutdown_tx, task });
        self.hub.set_running(true, actual, None);
        Ok(actual)
    }

    pub async fn stop(&self) {
        let mut slot = self.running.lock().await;
        if let Some(old) = slot.take() {
            Self::stop_running(old).await;
        }
        let port = self.hub.status().port;
        self.hub.set_running(false, port, None);
    }

    async fn stop_running(running: Running) {
        running.shutdown.send_replace(true);
        let mut task = running.task;
        if tokio::time::timeout(STOP_TIMEOUT, &mut task).await.is_err() {
            task.abort();
        }
    }
}

fn host_ok(headers: &HeaderMap, port: u16) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else { return false };
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

/// A page's own origin is the server; a request from any other website carries a different one.
fn origin_ok(headers: &HeaderMap, port: u16) -> bool {
    match headers.get(header::ORIGIN) {
        None => true,
        Some(origin) => {
            let origin = origin.to_str().unwrap_or_default();
            origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}")
        }
    }
}

fn query_token(query: &Option<String>) -> &str {
    query
        .as_deref()
        .and_then(|q| q.split('&').find_map(|pair| pair.strip_prefix("token=")))
        .unwrap_or("")
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], text).into_response()
}

async fn page(State(ctx): State<Ctx>, Path(kind): Path<String>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    if !host_ok(&headers, ctx.port) || !ctx.hub.token_matches(query_token(&query)) {
        return plain(StatusCode::FORBIDDEN, "Forbidden");
    }
    let html = match Channel::parse(&kind) {
        Some(Channel::Chat) => CHAT_PAGE,
        Some(Channel::Alerts) => ALERTS_PAGE,
        _ => return plain(StatusCode::NOT_FOUND, "Not found"),
    };
    let mut response = html.into_response();
    let h = response.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(PAGE_CSP));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

async fn socket(
    State(ctx): State<Ctx>,
    Path(kind): Path<String>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !host_ok(&headers, ctx.port) || !origin_ok(&headers, ctx.port) || !ctx.hub.token_matches(query_token(&query)) {
        return plain(StatusCode::FORBIDDEN, "Forbidden");
    }
    let Some(channel) = Channel::parse(&kind) else { return plain(StatusCode::NOT_FOUND, "Not found") };
    let Some(guard) = ctx.hub.try_add_client(channel) else {
        return plain(StatusCode::SERVICE_UNAVAILABLE, "Too many overlay connections");
    };
    upgrade
        .max_message_size(MAX_INCOMING_BYTES)
        .max_frame_size(MAX_INCOMING_BYTES)
        .on_upgrade(move |socket| client_loop(socket, ctx, channel, guard))
}

async fn send(socket: &mut WebSocket, message: Message) -> bool {
    matches!(tokio::time::timeout(SEND_TIMEOUT, socket.send(message)).await, Ok(Ok(())))
}

async fn client_loop(mut socket: WebSocket, ctx: Ctx, channel: Channel, _guard: ClientGuard) {
    let mut frames = ctx.hub.subscribe();
    let mut epoch = ctx.hub.subscribe_epoch();
    let mut shutdown = ctx.shutdown.clone();

    let hello = Outgoing::Hello { overlay: channel.name(), config: ctx.hub.read_config().client_config(channel) };
    if !send(&mut socket, Message::Text(hello.to_json().into())).await {
        return;
    }

    let mut ping = tokio::time::interval(PING_EVERY);
    ping.tick().await; // the first tick is immediate
    loop {
        tokio::select! {
            frame = frames.recv() => match frame {
                Ok(frame) if frame.channel == channel => {
                    if !send(&mut socket, Message::Text(frame.json.clone().into())).await {
                        break;
                    }
                }
                Ok(_) => {}
                // This page was too slow and missed some messages; it simply continues.
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                Some(Ok(_)) => {}
            },
            _ = ping.tick() => {
                if !send(&mut socket, Message::Ping(Vec::new().into())).await {
                    break;
                }
            },
            _ = epoch.changed() => break, // the access token was replaced
            _ = shutdown.changed() => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::config::OverlayConfig;
    use crate::overlay::hub::MAX_CLIENTS;
    use crate::overlay::OverlayPort;
    use futures_util::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::Message as WsMessage;
    use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

    type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

    async fn start() -> (Arc<OverlayServer>, u16, String) {
        let mut config = OverlayConfig::default();
        config.validate();
        let token = config.token.clone();
        let server = OverlayServer::new(OverlayHub::new(config));
        let port = server.start(0).await.unwrap();
        (server, port, token)
    }

    /// Returns (status code, headers, body).
    async fn http_get(port: u16, path: &str, host: Option<&str>) -> (u16, String, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let host = host.map(str::to_string).unwrap_or_else(|| format!("127.0.0.1:{port}"));
        let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8_lossy(&raw).to_string();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, head.to_lowercase(), body.to_string())
    }

    /// The client library always writes its own `Host`, so `_host` is ignored here; use
    /// `raw_handshake_status` to test a forged `Host`.
    async fn ws_connect(port: u16, kind: &str, token: &str, origin: Option<&str>, _host: Option<&str>) -> Result<Client, String> {
        let mut request = format!("ws://127.0.0.1:{port}/ws/{kind}?token={token}").into_client_request().unwrap();
        if let Some(origin) = origin {
            request.headers_mut().insert("Origin", origin.parse().unwrap());
        }
        connect_async(request).await.map(|(ws, _)| ws).map_err(|e| e.to_string())
    }

    /// Sends a hand-written WebSocket upgrade request and returns the HTTP status of the reply.
    async fn raw_handshake_status(port: u16, kind: &str, token: &str, host: &str) -> u16 {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let request = format!(
            "GET /ws/{kind}?token={token} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut buffer = vec![0u8; 1024];
        let read = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buffer)).await.unwrap().unwrap();
        String::from_utf8_lossy(&buffer[..read]).split_whitespace().nth(1).unwrap().parse().unwrap()
    }

    async fn next_text(ws: &mut Client) -> String {
        loop {
            match tokio::time::timeout(Duration::from_secs(2), ws.next()).await.expect("timed out waiting for a frame") {
                Some(Ok(WsMessage::Text(t))) => return t,
                Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => continue,
                other => panic!("expected a text frame, got {other:?}"),
            }
        }
    }

    async fn nothing_arrives(ws: &mut Client) -> bool {
        tokio::time::timeout(Duration::from_millis(250), ws.next()).await.is_err()
    }

    #[tokio::test]
    async fn pages_need_the_token_and_a_loopback_host_and_nothing_else_is_served() {
        let (server, port, token) = start().await;
        let (status, headers, body) = http_get(port, &format!("/overlay/chat?token={token}"), None).await;
        assert_eq!(status, 200);
        assert!(headers.contains("content-security-policy") && headers.contains("no-store") && headers.contains("nosniff"));
        assert!(body.contains("/ws/chat"));
        assert_eq!(http_get(port, &format!("/overlay/alerts?token={token}"), None).await.0, 200);

        assert_eq!(http_get(port, "/overlay/chat", None).await.0, 403, "no token");
        assert_eq!(http_get(port, "/overlay/chat?token=wrong", None).await.0, 403, "wrong token");
        assert_eq!(http_get(port, &format!("/overlay/chat?token={token}"), Some("evil.example")).await.0, 403, "DNS rebinding host");
        assert_eq!(http_get(port, &format!("/overlay/chat?token={token}"), Some("localhost:1")).await.0, 403, "wrong port in host");
        assert_eq!(http_get(port, &format!("/overlay/custom?token={token}"), None).await.0, 404, "custom has no page");
        assert_eq!(http_get(port, &format!("/overlay/nope?token={token}"), None).await.0, 404);
        assert_eq!(http_get(port, &format!("/overlay/..%2F..%2Fsecret?token={token}"), None).await.0, 404);
        assert_eq!(http_get(port, "/", None).await.0, 404);
        assert_eq!(http_get(port, "/config.json", None).await.0, 404);
        server.stop().await;
    }

    #[tokio::test]
    async fn websockets_need_token_host_and_a_same_origin_or_no_origin() {
        let (server, port, token) = start().await;
        assert!(ws_connect(port, "chat", &token, None, None).await.is_ok());
        assert!(ws_connect(port, "chat", &token, Some(&format!("http://127.0.0.1:{port}")), None).await.is_ok());
        assert!(ws_connect(port, "chat", &token, Some(&format!("http://localhost:{port}")), None).await.is_ok());

        let wrong = "0".repeat(32);
        assert!(ws_connect(port, "chat", &wrong, None, None).await.is_err(), "wrong token");
        assert!(ws_connect(port, "chat", "", None, None).await.is_err(), "empty token");
        assert!(ws_connect(port, "chat", &token, Some("https://evil.example"), None).await.is_err(), "another website");
        assert!(ws_connect(port, "chat", &token, Some("null"), None).await.is_err(), "sandboxed page");
        let good_host = format!("127.0.0.1:{port}");
        assert_eq!(raw_handshake_status(port, "chat", &token, &good_host).await, 101);
        assert_eq!(raw_handshake_status(port, "chat", &token, "evil.example").await, 403, "forged Host (DNS rebinding)");
        assert_eq!(raw_handshake_status(port, "chat", &token, "127.0.0.1:1").await, 403, "wrong port in Host");
        assert!(ws_connect(port, "admin", &token, None, None).await.is_err(), "unknown channel");
        server.stop().await;
    }

    #[tokio::test]
    async fn hello_then_messages_reach_only_their_own_channel_and_config_updates_are_pushed() {
        let (server, port, token) = start().await;
        let hub = server.hub().clone();
        let mut chat = ws_connect(port, "chat", &token, None, None).await.unwrap();
        let mut alerts = ws_connect(port, "alerts", &token, None, None).await.unwrap();

        let hello = next_text(&mut chat).await;
        assert!(hello.contains(r#""type":"hello""#) && hello.contains(r#""overlay":"chat""#) && hello.contains("font_family"), "{hello}");
        assert!(!hello.contains(&token), "the secret must not be echoed to pages");
        assert!(next_text(&mut alerts).await.contains(r#""overlay":"alerts""#));

        let message = Outgoing::Chat { id: "e1".into(), user: "amy".into(), nickname: "Amy".into(), avatar: None, text: "hi".into() };
        assert_eq!(hub.publish(Channel::Chat, &message), 1);
        assert!(next_text(&mut chat).await.contains(r#""type":"chat""#));
        assert!(nothing_arrives(&mut alerts).await, "alerts page must not receive chat");

        assert_eq!(hub.show_alert("Amy", "followed").unwrap(), 1);
        assert!(next_text(&mut alerts).await.contains(r#""kind":"custom""#));

        let mut changed = hub.config();
        changed.chat.style.font_size = 40;
        hub.set_config(changed);
        let update = next_text(&mut chat).await;
        assert!(update.contains(r#""type":"config""#) && update.contains(r#""font_size":40"#), "{update}");
        assert!(next_text(&mut alerts).await.contains(r#""type":"config""#));
        server.stop().await;
    }

    #[tokio::test]
    async fn replacing_the_token_disconnects_old_pages_and_old_urls_stop_working() {
        let (server, port, token) = start().await;
        let hub = server.hub().clone();
        let mut chat = ws_connect(port, "chat", &token, None, None).await.unwrap();
        next_text(&mut chat).await;

        let mut changed = hub.config();
        changed.token = "f".repeat(32);
        hub.set_config(changed);

        let ended = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match chat.next().await {
                    None | Some(Err(_)) | Some(Ok(WsMessage::Close(_))) => return true,
                    Some(Ok(_)) => continue,
                }
            }
        })
        .await;
        assert_eq!(ended, Ok(true), "the page must be disconnected");
        assert!(ws_connect(port, "chat", &token, None, None).await.is_err());
        assert!(ws_connect(port, "chat", &"f".repeat(32), None, None).await.is_ok());
        assert_eq!(http_get(port, &format!("/overlay/chat?token={token}"), None).await.0, 403);
        server.stop().await;
    }

    #[tokio::test]
    async fn the_number_of_connections_is_capped_and_slots_are_freed() {
        let (server, port, token) = start().await;
        let mut open = Vec::new();
        for _ in 0..MAX_CLIENTS {
            open.push(ws_connect(port, "custom", &token, None, None).await.unwrap());
        }
        assert!(ws_connect(port, "custom", &token, None, None).await.is_err(), "over the cap");
        assert_eq!(server.hub().status().custom_clients, MAX_CLIENTS);
        drop(open.pop());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(ws_connect(port, "custom", &token, None, None).await.is_ok(), "a freed slot can be reused");
        server.stop().await;
    }

    #[tokio::test]
    async fn a_taken_port_is_reported_and_never_stops_the_working_server() {
        let (server, port, token) = start().await;
        let blocker = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let taken = blocker.local_addr().unwrap().port();

        let error = server.start(taken).await.unwrap_err();
        assert!(error.contains(&taken.to_string()), "{error}");
        assert!(server.hub().status().running, "the old server keeps running");
        assert_eq!(http_get(port, &format!("/overlay/chat?token={token}"), None).await.0, 200);

        // Moving to a free port works and releases the old one.
        let new_port = server.start(0).await.unwrap();
        assert_ne!(new_port, port);
        assert_eq!(http_get(new_port, &format!("/overlay/chat?token={token}"), None).await.0, 200);
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err(), "the old port must be closed");
        assert_eq!(server.hub().status().port, new_port);
        server.stop().await;
        assert!(!server.hub().status().running);
    }

    #[tokio::test]
    async fn a_busy_port_at_startup_is_visible_in_the_status() {
        let blocker = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let taken = blocker.local_addr().unwrap().port();
        let mut config = OverlayConfig::default();
        config.validate();
        let server = OverlayServer::new(OverlayHub::new(config));
        assert!(server.start(taken).await.is_err());
        let status = server.hub().status();
        assert!(!status.running);
        assert!(status.error.unwrap().contains("could not be opened"));
        assert!(server.hub().show_alert("a", "b").is_err(), "interaction actions must fail clearly while the server is off");
    }

    #[tokio::test]
    async fn actions_report_how_many_overlays_received_them() {
        let (server, port, token) = start().await;
        let hub = server.hub().clone();
        assert_eq!(hub.show_alert("a", "b"), Ok(0), "running, but no overlay is connected");
        assert_eq!(hub.send_message("x"), Ok(0));
        let mut custom = ws_connect(port, "custom", &token, None, None).await.unwrap();
        next_text(&mut custom).await;
        assert_eq!(hub.send_message("hello"), Ok(1));
        assert_eq!(next_text(&mut custom).await, r#"{"type":"message","text":"hello"}"#);
        server.stop().await;
    }

    /// Regression: trimming the chat stack used a fade-out that removed the element later, so the
    /// `while (too many)` loop never ended and the overlay froze on the first message over the limit.
    #[test]
    fn the_chat_page_trims_old_messages_immediately() {
        assert!(CHAT_PAGE.contains("stack.firstElementChild.remove()"));
        assert!(!CHAT_PAGE.contains("leave(stack.firstElementChild"), "a deferred removal inside the trimming loop never terminates");
    }

    #[test]
    fn the_pages_never_build_html_from_message_text() {
        for (name, page) in [("chat", CHAT_PAGE), ("alerts", ALERTS_PAGE)] {
            for forbidden in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "eval(", "new Function"] {
                assert!(!page.contains(forbidden), "{name} page uses {forbidden}");
            }
            assert!(page.contains("textContent"), "{name} must render text with textContent");
        }
    }
}
