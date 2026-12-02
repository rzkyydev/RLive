use tauri::State;

use crate::connector::{ConnectionState, ConnectorError};
use crate::core::diagnostics::{self, LogLine};
use crate::core::event::EventLimits;
use crate::core::text::normalize_username;
use crate::error::AppError;
use crate::state::AppState;

#[tauri::command]
pub async fn get_connection_state(state: State<'_, AppState>) -> Result<ConnectionState, AppError> {
    Ok(state.supervisor.state())
}

/// Starts connecting to a TikTok LIVE. Returns as soon as the attempt is started; progress,
/// reconnects and failures arrive as `connection-state` events.
#[tauri::command]
pub async fn connect_live(state: State<'_, AppState>, username: String) -> Result<(), AppError> {
    let target = normalize_username(&username).ok_or_else(|| {
        ConnectorError::InvalidTarget("Use a TikTok username: letters, numbers, underscores or dots.".into())
    })?;

    let settings = state.config.settings.get();
    let limits = EventLimits { max_message_chars: settings.limits.max_message_len as usize };

    // Remember the username for next time. A failure to save must not block connecting.
    if settings.connection.username != target {
        let mut updated = settings;
        updated.connection.username = target.clone();
        let store = state.config.settings.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || store.update(updated)).await;
    }

    state.supervisor.connect(target, limits).await?;
    Ok(())
}

#[tauri::command]
pub async fn disconnect_live(state: State<'_, AppState>) -> Result<(), AppError> {
    state.supervisor.disconnect().await;
    Ok(())
}

/// The newest lines of the connection log (what RLive did and why a connection ended), newest first.
#[tauri::command]
pub async fn get_connection_log() -> Result<Vec<LogLine>, AppError> {
    Ok(diagnostics::global().snapshot(80))
}
