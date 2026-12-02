use serde::{Serialize, Serializer};

use crate::audio::AudioError;
use crate::connector::ConnectorError;
use crate::core::event::EventError;
use crate::interaction::rule::RuleError;
use crate::storage::StorageError;

/// Error type returned from Tauri commands. Serialised as a plain message string.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Event(#[from] EventError),
    #[error(transparent)]
    Connector(#[from] ConnectorError),
    #[error(transparent)]
    Audio(#[from] AudioError),
    #[error(transparent)]
    Rule(#[from] RuleError),
    #[error("{0}")]
    Invalid(String),
    #[error("the event engine is not running")]
    EngineClosed,
    #[error("background task failed: {0}")]
    Task(String),
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}
