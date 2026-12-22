//! The panel: one slim line at the bottom of the screen. A status dot, the input, and at most
//! a couple of buttons for whatever needs the user right now. A long drag anywhere on it moves
//! it (`crate::drag`).
//! Everything else happens on the user's screen (the stage).

mod composer;
mod controls;
mod question;
mod reply;
mod training;
pub mod wave;
pub mod widgets;

use crate::theme::{self, size};
use glide_core::{Phase, Rect, ReviewKind, Snapshot};
use glide_engine::Engine;
use rune::{col, row, Cx, El, Shadow, SystemMaterial, TextEdit};

pub struct Panel {
    /// `None` in headless snapshots and tests.
    pub engine: Option<Engine>,
    pub snap: Snapshot,
    pub draft: TextEdit,
    /// Where the panel is on screen (global points) and whether it has the keyboard; the
    /// engine uses both to tell the user typing to Glide from the user taking over.
    pub frame: Option<Rect>,
    pub focused: bool,
    /// The user is picking something on screen (`crate::picker`); mirrored for the button.
    pub picking: bool,
    /// The watch whose tip is open (a click on its chip's time).
    pub watch_tip: Option<u64>,
    /// The open question, as the keyboard answers it.
    pub asking: Option<question::Asking>,
    /// The user's voice, as the line draws it.
    pub wave: wave::Wave,
}

/// What a new snapshot means for the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keys {
    Leave,
    /// A question opened: the panel takes the keyboard, so it can be answered at once.
    Take,
    /// It's answered: the keyboard goes back to the app that had it.
    GiveBack,
}

/// Typed this recently (ms), the user is mid-sentence in another app: a question leaves the
/// keyboard there (⌥Space brings it over).
const TYPING_MS: u64 = 1_500;

impl Panel {
    pub fn new(engine: Option<Engine>) -> Self {
        Self { engine, snap: Snapshot::default(), draft: TextEdit::new(""), frame: None, focused: false, picking: false, watch_tip: None, wave: Default::default(), asking: None }
    }

    /// Show the engine's new snapshot; the caller moves the keyboard as it says.
    pub fn show(&mut self, snap: Snapshot) -> Keys {
        let v = &snap.voice;
        self.wave.hear(v.level, v.is_listening() && (v.speaking || !v.text.is_empty()));
        self.snap = snap;
        let before = self.asking.as_ref().map(|a| a.id);
        let Some(r) = &self.snap.review else {
            let took = self.asking.take().is_some_and(|a| a.took_keys);
            return if took && self.focused && self.draft.text.is_empty() { Keys::GiveBack } else { Keys::Leave };
        };
        if before == Some(r.id) {
            return Keys::Leave;
        }
        let mut asking = question::Asking::new(r, std::time::Instant::now());
        let typing = self.engine.as_ref().is_some_and(|e| e.typed_within(TYPING_MS));
        let take = question::wants_keys(r) && !self.focused && !self.picking && !typing;
        // One question right after another: still to give back.
        asking.took_keys = take || (self.focused && self.asking.as_ref().is_some_and(|a| a.took_keys));
        self.asking = Some(asking);
        if take { Keys::Take } else { Keys::Leave }
    }

    /// Run `f` against the engine if there is one.
    pub fn with_engine(&self, f: impl FnOnce(&Engine)) {
        if let Some(e) = &self.engine {
            f(e);
        }
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.report_frame();
    }

    /// "Listening" is the idle state: while the agent works or is paused, the line says so (the
    /// mic button shows it's listening), and the level only shows once the user actually starts talking.
    pub fn shows_listening(&self) -> bool {
        let v = &self.snap.voice;
        v.is_listening() && (!v.text.is_empty() || v.speaking || !(self.snap.phase.is_busy() || self.is_paused()))
    }

    /// The user is being heard, and hasn't typed anything (that stays in view).
    pub fn shows_wave(&self) -> bool {
        let v = &self.snap.voice;
        v.is_listening() && (v.speaking || !v.text.is_empty()) && self.draft.text.is_empty()
    }

    fn is_paused(&self) -> bool {
        matches!(self.snap.phase, Phase::Paused { .. })
    }

    /// A watch or an expert has its chip in the line. Not while paused: Done and Continue need
    /// the room, and it's back once the user has picked one.
    fn shows_side_chip(&self) -> bool {
        !self.is_paused() && !(self.snap.thinking.is_empty() && self.snap.watching.is_empty())
    }

