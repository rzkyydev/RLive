use serde::Serialize;
use tauri::State;

use crate::error::AppError;
use crate::state::AppState;
use crate::storage::LoadNote;

#[derive(Serialize)]
pub struct AppInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub platform: &'static str,
    pub debug_build: bool,
    pub data_dir: String,
    pub config_dir: String,
    pub log_file: String,
    /// What happened to config files at startup (created, upgraded, repaired, recovered).
    pub notes: Vec<LoadNote>,
}

#[tauri::command]
pub async fn get_app_info(state: State<'_, AppState>) -> Result<AppInfo, AppError> {
    Ok(AppInfo {
        name: "RLive",
        version: env!("CARGO_PKG_VERSION"),
        platform: std::env::consts::OS,
        debug_build: cfg!(debug_assertions),
        data_dir: state.paths.root.to_string_lossy().into_owned(),
        config_dir: state.paths.config.to_string_lossy().into_owned(),
        log_file: state.paths.logs.join("app.log").to_string_lossy().into_owned(),
        notes: state.config.startup_notes(),
    })
}
