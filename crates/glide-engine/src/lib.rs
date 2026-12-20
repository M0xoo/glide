//! The Glide engine.
//!
//! It owns the agent sessions (through a [`glide_provider::Provider`]), the MCP tool server
//! the foreground agent drives the computer with, the routing of everything the user says,
//! and publishes a [`glide_core::Snapshot`] for the UI whenever something changes.
//!
//! Threads: one pump per agent session, one per MCP request, the input watcher and the
//! publisher. All of them meet in `Inner::state`, a single lock never held while blocking.

mod background;
mod engine;
mod foreground;
mod headstart;
mod inner;
mod learning;
mod profile;
mod prompts;
mod publisher;
mod route;
pub mod settings;
mod soundalikes;
mod state;
mod takeover;
#[cfg(test)]
mod testing;
mod tools;
mod trace;
mod training;
mod voice;

pub use engine::Engine;
pub use settings::{Pace, Settings};
