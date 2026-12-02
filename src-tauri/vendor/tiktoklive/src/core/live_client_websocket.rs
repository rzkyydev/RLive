//! RLIVE PATCHED. Differences from upstream 0.0.19 (see ../RLIVE_PATCHES.md):
//! - `run` is one inline future (read + heartbeat + idle watchdog); dropping it stops everything.
//! - a closed stream, read error, failed heartbeat or 120 s of silence ends `run` with an error
//!   instead of leaving a task spinning forever.
//! - a panic while handling one message is contained and the message is skipped.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use futures_util::{Sink, SinkExt, StreamExt};
use log::{error, info};
use protobuf::Message;
use tokio::time::{interval, timeout, Duration, Instant};
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::{connect_async, tungstenite::protocol::Message as WsMessage};

use crate::core::live_client::TikTokLiveClient;
use crate::core::live_client_mapper::TikTokLiveMessageMapper;
use crate::data::live_common::ConnectionState::{CONNECTED, DISCONNECTED};
use crate::errors::LibError;
use crate::generated::events::{TikTokConnectedEvent, TikTokDisconnectedEvent, TikTokLiveEvent};
use crate::generated::messages::webcast::{WebcastPushFrame, WebcastResponse};
use crate::http::http_data::LiveConnectionDataResponse;

/// No inbound frame (of any kind) for this long means the connection is considered dead.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const HEARTBEAT_EVERY: Duration = Duration::from_secs(9);
const HEARTBEAT_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const HEARTBEAT_FRAME: [u8; 4] = [0x3a, 0x02, 0x68, 0x62];

pub struct TikTokLiveWebsocketClient {
    pub(crate) message_mapper: TikTokLiveMessageMapper,
}

impl TikTokLiveWebsocketClient {
    pub fn new(message_mapper: TikTokLiveMessageMapper) -> Self {
        TikTokLiveWebsocketClient { message_mapper }
    }

    /// Connects and processes frames until the connection ends. Always returns an error
    /// describing why it ended (a live connection never "completes" successfully).
    pub async fn run(
        &self,
        response: LiveConnectionDataResponse,
        client: Arc<TikTokLiveClient>,
    ) -> Result<(), LibError> {
        let connect_timeout = response.web_socket_timeout.max(Duration::from_secs(1));
        let host = response.web_socket_url.host_str().ok_or(LibError::InvalidHost)?;

        let request = Request::builder()
            .method("GET")
            .uri(response.web_socket_url.to_string())
            .header("Host", host)
            .header("Upgrade", "websocket")
            .header("Connection", "keep-alive")
            .header("Cache-Control", "max-age=0")
            .header("Accept", "text/html,application/json,application/protobuf")
            .header("Sec-Websocket-Key", "asd")
            .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/89.0.4389.90 Safari/537.36")
            .header("Referer", "https://www.tiktok.com/")
            .header("Origin", "https://www.tiktok.com")
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Accept-Encoding", "gzip, deflate")
            .header("Cookie", response.web_socket_cookies)
            .header("Sec-Websocket-Version", "13")
            .body(())
            .map_err(|_| LibError::ParamsError)?;

        // The upstream timeout setting was read but never applied; a hanging handshake would block forever.
        let (ws_stream, _) = match timeout(connect_timeout, connect_async(request)).await {
            Ok(Ok(connected)) => connected,
            _ => return Err(LibError::WebSocketConnectFailed),
        };
        let (mut write, mut read) = ws_stream.split();

        client.set_connection_state(CONNECTED);
        client.publish_event(TikTokLiveEvent::OnConnected(TikTokConnectedEvent {}));
        info!("Websocket connected");

        let mut heartbeat = interval(HEARTBEAT_EVERY);
        let idle = tokio::time::sleep(IDLE_TIMEOUT);
        tokio::pin!(idle);

        let result = loop {
            tokio::select! {
                next = read.next() => match next {
                    None => break Err(LibError::ConnectionClosed),
                    Some(Err(_)) => break Err(LibError::WebSocketReadFailed),
                    Some(Ok(message)) => {
                        idle.as_mut().reset(Instant::now() + IDLE_TIMEOUT);
                        match message {
                            WsMessage::Binary(buffer) => self.handle_frame(&buffer, &mut write, &client).await,
                            WsMessage::Close(_) => break Err(LibError::ConnectionClosed),
                            _ => {}
                        }
                    }
                },
                _ = heartbeat.tick() => {
                    let sent = timeout(HEARTBEAT_SEND_TIMEOUT, write.send(WsMessage::Binary(HEARTBEAT_FRAME.to_vec()))).await;
                    if !matches!(sent, Ok(Ok(_))) {
                        break Err(LibError::HeartbeatFailed);
                    }
                },
                _ = &mut idle => break Err(LibError::ConnectionIdle),
            }
        };

        client.set_connection_state(DISCONNECTED);
        client.publish_event(TikTokLiveEvent::OnDisconnected(TikTokDisconnectedEvent {}));
        result
    }

    async fn handle_frame<W>(&self, buffer: &[u8], write: &mut W, client: &TikTokLiveClient)
    where
        W: Sink<WsMessage> + Unpin,
    {
        let push_frame = match WebcastPushFrame::parse_from_bytes(buffer) {
            Ok(frame) => frame,
            Err(_) => return,
        };
        let webcast_response = match WebcastResponse::parse_from_bytes(push_frame.Payload.as_slice()) {
            Ok(response) => response,
            Err(_) => return,
        };

        if webcast_response.needsAck {
            let mut ack = WebcastPushFrame::new();
            ack.PayloadType = "ack".to_string();
            ack.LogId = push_frame.LogId;
            ack.Payload = webcast_response.internalExt.clone().into_bytes();
            if let Ok(bytes) = ack.write_to_bytes() {
                // A failed ack means the connection is probably dead; the read side will notice.
                let _ = write.send(WsMessage::Binary(bytes)).await;
            }
        }

        let handled = catch_unwind(AssertUnwindSafe(|| {
            self.message_mapper.handle_webcast_response(webcast_response, client);
        }));
        if handled.is_err() {
            error!("a message handler panicked; the message was skipped");
        }
    }
}
