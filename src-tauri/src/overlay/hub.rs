//! The hub: configuration, client bookkeeping and the broadcast that overlay connections read from.

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard};

use serde::Serialize;
use tokio::sync::{broadcast, watch};

use super::config::OverlayConfig;
use super::message::{Channel, Outgoing};
use super::OverlayPort;

/// More simultaneous overlay connections than OBS scenes could reasonably need.
pub const MAX_CLIENTS: usize = 20;
const BROADCAST_CAPACITY: usize = 256;

#[derive(Debug)]
pub struct Frame {
    pub channel: Channel,
    pub json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OverlayStatus {
    pub running: bool,
    pub port: u16,
    /// Why the server is not running (for example the port is taken).
    pub error: Option<String>,
    pub chat_clients: usize,
    pub alerts_clients: usize,
    pub custom_clients: usize,
}

pub struct OverlayHub {
    tx: broadcast::Sender<Arc<Frame>>,
    config: RwLock<OverlayConfig>,
    clients: [AtomicUsize; 3],
    running: AtomicBool,
    port: AtomicU16,
    error: Mutex<Option<String>>,
    status: watch::Sender<OverlayStatus>,
    /// Bumped when the token changes; connections close themselves.
    epoch: watch::Sender<u64>,
}

/// Counts one connected overlay page; dropping it frees the slot.
pub struct ClientGuard {
    hub: Arc<OverlayHub>,
    channel: Channel,
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.hub.clients[self.channel.index()].fetch_sub(1, Ordering::SeqCst);
        self.hub.refresh_status();
    }
}

impl OverlayHub {
    pub fn new(config: OverlayConfig) -> Arc<Self> {
        let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
        let port = config.port;
        let hub = Arc::new(Self {
            tx,
            config: RwLock::new(config),
            clients: [AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)],
            running: AtomicBool::new(false),
            port: AtomicU16::new(port),
            error: Mutex::new(None),
            status: watch::channel(OverlayStatus {
                running: false,
                port,
                error: None,
                chat_clients: 0,
                alerts_clients: 0,
                custom_clients: 0,
            })
            .0,
            epoch: watch::channel(0).0,
        });
        hub.refresh_status();
        hub
    }

    pub fn read_config(&self) -> RwLockReadGuard<'_, OverlayConfig> {
        self.config.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn config(&self) -> OverlayConfig {
        self.read_config().clone()
    }

    /// Stores a new config and tells connected pages. If the token changed, every connection is closed.
    pub fn set_config(&self, new: OverlayConfig) {
        let token_changed = {
            let mut guard = self.config.write().unwrap_or_else(|e| e.into_inner());
            let changed = guard.token != new.token;
            *guard = new;
            changed
        };
        if token_changed {
            self.epoch.send_modify(|v| *v += 1);
        }
        for channel in [Channel::Chat, Channel::Alerts] {
            let config = self.read_config().client_config(channel);
            self.publish(channel, &Outgoing::Config { config });
        }
    }

    pub fn token_matches(&self, candidate: &str) -> bool {
        let guard = self.read_config();
        let token = guard.token.as_bytes();
        if token.is_empty() || token.len() != candidate.len() {
            return false;
        }
        // Compare every byte so the time taken does not reveal how much matched.
        token.iter().zip(candidate.as_bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }

    /// Sends a message to every page on `channel`. Returns how many pages are connected on it.
    pub fn publish(&self, channel: Channel, message: &Outgoing) -> usize {
        let connected = self.clients[channel.index()].load(Ordering::SeqCst);
        if connected > 0 {
            // An error only means no receiver is listening right now.
            let _ = self.tx.send(Arc::new(Frame { channel, json: message.to_json() }));
        }
        connected
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Frame>> {
        self.tx.subscribe()
    }

    pub fn subscribe_epoch(&self) -> watch::Receiver<u64> {
        self.epoch.subscribe()
    }

    /// Reserves a connection slot, or `None` if too many pages are connected.
    pub fn try_add_client(self: &Arc<Self>, channel: Channel) -> Option<ClientGuard> {
        let total: usize = self.clients.iter().map(|c| c.load(Ordering::SeqCst)).sum();
        if total >= MAX_CLIENTS {
            return None;
        }
        self.clients[channel.index()].fetch_add(1, Ordering::SeqCst);
        self.refresh_status();
        Some(ClientGuard { hub: self.clone(), channel })
    }

    pub fn clients(&self, channel: Channel) -> usize {
        self.clients[channel.index()].load(Ordering::SeqCst)
    }

    pub fn set_running(&self, running: bool, port: u16, error: Option<String>) {
        self.running.store(running, Ordering::SeqCst);
        self.port.store(port, Ordering::SeqCst);
        *self.error.lock().unwrap_or_else(|e| e.into_inner()) = error;
        self.refresh_status();
    }

    pub fn status(&self) -> OverlayStatus {
        self.status.borrow().clone()
    }

    pub fn subscribe_status(&self) -> watch::Receiver<OverlayStatus> {
        self.status.subscribe()
    }

    fn refresh_status(&self) {
        let status = OverlayStatus {
            running: self.running.load(Ordering::SeqCst),
            port: self.port.load(Ordering::SeqCst),
            error: self.error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            chat_clients: self.clients(Channel::Chat),
            alerts_clients: self.clients(Channel::Alerts),
            custom_clients: self.clients(Channel::Custom),
        };
        self.status.send_if_modified(|current| {
            let changed = *current != status;
            *current = status;
            changed
        });
    }
}

impl OverlayPort for OverlayHub {
    fn show_alert(&self, title: &str, text: &str) -> Result<usize, String> {
        if !self.running.load(Ordering::SeqCst) {
            return Err("The overlay server is not running.".into());
        }
        let alert = Outgoing::Alert {
            id: format!("rule-{}", crate::overlay::router::next_alert_id()),
            kind: "custom",
            title: title.to_string(),
            text: text.to_string(),
            avatar: None,
        };
        Ok(self.publish(Channel::Alerts, &alert))
    }

    fn send_message(&self, text: &str) -> Result<usize, String> {
        if !self.running.load(Ordering::SeqCst) {
            return Err("The overlay server is not running.".into());
        }
        Ok(self.publish(Channel::Custom, &Outgoing::Message { text: text.to_string() }))
    }
}
