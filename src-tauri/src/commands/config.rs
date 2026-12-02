use tauri::State;

use crate::audio::SoundPlayer;

use crate::error::AppError;
use crate::state::AppState;
use crate::storage::files::Settings;

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<Settings, AppError> {
    Ok(state.config.settings.get())
}

/// Validates and saves settings; returns the stored values (which may have been clamped).
/// File I/O runs on a blocking thread so it never stalls the async runtime.
#[tauri::command]
pub async fn update_settings(state: State<'_, AppState>, settings: Settings) -> Result<Settings, AppError> {
    let store = state.config.settings.clone();
    let stored = tauri::async_runtime::spawn_blocking(move || store.update(settings))
        .await
        .map_err(|e| AppError::Task(e.to_string()))??;
    state.engine.set_history_limit(stored.limits.max_feed_events as usize);
    state.audio.set_master_volume(stored.audio.master_volume);
    state.tts.update_settings(stored.tts.clone());
    Ok(stored)
}