    fn report_frame(&self) {
        self.with_engine(|e| e.set_panel(self.frame, self.focused));
    }

    /// What the line says when the input is empty: a word or two. The details are on screen.
    /// While the user talks, nothing: their voice shows as a wave (`wave`), never their words.
    fn prompt(&self) -> String {
        if self.shows_wave() {
            return String::new();
        }
        if self.snap.training.is_some() {
            return "Read the phrase above".into();
        }
        if self.shows_listening() {
            return "Listening".into();
        }
        if let Some(r) = &self.snap.review {
            return match r.kind {
                ReviewKind::Confirm { .. } => "Or say what to change",
                ReviewKind::Ask { .. } => "Or type an answer",
                ReviewKind::Point => "Point at it, or type",
            }
            .into();
        }
        let p = self.snap.permissions;
        let beside = self.shows_side_chip();
        match &self.snap.phase {
            Phase::Offline { .. } if !self.snap.provider.fix.is_empty() => return self.snap.provider.fix.clone(),
            Phase::Offline { .. } => return format!("Can't start {}", self.snap.provider.label),
            _ if !p.all_granted() => "Needs permissions",
            Phase::Paused { .. } => "Paused",
            Phase::Starting => "Starting…",
            // Beside a chip there's room for less (and Stop and the dot say it too).
            ph if ph.is_busy() && beside => "…",
            ph if ph.is_busy() => "Working…",
            _ if self.snap.stage.picked.is_some() => "Ask about it…",
            _ if beside => "Ask…",
            _ => "Ask Glide…",
        }
        .into()
    }
}

/// What opens beside the line (above it, or `below`): a question waiting for the user first,
/// else Glide's answer.
fn card(s: &Panel, below: bool) -> Option<El> {
    // A drag that starts where a reply's text was must not count as on text once it's gone.
    if s.snap.review.is_some() || s.snap.reply.is_none() {
        crate::drag::set_reply_rect(None);
    }
    // Asked to point: the question is on screen with the picker, not in a card too.
    if s.snap.review.as_ref().is_some_and(|r| r.kind == glide_core::ReviewKind::Point) {
        return None;
    }
    if let (None, Some(t)) = (&s.snap.review, &s.snap.training) {
        return Some(training::view(t, below));
    }
    match (&s.snap.review, &s.snap.reply) {
        (Some(r), _) => Some(question::view(s, r, below)),
        (None, Some(r)) => Some(reply::view(r, below)),
        (None, None) => None,
    }
}

pub fn view(s: &Panel, _cx: &mut Cx<Panel>) -> El {
    let line = row()
        .key("line")
        .w_full()
        // Done, Continue and the mic beside “Paused”: a little closer, so it all fits.
        .gap(if s.is_paused() { 5.0 } else { 8.0 })
        .items_center()
        .pl(14.0)
        .pr(7.0)
        .py(7.0)
        .child(controls::status_dot(s))
        .children(controls::expert_chip(s).filter(|_| s.shows_side_chip()))
        .children(controls::watch_chip(s).filter(|_| s.shows_side_chip()))
        .children(controls::picked_chip(s).filter(|_| !s.is_paused()))
        .child(composer::view(s))
        .children(controls::view(s));
    // The card opens on the side with room: above the line, or below it when the panel is
    // parked near the top of the screen (crate::dock).
    let below = crate::dock::card_below();
    let (above, under) = if below { (None, card(s, below)) } else { (card(s, below), None) };
    let tip = controls::watch_tip(s);
    let (tip_above, tip_under) = if below { (None, tip) } else { (tip, None) };
    col()
        .key("panel")
        .w_full()
        .children(above)
        .children(tip_above)
        .child(line)
        .children(tip_under)
        .children(under)
        .radius(size::PANEL_RADIUS)
        .continuous_corners()
        .clip_rounded(size::PANEL_RADIUS)
        .fill(theme::frost())
        .border(1.0, theme::hairline())
        .box_shadow(Shadow::core_animation(0.0, 0.5, 1.5, theme::BLACK.alpha(0.35)))
        .box_shadow(Shadow::core_animation(0.0, 10.0, 24.0, theme::BLACK.alpha(0.4)))
        .system_material(SystemMaterial::Glass)
        .motion(theme::SNAPPY)
        .on_screen_layout(|s: &mut Panel, [x, y, w, h]: [f32; 4]| {
            let frame = Some(Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h)));
            if s.frame != frame {
                s.frame = frame;
                s.report_frame();
            }
        })
}
