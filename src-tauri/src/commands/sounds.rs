use std::path::{Path, PathBuf};

use tauri::State;

use crate::audio::library;
use crate::audio::{PlayRequest, SoundPlayer};
use crate::error::AppError;
use crate::interaction::rule::Interaction;
use crate::state::AppState;
use crate::storage::files::SoundEntry;

const MAX_SOUNDS: usize = 100;

fn find(state: &AppState, id: &str) -> Result<SoundEntry, AppError> {
    state
        .config
        .sounds
        .get()
        .sounds
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| AppError::Invalid("That sound no longer exists.".into()))
}

/// Applies `change` to the stored sound list under the library lock and saves it safely.
async fn mutate_sounds<R: Send + 'static>(
    state: &AppState,
    change: impl FnOnce(&mut Vec<SoundEntry>) -> Result<R, AppError> + Send + 'static,
) -> Result<R, AppError> {
    let _guard = state.library_lock.lock().await;
    let store = state.config.sounds.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut config = store.get();
        let result = change(&mut config.sounds)?;
        store.update(config)?;
        Ok::<_, AppError>(result)
    })
    .await
    .map_err(|e| AppError::Task(e.to_string()))?
}

#[tauri::command]
pub async fn get_sounds(state: State<'_, AppState>) -> Result<Vec<SoundEntry>, AppError> {
    Ok(state.config.sounds.get().sounds)
}

/// Copies an audio file into the app's sounds folder after checking that it really decodes.
#[tauri::command]
pub async fn import_sound(state: State<'_, AppState>, path: String) -> Result<SoundEntry, AppError> {
    if state.config.sounds.get().sounds.len() >= MAX_SOUNDS {
        return Err(AppError::Invalid(format!("The soundboard can hold at most {MAX_SOUNDS} sounds.")));
    }
    let dir: PathBuf = state.paths.sounds.clone();
    let source = PathBuf::from(path);
    let entry = tauri::async_runtime::spawn_blocking({
        let dir = dir.clone();
        move || library::import(&source, &dir)
    })
    .await
    .map_err(|e| AppError::Task(e.to_string()))??;

    let added = entry.clone();
    if let Err(e) = mutate_sounds(&state, move |sounds| {
        sounds.push(added);
        Ok(())
    })
    .await
    {
        let _ = std::fs::remove_file(dir.join(&entry.file)); // do not leave an orphan copy behind
        return Err(e);
    }
    Ok(entry)
}

/// Removes a sound and its file, unless a rule still plays it.
#[tauri::command]
pub async fn delete_sound(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    let rules = state.interaction.rules();
    if let Some(rule) = rules.iter().find(|r| {
        r.interactions.iter().any(|i| matches!(i, Interaction::PlaySound { sound_id } if *sound_id == id))
    }) {
        return Err(AppError::Invalid(format!("This sound is used by the rule \"{}\". Change that rule first.", rule.name)));
    }
    let dir = state.paths.sounds.clone();
    let file = mutate_sounds(&state, move |sounds| {
        let index = sounds
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| AppError::Invalid("That sound no longer exists.".into()))?;
        Ok(sounds.remove(index).file)
    })
    .await?;
    if library::is_safe_file_name(&file) {
        let _ = std::fs::remove_file(Path::new(&dir).join(file));
    }
    Ok(())
}

#[tauri::command]
pub async fn set_sound_volume(state: State<'_, AppState>, id: String, volume: u8) -> Result<(), AppError> {
    let volume = volume.min(100);
    mutate_sounds(&state, move |sounds| {
        let sound = sounds
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| AppError::Invalid("That sound no longer exists.".into()))?;
        sound.volume = volume;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn play_sound(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    let sound = find(&state, &id)?;
    state
        .audio
        .play(PlayRequest { path: state.paths.sounds.join(&sound.file), volume: sound.volume })
        .await?;
    Ok(())
}

#[tauri::command]
pub async fn stop_sounds(state: State<'_, AppState>) -> Result<(), AppError> {
    state.audio.stop_all();
    Ok(())
}
