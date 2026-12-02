//! RLive backend. Each module owns one responsibility; see README for the module map.

pub mod audio;
#[cfg(feature = "desktop")]
pub mod bridge;
#[cfg(feature = "desktop")]
pub mod commands;
pub mod connector;
pub mod core;
pub mod error;
pub mod interaction;
pub mod obs;
pub mod overlay;
pub mod state;
pub mod storage;
pub mod tts;

#[cfg(feature = "desktop")]
pub fn run() {
    use crate::audio::SoundPlayer;
    use tauri::Manager;

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let root = app.path().app_data_dir()?;
            // The engine spawns its task, so it must be created inside the async runtime.
            let state = tauri::async_runtime::block_on(async { state::AppState::init(root) })?;
            let (engine, supervisor, interaction) =
                (state.engine.clone(), state.supervisor.clone(), state.interaction.clone());
            let overlay = state.overlay.clone();
            let overlay_port = state.config.overlay.get().port;
            app.manage(state);
            tauri::async_runtime::spawn(bridge::run(app.handle().clone(), engine, supervisor.clone()));
            tauri::async_runtime::spawn(bridge::run_connection(app.handle().clone(), supervisor));
            tauri::async_runtime::spawn(bridge::run_interaction(app.handle().clone(), interaction));
            tauri::async_runtime::spawn(bridge::run_overlay(app.handle().clone(), overlay.hub().clone()));
            // A busy port must not stop the app; the reason is shown in Overlay Studio.
            tauri::async_runtime::spawn(async move {
                let _ = overlay.start(overlay_port).await;
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app::get_app_info,
            commands::config::get_settings,
            commands::config::update_settings,
            commands::events::get_event_snapshot,
            commands::events::clear_events,
            commands::events::simulate_event,
            commands::connection::get_connection_state,
            commands::connection::connect_live,
            commands::connection::disconnect_live,
            commands::connection::get_connection_log,
            commands::interaction::get_rules,
            commands::interaction::save_rule,
            commands::interaction::delete_rule,
            commands::interaction::duplicate_rule,
            commands::interaction::set_rule_enabled,
            commands::interaction::run_rule,
            commands::interaction::get_interaction_state,
            commands::interaction::reset_counters,
            commands::interaction::get_tts_status,
            commands::interaction::get_tts_voices,
            commands::interaction::tts_test,
            commands::overlay::get_overlay_config,
            commands::overlay::get_overlay_status,
            commands::overlay::get_overlay_defaults,
            commands::overlay::save_overlay_config,
            commands::overlay::regenerate_overlay_token,
            commands::overlay::overlay_send_test,
            commands::sounds::get_sounds,
            commands::sounds::import_sound,
            commands::sounds::delete_sound,
            commands::sounds::set_sound_volume,
            commands::sounds::play_sound,
            commands::sounds::stop_sounds,
        ])
        .build(tauri::generate_context!())
        .expect("error while building RLive");

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(state) = handle.try_state::<state::AppState>() {
                tauri::async_runtime::block_on(async {
                    // Close the LIVE connection first so nothing is submitted to a stopped engine.
                    state.supervisor.disconnect().await;
                    state.overlay_router.shutdown().await;
                    state.overlay.stop().await;
                    state.interaction.shutdown().await;
                    state.tts.shutdown().await;
                    state.audio.stop_all();
                    state.engine.shutdown().await;
                });
            }
        }
    });
}
