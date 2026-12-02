//! Local soundboard: importing sounds into the app's data folder and playing them.
//!
//! Sounds are streamed from disk while they play and are never kept in memory afterwards.

pub mod library;
pub mod player;

pub use player::{AudioError, AudioFuture, AudioPlayer, PlayRequest, SoundPlayer};
