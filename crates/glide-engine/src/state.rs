//! The engine's mutable state, behind one lock. Never held across blocking work.

use glide_core::{BgTask, Feed, InterjectionGate, Phase, Permissions, ProviderView, Reply, Review, Snapshot, Stage, TaskStack, Transcript, Verdict, VoiceView};
use std::time::Instant;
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
    /// The pick on show (`stage.picked`) has gone to the agent: it clears when the turn ends.
    pub pick_sent: bool,
    /// The user is dragging out a pick: their pointer is picking, not taking over.
    pub picking: bool,
    /// When the user last typed into the panel while Glide worked (engine clock), so Glide
    /// doesn't take the keyboard from them mid-sentence.
    pub panel_typed_ms: Option<u64>,
    pub next_id: u64,
    /// Voice input as shown, the words so far, and how the mic was opened.
    pub voice: VoiceView,
    pub transcript: Transcript,
    /// The recognizer's utterance the transcript belongs to.
    pub utt: Option<u64>,
    /// Hands-free: a turn that ended and is settling its last words before it's sent, while
    /// the mic already takes the next.
    pub closing: Transcript,
    pub talk: Talk,
    /// The current utterance began hands-free (its stray words are filtered as such).
    pub opened_hands_free: bool,
    /// Engine clock (ms) of the last loud input, to tell when a hands-free speaker paused.
    pub last_loud_ms: u64,
    /// When the current stretch of sound began (hands-free, sound alone holds Glide's next
    /// action only briefly: longer, it takes words that are the user's).
    pub loud_since_ms: u64,
    /// The user asked a question mid-task; the agent's next message may answer it.
    pub reply_due: bool,
    /// When the user last approved a confirmation (engine clock) and how risky it was, so a
    /// guarded action they just approved isn't asked about twice.
    pub approved: Option<(u64, glide_core::Risk)>,
    /// The user's latest message asked for information, so the turn's answer may be shown.
    pub asked: bool,
    /// The agent's latest message this turn, captioned at the end only if it is worth it.
    pub last_reply: Option<String>,
    /// The answer on show in the panel.
    pub reply: Option<Reply>,
    /// The user said "keep going" / "finish it": how many more times Glide sends the agent
    /// back to work when it ends a turn before the task is over.
    pub to_the_end: Option<u32>,
    /// Names on screen, read when the user starts talking, so what they say about the screen
    /// is heard right (glide_core::vocab); when they were read (engine clock); a read is on.
    pub screen_words: Vec<String>,
    pub screen_words_ms: Option<u64>,
    pub reading_screen: bool,
    /// What the recognizer made of the latest thing said (see [`Heard`]).
    pub heard: Option<Heard>,
    /// The last request that went to the agent by voice: what a "no, I said …" corrects.
    pub last_voice_request: Option<Heard>,
    /// When an arrow key last went out (engine clock), by the user's word or the agent's act.
    pub arrow_ms: Option<u64>,
    /// How loud the person at the Mac was lately (the peak RMS of their words) and when
    /// (engine clock): what a voice across the room is measured against.
    pub speaker_peak: f32,
    pub speaker_peak_ms: u64,
    /// What of the open hands-free turn already went to the agent, sent as soon as it was a
    /// finished sentence (see `voice::send_early`).
    pub sent_early: Vec<Early>,
    /// The pause (by when its sound stopped, engine clock) the recognizer was last asked to
    /// settle the words of.
    pub settled_pause_ms: u64,
    /// How long this user pauses mid-thought (glide_core::pacing), and the waits that makes.
    pub pauses: glide_core::Pauses,
    pub pacing: glide_core::Pacing,
    /// Hands-free, the turn that just ended on a pause (what its words sounded like, and when
    /// it ended): if they go on at once, it was cut off.
    pub cut: Option<(glide_core::PauseKind, u64)>,
    /// A pause sound ended, held until words show it was the user going on (see voice.rs).
    pub pause: Option<PendingPause>,
}

/// A pause in a hands-free turn that sound ended (engine clock), not yet confirmed by words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingPause {
    pub kind: glide_core::PauseKind,
    pub started_ms: u64,
    pub resumed_ms: u64,
    /// When the turn it cut off ended, if it did.
    pub cut_ended_ms: Option<u64>,
    /// Words in the live turn when it began.
    pub words: usize,
}

/// A finished sentence of a hands-free turn that went to the agent before the turn ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Early {
    /// The utterance it was said in.
    pub u: u64,
    /// The turn's settled pieces it covered (`from..from + pieces`): the others are still to send.
    pub from: usize,
    pub pieces: usize,
    pub text: String,
}

impl Early {
    pub fn covered(&self) -> std::ops::Range<usize> {
        self.from..self.from + self.pieces
    }
}

/// How long after an arrow key arrows count as in play.
const ARROWS_IN_PLAY_MS: u64 = 120_000;

/// How the mic is open.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Talk {
    #[default]
    Idle,
    /// Push-to-talk: the talk key is held.
    Held { since: Instant },
    /// Hands-free: the mic stays on and each pause sends what was said.
    HandsFree,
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
            voice: self.voice.clone(),
            panel: self.panel,
            reply: self.reply.clone(),
        }
    }

    /// Show an answer in the panel (replacing the last one).
    pub fn show_reply(&mut self, text: &str) {
        let id = self.next_id();
        self.reply = Some(Reply { id, text: text.trim().to_string() });
    }

    /// An arrow key went out a moment ago (a game, a list): a lone "right" is then a move.
    pub fn arrows_in_play(&self, now_ms: u64) -> bool {
        self.arrow_ms.is_some_and(|t| now_ms.saturating_sub(t) < ARROWS_IN_PLAY_MS)
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.phase, Phase::Paused { .. })
    }

    /// The user picked something: the answer to an open request to point, else it waits for
    /// their next message.
    /// Returns whether it answered the agent.
    pub fn picked(&mut self, pick: glide_core::Pick) -> bool {
        self.stage.picked = Some(pick);
        self.picking = false;
        let asked = self.asked_to_point();
        // An answer is with the agent already: its ring goes when the turn ends.
        self.pick_sent = asked;
        if asked {
            self.close_review(Verdict::Picked { pick, said: None });
        }
        asked
    }

    /// The user let go without picking: an open request to point is declined.
    pub fn pick_cancelled(&mut self) {
        self.picking = false;
        if self.asked_to_point() {
            self.close_review(Verdict::Denied);
        }
    }

    pub fn asked_to_point(&self) -> bool {
        self.review.as_ref().is_some_and(|r| r.review.kind == glide_core::ReviewKind::Point)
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

/// What the recognizer made of something said, and what Glide made of that.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    /// The recognizer's first reading.
    pub first: String,
    /// Its other readings.
    pub alts: Vec<String>,
    /// What Glide corrected, as (heard, meant).
    pub fixes: Vec<(String, String)>,
    /// The text it became (what goes to the router).
    pub text: String,
    /// When (engine clock).
    pub at_ms: u64,
}
