//! Local persistence: application data directories and safe JSON configuration files.

mod error;
pub mod files;
mod paths;
mod store;

pub use error::StorageError;
pub use paths::AppPaths;
pub use store::{ConfigFile, ConfigStore, LoadNote, NoteKind};
