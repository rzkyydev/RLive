use std::fs;
use std::path::PathBuf;

use super::StorageError;

/// Layout of the application data directory:
///
/// ```text
/// <root>/config/*.json          settings, rules, overlay, sounds, obs
/// <root>/config/backups/<name>/ rotating automatic backups
/// <root>/config/corrupt/        files that could not be loaded (kept, never deleted silently)
/// <root>/assets/{sounds,images,fonts}
/// <root>/logs/
/// ```
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
    pub config: PathBuf,
    pub backups: PathBuf,
    pub corrupt: PathBuf,
    pub sounds: PathBuf,
    pub images: PathBuf,
    pub fonts: PathBuf,
    pub logs: PathBuf,
}

impl AppPaths {
    pub fn new(root: PathBuf) -> Self {
        let config = root.join("config");
        let assets = root.join("assets");
        Self {
            backups: config.join("backups"),
            corrupt: config.join("corrupt"),
            sounds: assets.join("sounds"),
            images: assets.join("images"),
            fonts: assets.join("fonts"),
            logs: root.join("logs"),
            config,
            root,
        }
    }

    pub fn ensure_dirs(&self) -> Result<(), StorageError> {
        for dir in [&self.config, &self.backups, &self.corrupt, &self.sounds, &self.images, &self.fonts, &self.logs] {
            fs::create_dir_all(dir).map_err(StorageError::io("create directory", dir))?;
        }
        Ok(())
    }
}
