//! Forwards engine events to the dashboard window.
//!
//! Events are batched (at most one Tauri event per 100 ms, 200 events per batch) so a burst of
//! thousands of events becomes a handful of UI updates instead of thousands.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast::error::RecvError;

use crate::connector::supervisor::ConnectorSupervisor;
use crate::connector::ConnectorStats;
use crate::core::engine::{EngineStats, EventEngine};
use crate::core::event::LiveEvent;
use crate::interaction::executor::InteractionEngine;
use crate::overlay::OverlayHub;

pub const STREAM_EVENT: &str = "live-events";
pub const CONNECTION_EVENT: &str = "connection-state";
pub const INTERACTION_EVENT: &str = "interaction-state";
pub const OVERLAY_EVENT: &str = "overlay-state";
const BATCH_WINDOW: Duration = Duration::from_millis(100);
const MAX_BATCH: usize = 200;

#[derive(Serialize, Clone)]
struct StreamPayload<'a> {
    events: Vec<&'a LiveEvent>,
    stats: EngineStats,
    connector: ConnectorStats,
    /// True if this subscriber fell behind and missed events; the UI must reload the snapshot.
    resync: bool,
}

pub async fn run(app: AppHandle, engine: Arc<EventEngine>, supervisor: Arc<ConnectorSupervisor>) {
    let mut rx = engine.subscribe();
    let mut shutdown = engine.shutdown_signal();
    loop {
        let mut batch: Vec<Arc<LiveEvent>> = Vec::new();
        let mut resync = false;

        tokio::select! {
            _ = shutdown.changed() => break,
            msg = rx.recv() => match msg {
                Ok(event) => batch.push(event),
                Err(RecvError::Lagged(_)) => resync = true,
                Err(RecvError::Closed) => break,
            },
        }

        let window = tokio::time::sleep(BATCH_WINDOW);
        tokio::pin!(window);
        while batch.len() < MAX_BATCH {
            tokio::select! {
                _ = &mut window => break,
                msg = rx.recv() => match msg {
                    Ok(event) => batch.push(event),
                    Err(RecvError::Lagged(_)) => resync = true,
                    Err(RecvError::Closed) => break,
                },
            }
        }

        let payload = StreamPayload {
            events: batch.iter().map(|e| &**e).collect(),
            stats: engine.stats(),
            connector: supervisor.stats(),
            resync,
        };
        if let Err(e) = app.emit(STREAM_EVENT, &payload) {
            eprintln!("rlive: could not send events to the dashboard: {e}");
        }
    }
}

/// Pushes every connection state change to the dashboard (no polling).
pub async fn run_connection(app: AppHandle, supervisor: Arc<ConnectorSupervisor>) {
    let mut rx = supervisor.subscribe();
    while rx.changed().await.is_ok() {
        let state = rx.borrow_and_update().clone();
        if let Err(e) = app.emit(CONNECTION_EVENT, &state) {
            eprintln!("rlive: could not send the connection state to the dashboard: {e}");
        }
    }
}

/// Pushes the execution log and counters to the dashboard whenever they change, at most about
/// five times a second (a burst of likes would otherwise cause one update per like).
pub async fn run_interaction(app: AppHandle, engine: Arc<InteractionEngine>) {
    let mut rx = engine.subscribe_changes();
    while rx.changed().await.is_ok() {
        tokio::time::sleep(Duration::from_millis(200)).await;
        rx.borrow_and_update();
        let snapshot = engine.snapshot(crate::commands::interaction::LOG_LIMIT);
        if let Err(e) = app.emit(INTERACTION_EVENT, &snapshot) {
            eprintln!("rlive: could not send interaction state to the dashboard: {e}");
        }
    }
}

/// Pushes overlay server status (running, port, error, connected pages) when it changes.
pub async fn run_overlay(app: AppHandle, hub: Arc<OverlayHub>) {
    let mut rx = hub.subscribe_status();
    while rx.changed().await.is_ok() {
        let status = rx.borrow_and_update().clone();
        if let Err(e) = app.emit(OVERLAY_EVENT, &status) {
            eprintln!("rlive: could not send overlay status to the dashboard: {e}");
        }
    }
}
