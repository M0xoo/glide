//! Everything the UI renders, as one cloneable value. The engine publishes a new snapshot
//! whenever something changes; views never reach into engine internals.

use crate::{BgTask, FeedItem, Review, Stage, Task};

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    /// Starting the agent session.
    #[default]
    Starting,
    /// Ready for a request.
    Idle,
    /// The agent is thinking (no tool running).
    Thinking,
    /// The agent is acting on screen.
    Acting,
    /// Waiting for the user to confirm or answer.
    Waiting,
    /// Stopped by the user; resumable.
    Paused { took_over: bool },
    /// The agent can't run (not installed, signed out, permissions missing).
    Offline { reason: String },
}

impl Phase {
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Thinking | Self::Acting | Self::Waiting)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    pub accessibility: bool,
    pub screen_recording: bool,
}

impl Permissions {
    pub fn all_granted(&self) -> bool {
        self.accessibility && self.screen_recording
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderView {
    pub label: String,
    /// What the panel says when the provider can't run because of setup: "Sign in to Claude",
    /// "Add your OpenAI key", "Start Ollama". Empty when something else stopped it.
    pub fix: String,
    pub model: String,
    pub ready: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub phase: Phase,
    pub provider: ProviderView,
    pub permissions: Permissions,
    pub task: Option<Task>,
    pub paused_tasks: Vec<Task>,
    pub background: Vec<BgTask>,
    pub feed: Vec<FeedItem>,
    /// The agent's current sentence, streaming.
    pub narration: String,
    pub review: Option<Review>,
    pub stage: Stage,
    pub voice: crate::VoiceView,
    /// Where Glide's panel is on screen: nothing on the stage may cover it.
    pub panel: Option<crate::Rect>,
    /// Glide's latest answer worth reading (Markdown), shown in full until dismissed or the
    /// user moves on.
    pub reply: Option<Reply>,
    /// Training Glide to the user's voice, while they do (see `glide_core::training`).
    pub training: Option<crate::training::Training>,
    /// Watches running on this Mac (the `watch` tool), oldest first.
    pub watching: Vec<crate::Watching>,
    /// Hard questions a stronger model is working on (the `ask_expert` tool), oldest first.
    pub thinking: Vec<crate::Thinking>,
}

/// An answer from Glide: something the screen doesn't show (a finding, a number, a summary).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub id: u64,
    /// Markdown.
    pub text: String,
}
