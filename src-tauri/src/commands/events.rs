use serde::Serialize;
use tauri::State;

use crate::connector::ConnectorStats;
use crate::core::engine::{EngineStats, SubmitOutcome};
use crate::core::event::{EventLimits, LiveEvent};
use crate::core::simulator::SimulateRequest;
use crate::error::AppError;
use crate::state::AppState;

/// Upper bound for the simulator's "repeat" option (a stress-test aid).
const MAX_SIMULATE_REPEAT: u32 = 500;

#[derive(Serialize)]
pub struct EventSnapshot {
    /// Oldest first.
    pub events: Vec<LiveEvent>,
    pub stats: EngineStats,
    pub connector: ConnectorStats,
}

#[derive(Serialize)]
pub struct SimulateResult {
    pub accepted: u32,
    pub dropped: u32,
}

#[tauri::command]
pub async fn get_event_snapshot(state: State<'_, AppState>) -> Result<EventSnapshot, AppError> {
    Ok(EventSnapshot {
        events: state.engine.history(),
        stats: state.engine.stats(),
        connector: state.supervisor.stats(),
    })
}

#[tauri::command]
pub async fn clear_events(state: State<'_, AppState>) -> Result<(), AppError> {
    state.engine.clear_history();
    Ok(())
}

/// Builds events from the request and submits them through the same engine entry point
/// that real connectors use.
#[tauri::command]
pub async fn simulate_event(
    state: State<'_, AppState>,
    request: SimulateRequest,
    repeat: Option<u32>,
) -> Result<SimulateResult, AppError> {
    let repeat = repeat.unwrap_or(1).clamp(1, MAX_SIMULATE_REPEAT);
    let limits = EventLimits { max_message_chars: state.config.settings.get().limits.max_message_len as usize };
    let mut result = SimulateResult { accepted: 0, dropped: 0 };
    for _ in 0..repeat {
        match state.engine.submit(request.to_event(&limits)?).await {
            SubmitOutcome::Accepted => result.accepted += 1,
            SubmitOutcome::Dropped => result.dropped += 1,
            SubmitOutcome::Closed => return Err(AppError::EngineClosed),
        }
    }
    Ok(result)
}
