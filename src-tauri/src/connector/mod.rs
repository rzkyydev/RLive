//! Boundary between an event source (TikTok LIVE today, others later) and the event engine.
//!
//! A [`LiveConnector`] only knows how to open one connection and push normalised events through a
//! [`ConnectorLink`]. Everything about lifecycle (connect/disconnect, status, backoff, reconnect,
//! giving up) lives in [`supervisor::ConnectorSupervisor`] and is identical for every connector.

pub mod supervisor;
pub mod tiktok;

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde::Serialize;
use tokio::sync::mpsc;

use crate::core::event::{EventLimits, LiveEvent};

pub type ConnectorFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
    Failed,
}

/// What the dashboard shows. Cloned on every change, so it stays small.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConnectionState {
    pub status: ConnectionStatus,
    /// Username being connected to.
    pub target: Option<String>,
    /// Attempt number within the current session (1 = first try).
    pub attempt: u32,
    /// Last error or reason, in plain language.
    pub message: Option<String>,
    /// Delay before the next automatic attempt (only while reconnecting).
    pub retry_in_ms: Option<u64>,
    /// Unix ms when the current connection was established (only while connected).
    pub connected_at_ms: Option<u64>,
}

impl ConnectionState {
    pub fn disconnected() -> Self {
        Self {
            status: ConnectionStatus::Disconnected,
            target: None,
            attempt: 0,
            message: None,
            retry_in_ms: None,
            connected_at_ms: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryPolicy {
    Never,
    Slow,
    Normal,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConnectorError {
    /// The target is not usable. Never retried.
    #[error("{0}")]
    InvalidTarget(String),
    /// Retrying cannot help (user not found, age restricted...). Never retried.
    #[error("{0}")]
    Fatal(String),
    /// The user is not live. Retried, but slowly.
    #[error("{0}")]
    Offline(String),
    /// Network or service trouble. Retried with exponential backoff.
    #[error("{0}")]
    Transient(String),
}

impl ConnectorError {
    pub fn retry_policy(&self) -> RetryPolicy {
        match self {
            Self::InvalidTarget(_) | Self::Fatal(_) => RetryPolicy::Never,
            Self::Offline(_) => RetryPolicy::Slow,
            Self::Transient(_) => RetryPolicy::Normal,
        }
    }
}

/// Cumulative counters about what a connector could not turn into events. They explain
/// "connected but nothing shows up" without needing logs.
#[derive(Debug, Default)]
pub struct LinkCounters {
    pub emitted: AtomicU64,
    /// Dropped because the connector-to-engine queue was full.
    pub overflow: AtomicU64,
    /// Messages of a kind RLive does not model, or that could not be classified.
    pub unmapped: AtomicU64,
    /// Messages that failed validation (for example an empty username).
    pub invalid: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ConnectorStats {
    pub emitted: u64,
    pub overflow: u64,
    pub unmapped: u64,
    pub invalid: u64,
}

impl LinkCounters {
    pub fn snapshot(&self) -> ConnectorStats {
        ConnectorStats {
            emitted: self.emitted.load(Ordering::Relaxed),
            overflow: self.overflow.load(Ordering::Relaxed),
            unmapped: self.unmapped.load(Ordering::Relaxed),
            invalid: self.invalid.load(Ordering::Relaxed),
        }
    }
}

/// Everything a connector may use. Cheap to clone; all methods are non-blocking so they are
/// safe to call from a synchronous library callback.
#[derive(Clone)]
pub struct ConnectorLink {
    sink: mpsc::Sender<LiveEvent>,
    on_connected: Arc<dyn Fn() + Send + Sync>,
    counters: Arc<LinkCounters>,
    limits: EventLimits,
}

impl ConnectorLink {
    pub fn new(
        sink: mpsc::Sender<LiveEvent>,
        on_connected: Arc<dyn Fn() + Send + Sync>,
        counters: Arc<LinkCounters>,
        limits: EventLimits,
    ) -> Self {
        Self { sink, on_connected, counters, limits }
    }

    /// Limits to apply when building events (`LiveEvent::new`).
    pub fn limits(&self) -> &EventLimits {
        &self.limits
    }

    /// Queues an event for the engine. Never blocks; counts a drop if the queue is full.
    pub fn emit(&self, event: LiveEvent) {
        match self.sink.try_send(event) {
            Ok(()) => self.counters.emitted.fetch_add(1, Ordering::Relaxed),
            Err(_) => self.counters.overflow.fetch_add(1, Ordering::Relaxed),
        };
    }

    /// Call once the connection is really established (not merely started).
    pub fn connected(&self) {
        (self.on_connected)();
    }

    pub fn count_unmapped(&self) {
        self.counters.unmapped.fetch_add(1, Ordering::Relaxed);
    }

    pub fn count_invalid(&self) {
        self.counters.invalid.fetch_add(1, Ordering::Relaxed);
    }
}

/// An event source.
///
/// `run` opens one connection, reports [`ConnectorLink::connected`] when it is up, forwards events
/// through the link, and returns the reason when the connection ends. It must be **cancel-safe**:
/// the supervisor stops a connection by dropping the future, which must close the connection and
/// release every task and socket. Libraries that cannot guarantee this must be wrapped or patched.
pub trait LiveConnector: Send + Sync {
    fn name(&self) -> &'static str;

    fn run<'a>(&'a self, target: &'a str, link: ConnectorLink) -> ConnectorFuture<'a, Result<(), ConnectorError>>;
}
