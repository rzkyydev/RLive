use tauri::State;

use crate::error::AppError;
use crate::interaction::executor::InteractionSnapshot;
use crate::interaction::rule::{new_rule_id, Rule, MAX_RULES};
use crate::state::AppState;
use crate::tts::{TtsStatus, VoiceInfo};

/// Executions sent to the dashboard (newest first).
pub const LOG_LIMIT: usize = 100;

/// Applies `change` to the stored rules (under the library lock), saves them safely and hands
/// the new list to the running engine.
async fn mutate_rules<R: Send + 'static>(
    state: &AppState,
    change: impl FnOnce(&mut Vec<Rule>) -> Result<R, AppError> + Send + 'static,
) -> Result<R, AppError> {
    let _guard = state.library_lock.lock().await;
    let store = state.config.interaction_rules.clone();
    let (result, stored) = tauri::async_runtime::spawn_blocking(move || {
        let mut config = store.get();
        let result = change(&mut config.rules)?;
        let stored = store.update(config)?;
        Ok::<_, AppError>((result, stored))
    })
    .await
    .map_err(|e| AppError::Task(e.to_string()))??;
    state.interaction.set_rules(stored.rules);
    Ok(result)
}

#[tauri::command]
pub async fn get_rules(state: State<'_, AppState>) -> Result<Vec<Rule>, AppError> {
    Ok(state.interaction.rules().as_ref().clone())
}

/// Creates a rule (empty id) or replaces the rule with the same id. The rule is cleaned and
/// validated first; the stored version is returned.
#[tauri::command]
pub async fn save_rule(state: State<'_, AppState>, mut rule: Rule) -> Result<Rule, AppError> {
    let sounds = state.config.sounds.get();
    rule.validate(&|id| sounds.sounds.iter().any(|s| s.id == id))?;
    let saved = rule.clone();
    mutate_rules(&state, move |rules| {
        if let Some(index) = rules.iter().position(|r| r.id == rule.id) {
            rules[index] = rule;
        } else if rules.len() >= MAX_RULES {
            return Err(AppError::Invalid(format!("You can have at most {MAX_RULES} rules.")));
        } else {
            rules.push(rule);
        }
        Ok(())
    })
    .await?;
    Ok(saved)
}

#[tauri::command]
pub async fn delete_rule(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    mutate_rules(&state, move |rules| {
        let before = rules.len();
        rules.retain(|r| r.id != id);
        if rules.len() == before {
            return Err(AppError::Invalid("That rule no longer exists.".into()));
        }
        Ok(())
    })
    .await
}

/// Copies a rule. The copy starts disabled so a duplicate never fires twice by surprise.
#[tauri::command]
pub async fn duplicate_rule(state: State<'_, AppState>, id: String) -> Result<Rule, AppError> {
    mutate_rules(&state, move |rules| {
        if rules.len() >= MAX_RULES {
            return Err(AppError::Invalid(format!("You can have at most {MAX_RULES} rules.")));
        }
        let original = rules
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| AppError::Invalid("That rule no longer exists.".into()))?;
        let mut copy = original.clone();
        copy.id = new_rule_id();
        copy.name = format!("{} (copy)", copy.name.chars().take(70).collect::<String>());
        copy.enabled = false;
        rules.push(copy.clone());
        Ok(copy)
    })
    .await
}

#[tauri::command]
pub async fn set_rule_enabled(state: State<'_, AppState>, id: String, enabled: bool) -> Result<(), AppError> {
    mutate_rules(&state, move |rules| {
        let rule = rules
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| AppError::Invalid("That rule no longer exists.".into()))?;
        rule.enabled = enabled;
        Ok(())
    })
    .await
}

/// Runs a rule's interactions now with sample values (test, or a manual-trigger rule).
#[tauri::command]
pub async fn run_rule(state: State<'_, AppState>, id: String) -> Result<(), AppError> {
    state.interaction.run_rule(&id).map_err(AppError::Invalid)
}

#[tauri::command]
pub async fn get_interaction_state(state: State<'_, AppState>) -> Result<InteractionSnapshot, AppError> {
    Ok(state.interaction.snapshot(LOG_LIMIT))
}

#[tauri::command]
pub async fn reset_counters(state: State<'_, AppState>) -> Result<(), AppError> {
    state.interaction.reset_counters();
    Ok(())
}

#[tauri::command]
pub async fn get_tts_status(state: State<'_, AppState>) -> Result<TtsStatus, AppError> {
    Ok(state.tts.status())
}

/// The installed voices with their language (empty if the engine cannot list them).
#[tauri::command]
pub async fn get_tts_voices(state: State<'_, AppState>) -> Result<Vec<VoiceInfo>, AppError> {
    state.tts.voices().await.map_err(|e| AppError::Invalid(e.to_string()))
}

/// Speaks a short sample right now with the saved voice settings and reports the engine's answer.
#[tauri::command]
pub async fn tts_test(state: State<'_, AppState>, text: Option<String>) -> Result<(), AppError> {
    let text = text.unwrap_or_else(|| "RLive text to speech is working.".into());
    state.tts.test_speak(&text).await.map_err(|e| AppError::Invalid(e.to_string()))
}
