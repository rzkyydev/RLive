# Local patches to `tiktoklive` 0.0.19

Upstream: https://github.com/jwdeveloper/TikTokLiveRust (MIT OR Apache-2.0, see license.txt).
This is an **unofficial, reverse-engineered** client. It is vendored because upstream cannot be
used safely as-is. Every change is marked `RLIVE PATCH` or described here.

| Problem in upstream 0.0.19 | Patch |
|---|---|
| `connect()` consumed the client and spawned detached tasks with no way to stop them; `disconnect()` flipped a flag on a different object | `connect()` now runs the websocket loop inline and returns when the connection ends; dropping the future stops everything |
| When the socket closed, the read loop kept polling the finished stream and spun (busy loop) | Closed stream, read error, failed heartbeat or 120 s without any frame end `run` with an error |
| Connection end was never reported | `OnDisconnected` is published and the end reason is returned as `LibError` (`ConnectionClosed`, `ConnectionIdle`, `WebSocketReadFailed`, `HeartbeatFailed`) |
| Event handlers were plain `fn` pointers (no captured state) | `Arc<dyn Fn + Send + Sync>` |
| `.unwrap()` on protobuf parsing of network data inside the mapper (a malformed message panicked the task) | Each message is handled inside `catch_unwind` and skipped on panic |
| Every frame cloned the whole response into an `OnWebsocketResponse` event; a debug `println!("XD")` helper | Removed |
| Unused/heavy dependencies (`env_logger`, `protobuf-codegen`, `protoc-bin-vendored`, tokio `full`), a `main.rs` demo binary | Removed / trimmed |
| `.unwrap()` on HTTP results and on the signing service's JSON: no internet, DNS failure, timeout or an error reply from the signing service **panicked** (found by `live_probe` with no network) | Return `HttpRequestFailed` / `UrlSigningFailed` |
| The websocket handshake had no timeout (the timeout setting was never applied) | Handshake limited to the configured HTTP timeout (RLive sets 10 s) |
| (new) tests can bypass HTTP/signing | `TikTokLiveClient::connect_with_data` |

Not changed (known limitations):
- Signing goes through the third-party **EulerStream** sign server (`tiktok.eulerstream.com`); free use is
  heavily rate limited and the request format is whatever upstream implements. Not verified against the
  current service.
- Old `reqwest 0.11` / `tokio-tungstenite 0.16` dependencies.
- `print_logs` / `reconnect_on_fail` settings are ignored by upstream; reconnecting is done by RLive.
