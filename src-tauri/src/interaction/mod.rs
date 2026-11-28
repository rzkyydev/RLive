//! Interaction Center: Activity -> Conditions -> Interactions.
//!
//! - [`rule`]: the rule model, validation, matching and text templates (pure, no I/O).
//! - [`executor`]: subscribes to the event engine and runs matching rules asynchronously.
//!
//! Implemented interactions: play sound, speak, update counter, delay. "Show alert" and "send
//! WebSocket message" arrive with the overlay server (Phase 5) and "OBS action" with the OBS
//! integration (Phase 6); they are not part of the rule model until they can really run.

pub mod executor;
pub mod rule;
