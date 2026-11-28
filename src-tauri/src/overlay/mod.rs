//! Overlays for OBS browser sources, served from a local-only HTTP/WebSocket server.
//!
//! ```text
//! event engine -> router (config decides what is shown) -> hub (broadcast) -> WebSocket -> overlay page
//! ```
//!
//! Security: the server binds to 127.0.0.1 only; every page and WebSocket needs the secret token
//! (a random value kept in `overlay.json`, shown in the Overlay Studio URLs); the `Host` header
//! must be the loopback address (DNS rebinding) and a browser `Origin`, if present, must be the
//! server itself (a website you visit cannot talk to it). Overlay pages render all text with
//! `textContent`, and the server sanitises text before sending it.

pub mod config;
pub mod hub;
pub mod message;
pub mod router;
pub mod server;

pub use hub::{OverlayHub, OverlayStatus};
pub use server::OverlayServer;

/// What the Interaction Center needs from the overlay layer (a fake in tests).
pub trait OverlayPort: Send + Sync {
    /// Shows an alert on the alerts overlay. Returns how many alert overlays received it.
    fn show_alert(&self, title: &str, text: &str) -> Result<usize, String>;
    /// Sends a text message to custom overlays (`/ws/custom`). Returns how many received it.
    fn send_message(&self, text: &str) -> Result<usize, String>;
}
