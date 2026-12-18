//! The engine's mutable state, behind one lock. Never held across blocking work.

use glide_core::{BgTask, Feed, InterjectionGate, Phase, Permissions, ProviderView, Review, Snapshot, Stage, TaskStack, Verdict};
use glide_core::Rect;
use std::sync::mpsc::Sender;

/// A review the agent is blocked on, and where to send the verdict.
pub struct PendingReview {
    pub review: Review,
    pub reply: Sender<Verdict>,
}

#[derive(Default)]
pub struct State {
    pub phase: Phase,
    pub provider: ProviderView,
    pub permissions: Permissions,
    pub stack: TaskStack,
    pub feed: Feed,
    pub narration: String,
    pub review: Option<PendingReview>,
    pub stage: Stage,
    pub background: Vec<BgTask>,
    pub gate: InterjectionGate,
    /// Notices for the agent, delivered with its next tool result.
    pub inbox: Vec<String>,
    /// Where the panel is, so clicks on it don't count as the user taking over.
    pub panel: Option<Rect>,
    pub panel_has_keys: bool,
    pub next_id: u64,
}

impl State {
    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            phase: self.phase.clone(),
            provider: self.provider.clone(),
            permissions: self.permissions,
            task: self.stack.current().cloned(),
            paused_tasks: self.stack.paused().to_vec(),
            background: self.background.clone(),
            feed: self.feed.items(),
            narration: self.narration.clone(),
            review: self.review.as_ref().map(|r| r.review.clone()),
            stage: self.stage.clone(),
        }
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.phase, Phase::Paused { .. })
    }

    /// Resolve an open review (no-op if none).
    pub fn close_review(&mut self, verdict: Verdict) {
        if let Some(p) = self.review.take() {
            let _ = p.reply.send(verdict);
        }
    }

    /// Everything waiting for the agent, as one block to put in front of a tool result.
    pub fn take_notices(&mut self) -> Option<String> {
        let mut lines = Vec::new();
        if let Some(words) = self.gate.take() {
            lines.push(format!("⚠ The user said while you worked: “{words}”. Apply it before going on (see “When the user speaks while you work”)."));
        }
        lines.append(&mut self.inbox);
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}
