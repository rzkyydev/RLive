use std::path::PathBuf;
use std::sync::Arc;

use crate::audio::{AudioPlayer, SoundPlayer};
use crate::core::diagnostics::{self, LogLevel};
use crate::connector::supervisor::{ConnectorSupervisor, Timing};
use crate::connector::tiktok::TikTokAdapter;
use crate::core::engine::{EngineConfig, EventEngine};
use crate::interaction::executor::{ExecLimits, InteractionEngine, ResolvedSound, SoundResolver};
use crate::overlay::router::OverlayRouter;
use crate::overlay::{OverlayHub, OverlayPort, OverlayServer};
use crate::tts::script::WindowsSpeech;
use crate::tts::{NoProvider, TtsProvider, TtsQueue};
use crate::storage::files::{InteractionRules, ObsConfig, OverlayConfig, Settings, SoundsConfig};
use crate::storage::{AppPaths, ConfigStore, LoadNote, StorageError};

/// All local JSON configuration files, loaded (and repaired if needed) at startup.
pub struct ConfigHub {
    pub settings: Arc<ConfigStore<Settings>>,
    pub interaction_rules: Arc<ConfigStore<InteractionRules>>,
    pub overlay: Arc<ConfigStore<OverlayConfig>>,
    pub sounds: Arc<ConfigStore<SoundsConfig>>,
    pub obs: Arc<ConfigStore<ObsConfig>>,
}

impl ConfigHub {
    pub fn open(paths: &AppPaths) -> Result<Self, StorageError> {
        Ok(Self {
            settings: Arc::new(ConfigStore::open(paths)?),
            interaction_rules: Arc::new(ConfigStore::open(paths)?),
            overlay: Arc::new(ConfigStore::open(paths)?),
            sounds: Arc::new(ConfigStore::open(paths)?),
            obs: Arc::new(ConfigStore::open(paths)?),
        })
    }

    /// Everything that happened to the config files during startup (created, migrated, recovered).
    pub fn startup_notes(&self) -> Vec<LoadNote> {
        let mut notes = Vec::new();
        notes.extend_from_slice(self.settings.notes());
        notes.extend_from_slice(self.interaction_rules.notes());
        notes.extend_from_slice(self.overlay.notes());
        notes.extend_from_slice(self.sounds.notes());
        notes.extend_from_slice(self.obs.notes());
        notes
    }
}

pub struct AppState {
    pub paths: AppPaths,
    pub config: ConfigHub,
    pub engine: Arc<EventEngine>,
    pub supervisor: Arc<ConnectorSupervisor>,
    pub audio: Arc<AudioPlayer>,
    pub tts: Arc<TtsQueue>,
    pub interaction: Arc<InteractionEngine>,
    pub overlay: Arc<OverlayServer>,
    pub overlay_router: Arc<OverlayRouter>,
    /// Serialises read-modify-write changes to rules and sounds so two commands never overwrite each other.
    pub library_lock: tokio::sync::Mutex<()>,
}

impl AppState {
    /// Must be called from inside a Tokio runtime context (it starts the engine task).
    pub fn init(root: PathBuf) -> Result<Self, StorageError> {
        let paths = AppPaths::new(root);
        paths.ensure_dirs()?;
        diagnostics::global().with_file(paths.logs.join("app.log"));
        diagnostics::install_tracing();
        diagnostics::global().log(LogLevel::Info, &format!("RLive {} started", env!("CARGO_PKG_VERSION")));
        let config = ConfigHub::open(&paths)?;
        let engine = EventEngine::start(EngineConfig {
            history_limit: config.settings.get().limits.max_feed_events as usize,
            ..EngineConfig::default()
        });
        let supervisor = ConnectorSupervisor::new(Arc::new(TikTokAdapter::new()), engine.clone(), Timing::default());
        let settings = config.settings.get();
        let audio = Arc::new(AudioPlayer::new(settings.audio.master_volume));
        // The built-in Windows voices; other systems have no engine yet (see the `tts` module).
        let provider: Arc<dyn TtsProvider> =
            if cfg!(windows) { Arc::new(WindowsSpeech::new()) } else { Arc::new(NoProvider) };
        let tts = TtsQueue::start(provider, settings.tts.clone());
        let sounds_store = config.sounds.clone();
        let sounds_dir = paths.sounds.clone();
        let resolver: SoundResolver = Arc::new(move |id| {
            sounds_store
                .get()
                .sounds
                .into_iter()
                .find(|s| s.id == id)
                .map(|s| ResolvedSound { path: sounds_dir.join(&s.file), volume: s.volume })
        });
        let overlay_hub = OverlayHub::new(config.overlay.get());
        let overlay = OverlayServer::new(overlay_hub.clone());
        let overlay_router = OverlayRouter::start(engine.clone(), overlay_hub.clone());
        let interaction = InteractionEngine::start(
            engine.clone(),
            audio.clone() as Arc<dyn SoundPlayer>,
            tts.clone(),
            overlay_hub as Arc<dyn OverlayPort>,
            resolver,
            config.interaction_rules.get().rules,
            ExecLimits::default(),
        );
        Ok(Self { paths, config, engine, supervisor, audio, tts, interaction, overlay, overlay_router, library_lock: tokio::sync::Mutex::new(()) })
    }
}
