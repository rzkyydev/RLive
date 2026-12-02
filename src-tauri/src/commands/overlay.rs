use tauri::State;

use crate::error::AppError;
use crate::overlay::config::{generate_token, OverlayConfig};
use crate::overlay::router::send_test;
use crate::overlay::OverlayStatus;
use crate::state::AppState;

#[tauri::command]
pub async fn get_overlay_config(state: State<'_, AppState>) -> Result<OverlayConfig, AppError> {
    Ok(state.overlay.hub().config())
}

#[tauri::command]
pub async fn get_overlay_status(state: State<'_, AppState>) -> Result<OverlayStatus, AppError> {
    Ok(state.overlay.hub().status())
}

async fn persist(state: &AppState, config: OverlayConfig) -> Result<OverlayConfig, AppError> {
    let store = state.config.overlay.clone();
    let stored = tauri::async_runtime::spawn_blocking(move || store.update(config))
        .await
        .map_err(|e| AppError::Task(e.to_string()))??;
    state.overlay.hub().set_config(stored.clone());
    Ok(stored)
}

/// Saves the look of the overlays and, if the port changed, moves the server. The new port is
/// opened first, so a port that is already taken changes nothing. The token cannot be set here.
#[tauri::command]
pub async fn save_overlay_config(state: State<'_, AppState>, config: OverlayConfig) -> Result<OverlayConfig, AppError> {
    let _guard = state.library_lock.lock().await;
    let current = state.overlay.hub().config();
    let mut next = config;
    next.token = current.token.clone();
    next.validate();
    if next.port != current.port {
        state.overlay.start(next.port).await.map_err(AppError::Invalid)?;
    }
    match persist(&state, next).await {
        Ok(stored) => Ok(stored),
        Err(e) => {
            if current.port != state.overlay.hub().status().port {
                let _ = state.overlay.start(current.port).await; // go back to the saved port
            }
            Err(e)
        }
    }
}

/// Replaces the secret in every overlay URL. Pages using the old URL are disconnected.
#[tauri::command]
pub async fn regenerate_overlay_token(state: State<'_, AppState>) -> Result<OverlayConfig, AppError> {
    let _guard = state.library_lock.lock().await;
    let token = generate_token().ok_or_else(|| AppError::Invalid("Could not create a random token on this computer.".into()))?;
    let mut config = state.overlay.hub().config();
    config.token = token;
    persist(&state, config).await
}

/// Shows a sample on the overlay (`chat`, `gift`, `follow`, `like` or `share`). Returns how many
/// overlay pages received it.
#[tauri::command]
pub async fn overlay_send_test(state: State<'_, AppState>, kind: String) -> Result<usize, AppError> {
    send_test(state.overlay.hub(), &kind).map_err(AppError::Invalid)
}

/// The built-in look (without any saved choices), for the "Reset look" buttons. The token in the
/// returned value is a throw-away; the real one is never touched by it.
#[tauri::command]
pub async fn get_overlay_defaults() -> Result<OverlayConfig, AppError> {
    let mut defaults = OverlayConfig::default();
    defaults.validate();
    Ok(defaults)
}
