//! Schemas of the local configuration files.
//!
//! `settings.json` and `obs.json` are fully typed now. `interaction_rules.json`, `overlay.json`
//! and `sounds.json` only reserve their file and top-level collections: their entries are kept
//! as opaque JSON (never dropped or rewritten) until the phase that owns them defines the types.

use serde::{Deserialize, Serialize};

use super::store::ConfigFile;
use crate::core::text::{clean_text, normalize_username};
use crate::interaction::rule::Rule;
pub use crate::overlay::config::OverlayConfig;

fn clamp_field(value: &mut u32, min: u32, max: u32, name: &str, notes: &mut Vec<String>) {
    let clamped = (*value).clamp(min, max);
    if clamped != *value {
        notes.push(format!("{name} must be between {min} and {max}; reset to {clamped}"));
        *value = clamped;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub sidebar_collapsed: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self { sidebar_collapsed: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnectionSettings {
    /// Last TikTok username entered, without `@`. Not a credential.
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimitSettings {
    /// Maximum events kept in the in-memory feed.
    pub max_feed_events: u32,
    /// Maximum characters kept from a chat message.
    pub max_message_len: u32,
}

impl Default for LimitSettings {
    fn default() -> Self {
        Self { max_feed_events: 500, max_message_len: 300 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// Master volume for the soundboard, 0-100.
    pub master_volume: u8,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { master_volume: 100 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TtsSettings {
    pub enabled: bool,
    /// 0-100.
    pub volume: u8,
    /// Longer text is cut to this many characters.
    pub max_chars: u32,
    /// Text containing any of these (case-insensitive) is never spoken.
    pub blacklist: Vec<String>,
    /// The same text is not spoken again within this many seconds (0 = off).
    pub dedupe_window_secs: u32,
    /// Name of an installed voice; empty = the system default.
    pub voice: String,
    /// Speaking speed, -10 (slowest) to 10 (fastest).
    pub rate: i32,
}

impl Default for TtsSettings {
    fn default() -> Self {
        Self { enabled: true, volume: 100, max_chars: 200, blacklist: Vec::new(), dedupe_window_secs: 30, voice: String::new(), rate: 0 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub ui: UiSettings,
    pub connection: ConnectionSettings,
    pub limits: LimitSettings,
    pub audio: AudioSettings,
    pub tts: TtsSettings,
}

impl ConfigFile for Settings {
    const FILE_NAME: &'static str = "settings.json";
    const CURRENT_VERSION: u32 = 1;

    fn validate(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        if !self.connection.username.trim().is_empty() {
            match normalize_username(&self.connection.username) {
                Some(name) => self.connection.username = name,
                None => {
                    self.connection.username.clear();
                    notes.push("TikTok username was invalid and has been cleared".to_string());
                }
            }
        } else {
            self.connection.username.clear();
        }
        clamp_field(&mut self.limits.max_feed_events, 50, 5000, "Event feed size", &mut notes);
        clamp_field(&mut self.limits.max_message_len, 20, 1000, "Maximum message length", &mut notes);

        if self.audio.master_volume > 100 {
            self.audio.master_volume = 100;
            notes.push("Master volume must be 0-100; reset to 100".to_string());
        }
        if self.tts.volume > 100 {
            self.tts.volume = 100;
            notes.push("Speech volume must be 0-100; reset to 100".to_string());
        }
        clamp_field(&mut self.tts.max_chars, 20, 500, "Speech length", &mut notes);
        clamp_field(&mut self.tts.dedupe_window_secs, 0, 3600, "Speech duplicate window", &mut notes);
        self.tts.voice = clean_text(&self.tts.voice, 120);
        if !(-10..=10).contains(&self.tts.rate) {
            self.tts.rate = self.tts.rate.clamp(-10, 10);
            notes.push("Speech speed must be between -10 and 10; adjusted".to_string());
        }
        let before = self.tts.blacklist.len();
        self.tts.blacklist = self
            .tts
            .blacklist
            .iter()
            .map(|w| clean_text(w, 60).to_lowercase())
            .filter(|w| !w.is_empty())
            .take(200)
            .collect();
        self.tts.blacklist.dedup();
        if before > 200 {
            notes.push("Speech blacklist was cut to 200 entries".to_string());
        }
        notes
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InteractionRules {
    pub rules: Vec<Rule>,
}

impl ConfigFile for InteractionRules {
    const FILE_NAME: &'static str = "interaction_rules.json";
    const CURRENT_VERSION: u32 = 1;
}

impl ConfigFile for OverlayConfig {
    const FILE_NAME: &'static str = "overlay.json";
    const CURRENT_VERSION: u32 = 1;

    fn validate(&mut self) -> Vec<String> {
        OverlayConfig::validate(self)
    }
}

/// A sound imported into the local library. Only the *file name* is stored; the file lives in
/// `assets/sounds/`, so a config file can never point at an arbitrary path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundEntry {
    pub id: String,
    pub name: String,
    pub file: String,
    /// Per-sound volume, 0-100.
    #[serde(default = "full_volume")]
    pub volume: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

fn full_volume() -> u8 {
    100
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundsConfig {
    pub sounds: Vec<SoundEntry>,
}

impl ConfigFile for SoundsConfig {
    const FILE_NAME: &'static str = "sounds.json";
    const CURRENT_VERSION: u32 = 1;

    fn validate(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        let before = self.sounds.len();
        self.sounds.retain(|s| {
            !s.id.is_empty() && crate::audio::library::is_safe_file_name(&s.file)
        });
        if self.sounds.len() != before {
            notes.push(format!("{} sound entries with an unsafe file name or no id were removed", before - self.sounds.len()));
        }
        let mut seen = std::collections::HashSet::new();
        self.sounds.retain(|s| seen.insert(s.id.clone()));
        for sound in &mut self.sounds {
            sound.name = clean_text(&sound.name, 60);
            if sound.name.is_empty() {
                sound.name = sound.file.clone();
            }
            sound.volume = sound.volume.min(100);
        }
        notes
    }
}

/// OBS WebSocket endpoint. The password is intentionally not part of this file: how to store
/// it safely is decided in Phase 6 (it must never be written to logs or plain JSON by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ObsConfig {
    pub host: String,
    pub port: u16,
}

impl Default for ObsConfig {
    fn default() -> Self {
        Self { host: "127.0.0.1".into(), port: 4455 }
    }
}

impl ConfigFile for ObsConfig {
    const FILE_NAME: &'static str = "obs.json";
    const CURRENT_VERSION: u32 = 1;

    fn validate(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        self.host = self.host.trim().to_string();
        if self.host.is_empty() || self.host.len() > 253 || self.host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            self.host = "127.0.0.1".into();
            notes.push("OBS host was invalid; reset to 127.0.0.1".to_string());
        }
        if self.port == 0 {
            self.port = 4455;
            notes.push("OBS port was 0; reset to 4455".to_string());
        }
        notes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_repaired() {
        let mut s = Settings::default();
        s.connection.username = "@bad user!".into();
        s.limits.max_feed_events = 1;
        s.limits.max_message_len = 99_999;
        let notes = s.validate();
        assert_eq!(notes.len(), 3);
        assert_eq!(s.connection.username, "");
        assert_eq!((s.limits.max_feed_events, s.limits.max_message_len), (50, 1000));
    }

    #[test]
    fn settings_normalise_username_and_keep_defaults_valid() {
        let mut s = Settings::default();
        assert!(s.validate().is_empty());
        s.connection.username = " @Some_User ".into();
        assert!(s.validate().is_empty());
        assert_eq!(s.connection.username, "Some_User");
    }

    #[test]
    fn obs_defaults_and_repair() {
        let mut o = ObsConfig { host: "  ".into(), port: 0 };
        assert_eq!(o.validate().len(), 2);
        assert_eq!(o, ObsConfig::default());
    }
}
