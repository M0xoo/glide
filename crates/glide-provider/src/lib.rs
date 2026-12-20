//! Agent providers.
//!
//! A provider runs agent sessions: on a subscription the user already has (the Claude Code,
//! Codex, Gemini and Antigravity CLIs), on an API key (OpenAI, OpenRouter), or on a model on this Mac
//! (Ollama). Another one is one more module that implements [`Provider`] and one more line in
//! [`registry`]. Nothing above this crate knows which provider is in use.

pub mod api;
pub(crate) mod acp;
pub mod antigravity;
mod cli_env;
pub mod claude;
pub mod codex;
pub mod gemini;
pub mod keys;
mod types;

pub use types::*;

use std::sync::{Arc, OnceLock};

/// Every provider Glide knows about, in the order the settings sheet lists them. Built once.
pub fn registry() -> Vec<Arc<dyn Provider>> {
    static ALL: OnceLock<Vec<Arc<dyn Provider>>> = OnceLock::new();
    ALL.get_or_init(|| {
        vec![
            Arc::new(claude::ClaudeCli::default()) as Arc<dyn Provider>,
            Arc::new(codex::CodexCli::default()),
            Arc::new(gemini::GeminiCli::default()),
            Arc::new(antigravity::Antigravity::default()),
            Arc::new(api::openai()),
            Arc::new(api::openrouter()),
            Arc::new(api::ollama()),
        ]
    })
    .clone()
}

/// Look a provider up by its [`Provider::id`].
pub fn by_id(id: &str) -> Option<Arc<dyn Provider>> {
    registry().into_iter().find(|p| p.id() == id)
}
