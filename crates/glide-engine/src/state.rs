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
    pub watching: Vec<glide_core::Watching>,
    /// Questions experts are working on (`ask_expert`), for the panel.
    pub experts: Vec<crate::background::Expert>,
    /// The last few things the user asked of the agent: an expert hears them too.
    pub requests: Vec<String>,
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
    /// When the user last typed (engine clock), anywhere: a question doesn't take the keyboard
    /// from them mid-sentence.
    pub typed_ms: Option<u64>,
    /// When the user last moved the mouse or typed (engine clock), anywhere.
    pub user_input_ms: Option<u64>,
    /// A watch's `then` script is running (it runs only while Glide is idle).
    pub scripting: bool,
    /// The user moved, typed or asked something while it ran: it stops.
    pub script_interrupted: bool,
    pub next_id: u64,
    /// Voice input as shown, the words so far, and how the mic was opened.
    pub voice: VoiceView,
    pub transcript: Transcript,
    /// Who heard the words about to be sent ([`glide_voice::VoiceEvent::Source`]).
    pub heard_by: Option<String>,
    /// The recognizer's utterance the transcript belongs to.
    pub utt: Option<u64>,
    /// Hands-free: a turn that ended and is settling its last words before it's sent, while
    /// the mic already takes the next.
    pub closing: Transcript,
    pub talk: Talk,
    /// All said so far in an utterance, as the quicker recognizer hears it: only the head start
    /// goes by it ([`glide_voice::VoiceEvent::Early`]).
    pub early: (u64, String),
    /// …of the turn being settled, until it's sent.
    pub closing_early: String,
    /// What Glide started on of the turn being said ([`crate::headstart`]).
    pub head: Option<crate::headstart::Head>,
    /// The whole of a request the agent is still on the first part of: it goes with its next tool
    /// result, or as its next message if the turn ends first.
    pub rest: Option<Rest>,
    /// The words last looked at for a head start in a pause.
    pub head_tried: String,
    /// …and those last given to the agent to think on in one.
    pub ahead_tried: String,
    /// What became of the agent's thinking ahead.
    pub ahead: crate::headstart::Ahead,
    /// For the voice log: what the head start did this turn (or why it didn't), and when (engine ms).
    pub head_log: Option<(String, u64)>,
    /// The words the judge was last asked about, and how many times it was asked this turn.
    pub head_asked: String,
    /// A move the judge found whole at the last word heard: it starts if they go quiet there.
    pub head_waits: Option<(crate::judge::Ask, crate::judge::Start)>,
    /// The newest of those it has answered.
    pub head_judged: String,
    pub head_asks: u32,
    /// What's being said begins with a thing to do, the judge says: it waits for the next one.
    pub head_do: bool,
    /// Which turn the head start is on (each one's judge answers are its own), and the newest
    /// question answered in it.
    pub head_turn: u64,
    pub head_answered: u64,
    /// The current utterance began hands-free (its stray words are filtered as such).
    pub opened_hands_free: bool,
    /// Engine clock (ms) of the last loud input, to tell when a hands-free speaker paused.
    pub last_loud_ms: u64,
    /// When the current stretch of sound began (hands-free, sound alone holds Glide's next
    /// action only briefly: longer, it takes words that are the user's).
    pub loud_since_ms: u64,
    /// When the user last approved a confirmation (engine clock) and how risky it was, so a
    /// guarded action they just approved isn't asked about twice.
    pub approved: Option<(u64, glide_core::Risk)>,
    /// The agent's latest message this turn, captioned at the end only if it is worth it.
    pub last_reply: Option<String>,
    /// What the agent last showed the user this turn (`tell_user`).
    pub last_told: Option<String>,
    /// The answer on show in the panel.
    pub reply: Option<Reply>,
    /// The user said "keep going" / "finish it": how many more times Glide sends the agent
    /// back to work when it ends a turn before the task is over.
    pub to_the_end: Option<u32>,
    /// Glide stopped the agent's turn and its end hasn't come yet. Words said meanwhile start
    /// another turn, which the old one's end must not end.
    pub stopping: bool,
    /// The agent has a turn running: a message went out and its end hasn't come. Not the same
    /// as a busy panel, which Glide opening an app by itself makes too.
    pub turn_on: bool,
    /// The turn on started with the user's words and has neither acted nor shown them anything
    /// yet: if it ends so, its closing words are its answer (a model may answer "**95**" in
    /// plain text, which nobody would see).
    pub quiet_turn: bool,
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
    /// How long this user pauses mid-thought (glide_core::pacing), and the waits that makes.
    pub pauses: glide_core::Pauses,
    pub pacing: glide_core::Pacing,
    /// Hands-free, the turn that just ended on a pause (what its words sounded like, and when
    /// it ended): if they go on at once, it was cut off.
    pub cut: Option<(glide_core::PauseKind, u64)>,
    /// The pause (by when the sound before it ended) the end-of-turn model was asked about, and
    /// its answer once it came.
    pub turn_judged: Option<(u64, Option<f32>)>,
    /// Settings: a pause that sounds finished ends the turn soon ([`crate::settings::Settings`]).
    pub smart_turn: bool,
    /// A pause sound ended, held until words show it was the user going on (see voice.rs).
    pub pause: Option<PendingPause>,
    /// Training Glide to the user's voice: what they say goes to it, not the agent.
    pub training: Option<glide_core::training::Training>,
    /// Training was stopped mid-phrase: that many turns still on their way (a phrase read just
    /// before Done, maybe in two parts) are the session's, not requests, until the deadline.
    pub training_tail: u8,
    pub training_tail_until_ms: u64,
    /// Hands-free was off before training turned it on: turned off again after.
    pub training_turned_on_voice: bool,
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
            training: self.training.clone(),
            watching: self.watching.clone(),
            thinking: self.experts.iter().map(|e| e.view.clone()).collect(),
        }
    }

    /// Show an answer in the panel (replacing the last one).
    pub fn show_reply(&mut self, text: &str) {
        let id = self.next_id();
        self.reply = Some(Reply { id, text: text.trim().to_string() });
        self.ahead.shown = self.head.is_some().then_some(id);
    }

    /// An arrow key went out a moment ago (a game, a list): a lone "right" is then a move.
    pub fn arrows_in_play(&self, now_ms: u64) -> bool {
        self.arrow_ms.is_some_and(|t| now_ms.saturating_sub(t) < ARROWS_IN_PLAY_MS)
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.phase, Phase::Paused { .. })
    }

    /// The agent may do nothing: it's paused, or its task was dropped and the turn that was on
    /// it hasn't ended yet (a call of it may still be on its way).
    pub fn is_halted(&self) -> bool {
        self.is_paused() || self.stopping && self.phase == Phase::Idle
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
        let mut lines = Vec::from_iter(self.rest.take().map(|r| r.message));
        if let Some(words) = self.gate.take() {
            if std::mem::take(&mut self.ahead.unheard) {
                // What was planned along with this call hasn't heard it.
                self.ahead.refused = Some(std::time::Instant::now());
            }
            lines.push(format!("⚠ The user said while you worked: “{words}”. Apply it before going on (see “When the user speaks while you work”)."));
        }
        lines.append(&mut self.inbox);
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

/// The whole of a request, for an agent that has its first part.
#[derive(Clone, Debug, PartialEq)]
pub struct Rest {
    /// What the user said.
    pub said: String,
    /// What the agent gets.
    pub message: String,
    /// With parts of what they're still saying in it: what the agent had before those.
    pub had: Option<String>,
    /// It begins with a part that only opens this app or site, in these words.
    pub opens: Option<(String, String)>,
    /// What waited before those parts joined it: an earlier request.
    pub older: Option<Box<Rest>>,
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
    /// Who heard it, when it isn't simply Apple ("claude, 57 ms").
    pub by: Option<String>,
    /// The text it became (what goes to the router).
    pub text: String,
    /// When (engine clock).
    pub at_ms: u64,
}
