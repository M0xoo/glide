//! Agent providers.
//!
//! A provider runs agent sessions on a subscription the user already has. Today that is the
//! Claude Code CLI; another CLI (Codex, Gemini, …) is one more module that implements
//! [`Provider`] and one more line in [`registry`]. Nothing above this crate knows which
//! provider is in use.

mod cli_env;
pub mod claude;
mod types;

pub use types::*;

use std::sync::Arc;

/// Every provider Glide knows about, in the order the settings UI lists them.
pub fn registry() -> Vec<Arc<dyn Provider>> {
    vec![Arc::new(claude::ClaudeCli::default())]
}

/// Look a provider up by its [`Provider::id`].
pub fn by_id(id: &str) -> Option<Arc<dyn Provider>> {
    registry().into_iter().find(|p| p.id() == id)
}
