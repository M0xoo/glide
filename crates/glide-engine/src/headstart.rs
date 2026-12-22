//! Starts on what the user is saying before they've finished saying it.
//!
//! Every time words come in, a small LLM ([`crate::judge`]: the provider's fastest model, Haiku
//! with Claude) is asked whether the first action in them is complete and can start now. It says
//! which words, and whether they only go somewhere. Glide then:
//!
//! - **opens an installed app** itself, when that's all the move is and Glide is free;
//! - otherwise gives the agent that part: as a new request, or mid-task as words said while it
//!   works;
//! - and asks about the words after it, so each part starts as it's said.
//!
//! What's left at the end has nothing after it: in the pause that may end the turn, the agent gets
//! it to think on, its actions held until the turn is over ([`think_ahead`]).
//!
//! Two rules stand over the model: nothing starts on its last word heard while they go on (the
//! judge must have seen what follows it, or they went quiet: "go back" is most often "go back to
//! …", so "to" isn't past it yet either), nor once what follows takes it back ("open Safari, no, Chrome").
//!
//! Nothing is ever cut out of what the user said. When their turn ends, the agent gets the whole
//! of it, as always, with a note of what is already done. That's what makes a head start safe to
//! take on words the recognizer may still change. An earlier version sent a sentence at a pause
//! and the rest as another message; half thoughts went to the agent (removed in 3c35bd3).
//!
//! Off with `GLIDE_HEAD_START=0`.

use crate::inner::Inner;
use crate::state::{State, Talk};
use crate::{prompts, route, voice};
use glide_core::{FeedKind, Phase};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What was started of the turn being said.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    /// Which head start this is: a late worker leaves a later one alone.
    pub id: u64,
    /// The user's words for everything started so far, from the first of them.
    pub said: String,
    /// …and for the latest part of it.
    pub part: String,
    pub what: Started,
    /// It's all they've said, given to the agent in a pause that may not be the end: it thinks,
    /// and what it wants to do waits for the turn's end ([`think_ahead`], [`hold`]).
    pub held: bool,
    /// What the agent had of it before this.
    pub done: Option<String>,
    /// How many parts were started this turn.
    pub parts: u8,
    /// Held: the head start it came after (0: none).
    pub base: u64,
    /// Held: all that was started before it, whoever did it.
    pub before: Option<String>,
    /// Held: the agent was given one part, and told that more follows.
    pub more: bool,
    /// Apps Glide opened for parts before this one that the agent hasn't heard of: (app, words).
    pub opened: Vec<(String, String)>,
}

impl Head {
    /// Every app Glide opened this turn that the agent hasn't heard of.
    pub fn apps(&self) -> Vec<(String, String)> {
        let mut all = self.opened.clone();
        if let Started::Opened(app) = &self.what {
            all.push((app.clone(), self.part.clone()));
        }
        all
    }
}

/// How the last thinking ahead went ([`think_ahead`]), by its head start's id.
#[derive(Clone, Debug, Default)]
pub struct Ahead {
    /// Let go: the user was done, or the judge cleared it.
    pub let_go: u64,
    /// Its turn was dropped: if its words haven't gone yet, they don't.
    pub dropped: u64,
    /// When an action planned for less than they said was last refused.
    pub refused: Option<Instant>,
    /// They went on, and the agent hasn't heard so yet: what it does next was planned before.
    pub unheard: bool,
    /// An answer it wrote, shown once they're done.
    pub reply: Option<String>,
    /// The answer on show, when it came while they were still talking: the rest of what they say
    /// doesn't put it away.
    pub shown: Option<u64>,
    /// The agent had a question on part of this turn, and was told to wait with it.
    pub asked: bool,
    /// The notes that go with a head start's message, until it leaves: the next one's if it never does.
    pub notes: Option<(u64, Vec<String>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Started {
    /// Glide is opening this app.
    Opening(String),
    /// The app is open.
    Opened(String),
    /// It didn't open: the turn goes on as if nothing was started.
    Failed,
    /// The agent is on its way to having it.
    Sending,
    /// The agent has it.
    Sent,
}

/// This much quiet after "Open Notes." and the judge is asked again, told they went quiet (the
/// turn itself ends after the user's learned pause, 1–1.7 s, and the answer takes ~0.6 s)…
const OPEN_QUIET_MS: u64 = 150;
/// …and this much with no full stop yet: "…in Chrome" may still come.
const OPEN_QUIET_OPEN_MS: u64 = 350;
/// In a pause this long after words that sound finished, the agent gets them to think on. The turn
/// itself ends after the user's learned pause (1–1.7 s): most of its first step fits in the rest.
const AHEAD_QUIET_MS: u64 = 350;
/// How long into a pause it waits for the judge's word on what was said, before that.
const ASKING_MAX_MS: u64 = 1_500;
/// The longest the agent's action waits for the user to finish.
const HOLD_MAX: Duration = Duration::from_secs(60);
/// An action planned with a refused one comes right behind it; one planned after hearing of the
/// refusal takes the model far longer than this.
const REFUSED_WITH: Duration = Duration::from_millis(300);
/// The turn's end waits this long at most for a head start still under way: an app's launch
/// (`OPEN_MAX` + `OPEN_SETTLE_MAX` in glide-desktop), or a session starting.
const SETTLE_MAX: Duration = Duration::from_secs(8);

fn on() -> bool {
    std::env::var("GLIDE_HEAD_START").map_or(true, |v| v != "0")
}

/// May something start now? Not while the user has stopped Glide or it's offline, nor while
/// it asks them something (their words are the answer) or is being taught.
fn free(s: &State) -> bool {
    matches!(s.talk, Talk::HandsFree | Talk::Held { .. })
        && s.head.as_ref().is_none_or(goes_on)
        && !matches!(s.phase, Phase::Paused { .. } | Phase::Offline { .. })
        && s.review.is_none()
        && s.training.is_none()
        && s.closing.is_empty()
        && !heard(s).is_empty()
        && !s.scripting
}

/// Parts started one after another in a turn, at most: a long story isn't a list of things to do.
const PARTS_MAX: u8 = 6;

/// This part is with whoever does it: the next one can start as soon as it's said.
fn goes_on(h: &Head) -> bool {
    !h.held && h.parts < PARTS_MAX && matches!(h.what, Started::Opened(_) | Started::Sent)
}

/// Which head start the words still to be judged come after (0: none yet).
fn base(s: &State) -> u64 {
    s.head.as_ref().map_or(0, |h| if h.held { h.base } else { h.id })
}

/// The words so far not started on: what the judge is asked about. Empty when the recognizer has
/// changed the ones that were beyond recognition (the whole request, at the end, sorts that out).
fn left(inner: &Inner, full: &str) -> String {
    let started = inner.read(|s| s.head.as_ref().and_then(|h| if h.held { h.before.clone() } else { Some(h.said.clone()) }));
    let Some(said) = started else { return full.to_string() };
    let words: Vec<&str> = full.split_whitespace().collect();
    // Words change after they were acted on ("Delta" becomes "go to"): what follows them is still
    // new, and the user is still saying it.
    let rest = after(full, &said).or_else(|| place(&words, &said).map(|at| words[at..].join(" "))).unwrap_or_default();
    // "…and then": it only joins what follows to what was started.
    let joins = |w: &&str| matches!(w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().as_str(), "" | "and" | "then");
    rest.split_whitespace().skip_while(joins).collect::<Vec<_>>().join(" ")
}

/// The words so far: the main recognizer's, and after them what only the quicker one has yet.
/// Where both have heard it, the main one is right more often ("Delta chess.com" for "go to
/// chess.com", said in a room).
fn heard(s: &State) -> Vec<String> {
    let (u, early) = &s.early;
    let early = if s.utt == Some(*u) { early.as_str() } else { "" };
    if s.transcript.is_empty() {
        return if early.is_empty() { Vec::new() } else { vec![early.to_string()] };
    }
    s.transcript.readings().iter().map(|r| joined(r, early)).collect()
}

/// `main`, then what `early` has after it. The main recognizer spells its last word out letter by
/// letter ("my documents f"): that word is the quicker one's, when it has it whole.
fn joined(main: &str, early: &str) -> String {
    let (mut m, e): (Vec<&str>, Vec<&str>) = (main.split_whitespace().collect(), early.split_whitespace().collect());
    // Nothing in common where they should meet: by count.
    let at = place(&e, main).unwrap_or(m.len()).min(e.len());
    if let (Some(last), Some(whole)) = (m.last_mut(), at.checked_sub(1).map(|i| e[i])) {
        if bare(whole).len() > bare(last).len() && bare(whole).starts_with(&bare(last)) {
            *last = whole;
        }
    }
    m.extend(&e[at..]);
    m.join(" ")
}

/// Where in `words` what follows `part` begins, when they're two hearings of the same speech: one
/// of `part`'s last words, near where it should be.
fn place(words: &[&str], part: &str) -> Option<usize> {
    let part: Vec<String> = part.split_whitespace().map(bare).filter(|w| !w.is_empty()).collect();
    let n = part.len();
    (0..n.min(3)).find_map(|k| {
        let at = n - 1 - k;
        let near = |i: &usize| i.abs_diff(at) <= 2 && bare(words[*i]) == part[at];
        let i = (0..words.len()).filter(near).min_by_key(|i| i.abs_diff(at))?;
        // The words after that one, split another way: "Roadmap" and "road map", "chess.com" and
        // "chess dot com".
        let (rest, mut same, mut j) = (part[at + 1..].concat(), String::new(), i + 1);
        while let Some(w) = words.get(j).map(|w| bare(w)).filter(|w| w == "dot" || !w.is_empty() && rest[same.len()..].starts_with(w.as_str())) {
            if w != "dot" {
                same += &w;
            }
            j += 1;
        }
        Some(if !rest.is_empty() && same == rest { j } else { (i + 1 + k).min(words.len()) })
    })
}

fn bare(w: &str) -> String {
    w.chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>().to_lowercase()
}

/// Listening starts (or the provider changed): the judge's session starts now, not on the first
/// words.
pub fn warm(inner: &Arc<Inner>) {
    if on() && crate::judge::available(inner) {
        crate::judge::warm(inner);
    }
}

/// Whether a head start may still be taken this turn.
pub(crate) fn open_to_start(inner: &Inner) -> bool {
    inner.read(|s| free(s) || held(s))
}

/// New words came in: the judge is asked about them.
pub fn on_words(inner: &Arc<Inner>) {
    if !on() || !open_to_start(inner) || !crate::judge::available(inner) {
        return;
    }
    let text = left(inner, &so_far(inner));
    if text.split_whitespace().count() < 2 {
        return;
    }
    let mut new = false;
    inner.update_quiet(|s| {
        new = s.head_asked != text;
        s.head_asked.clone_from(&text);
        false
    });
    if new {
        ask(inner, text, false);
    }
}

/// The user has been quiet a moment (called a few times a second): the judge is asked again,
/// told so.
pub fn on_quiet(inner: &Arc<Inner>, now_ms: u64) {
    if !on() || !crate::judge::available(inner) {
        return;
    }
    let due = inner.update_quiet(|s| {
        let text = s.transcript.text();
        let wait = quiet_for(&text);
        let due = (free(s) || held(s)) && s.last_loud_ms != 0 && now_ms.saturating_sub(s.last_loud_ms) >= wait && s.head_tried != text && !trails_off(&text);
        if due {
            s.head_tried = s.transcript.text();
        }
        due
    });
    if due {
        let text = left(inner, &so_far(inner));
        // The quicker recognizer may have the "um" first.
        if trails_off(&text) {
            return;
        }
        // The judge found these words a whole move already, and only the quiet was missing.
        let waits = inner.update(|s| s.head_waits.take()).filter(|(a, _)| inner.read(|s| a.turn == s.head_turn && a.base == base(s)) && same_words(&a.text, &text));
        if let Some((ask, start)) = waits {
            return act_on(inner, &crate::judge::Ask { quiet: true, ..ask }, Some(start), 0);
        }
        if !text.trim().is_empty() {
            ask(inner, text, true);
        }
    }
}

/// How long they must be quiet after `text` for it to be all of it, for now.
fn quiet_for(text: &str) -> u64 {
    if text.trim_end().ends_with(['.', '!', '?']) { OPEN_QUIET_MS } else { OPEN_QUIET_OPEN_MS }
}

/// The user has gone quiet and `text` is still the last they said.
fn quiet_on(inner: &Inner, text: &str) -> bool {
    let now = inner.now_ms();
    !trails_off(text) && inner.read(|s| s.last_loud_ms != 0 && now.saturating_sub(s.last_loud_ms) >= quiet_for(&s.transcript.text())) && same_words(&left(inner, &so_far(inner)), text)
}

/// Asks the judge about `text`, stamped with this turn and its place in line.
fn ask(inner: &Arc<Inner>, text: String, quiet: bool) {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (turn, base) = inner.read(|s| (s.head_turn, base(s)));
    crate::judge::ask(inner, crate::judge::Ask { text, quiet, turn, seq, base });
}

/// The judge's answer to `ask`, `ms` after it was asked: the first action to start, if any.
pub(crate) fn decided(inner: &Arc<Inner>, ask: &crate::judge::Ask, answer: Option<crate::judge::Start>, ms: u64) {
    act_on(inner, ask, answer, ms);
    // Only now: a pause noticed in between ([`think_ahead`]) would hand the agent what Glide is
    // about to start.
    inner.update_quiet(|s| {
        if s.head_asked == ask.text {
            s.head_judged.clone_from(&ask.text);
        }
        false
    });
}

fn act_on(inner: &Arc<Inner>, ask: &crate::judge::Ask, answer: Option<crate::judge::Start>, ms: u64) {
    // About another turn, or older than an answer already in: what it judged has moved on.
    let current = inner.read(|s| ask.turn == s.head_turn && ask.seq >= s.head_answered && ask.base == base(s));
    if !current {
        return;
    }
    // The recognizer may have changed its words since: what starts must still be what's said,
    // and not taken back by what followed.
    let full = so_far(inner);
    let now = left(inner, &full);
    let wait = answer.is_none();
    let start = answer.and_then(|start| {
        // Its last word may not be the last: "go back" was "go back to Wisp" 13 times in 15, and "a
        // folder called Invoices" went on "2026". So the judge must have seen what comes after it.
        // A move (harmless) also starts once they go quiet there: kept until then, not asked again.
        let last = after(&ask.text, &start.said).is_none_or(|rest| !has_words(&rest));
        if last && !start.go {
            return None;
        }
        // An app named in full is settled, unless they already went on with something else ("open
        // Music videos on YouTube").
        let next = after(&now, &start.said).and_then(|rest| rest.split_whitespace().next().map(bare));
        let settled = last && next.is_none_or(|w| matches!(w.as_str(), "and" | "then")) && route::whole_app(inner, &start.said);
        let last = last && !settled;
        if last && !ask.quiet && !quiet_on(inner, &ask.text) {
            inner.update_quiet(|s| {
                s.head_waits = Some((ask.clone(), start));
                false
            });
            return None;
        }
        let past = ask.quiet || start.go;
        let (said, after) = still_said(&now, &ask.text, &start.said, past)?;
        // Everything up to here has been started once this is.
        let upto = if ask.base == 0 { said.clone() } else { before(&full, &after) };
        // They went on since the judge saw it end there: the words that follow are being asked about.
        if last && has_words(&after) {
            return None;
        }
        if belongs(&now, &after) {
            return None;
        }
        (!takes_back(&after)).then_some((crate::judge::Start { said, go: start.go, next: start.next }, upto))
    });
    // A wait, or a start that holds, is the newest answer; a start refused here outranks nothing
    // (an older answer, told the user went quiet, may still come in and hold).
    if start.is_some() || wait {
        inner.update_quiet(|s| {
            s.head_answered = s.head_answered.max(ask.seq);
            false
        });
    }
    inner.update_quiet(|s| {
        s.head_asks += 1;
        false
    });
    let Some((start, upto)) = start else { return };
    // Stopped while it thought: that holds, whatever they say next.
    if inner.read(State::is_paused) {
        return;
    }
    // The agent is already thinking on just this, and it can start now: nothing to wait for.
    let thinking = inner.update(|s| {
        let h = s.head.as_mut().filter(|h| h.held)?;
        let clear = h.what == Started::Sent && (same_words(&h.said, unjoined(&start.said)) || same_words(&h.said, unjoined(&upto))
            // All but an "okay so" the judge left out.
            || after(&h.said, &start.said).is_some_and(|rest| rest.is_empty()));
        if clear {
            h.held = false;
            s.ahead.let_go = h.id;
        }
        // Another part than it's thinking on can start: they went on inside that one and now it's
        // whole, or they paused after several and this is the first. The agent gets it as it is,
        // now: with the whole on hold, nothing would happen until they're done.
        // Not while they've said nothing since: they may well be done, and its plan is for all of it.
        let other = !clear && h.what == Started::Sent && !same_words(&full, &h.said);
        let (id, had) = (h.id, h.said.clone());
        if clear {
            if let Some(answer) = s.ahead.reply.take() {
                s.show_reply(&answer);
            }
        }
        Some((id, clear, other.then_some(had)))
    });
    if let Some((id, clear, other)) = thinking {
        if clear {
            on_from(inner, id);
        } else if let Some(had) = other {
            instead(inner, id, start.said, upto, &had);
        }
        return;
    }
    let idle = inner.read(|s| free(s) && matches!(s.phase, Phase::Idle | Phase::Starting));
    // A move to an installed app, with Glide doing nothing else: Glide opens it itself, now.
    // Its first word can be lost as the mic opens: "chess.com", a move, is going there.
    let named = || route::app_to_open(inner, &start.said).or_else(|| route::app_to_open(inner, &format!("go to {}", start.said)));
    // Closing something is never done on words that may go on.
    let app = start.go.then(named).flatten();
    if glide_core::quick::quick(&start.said) == Some(glide_core::quick::Quick::CloseTab) {
        return;
    }
    match app {
        Some(app) if idle => open(inner, start.said, upto, ask.base, app, ms),
        app => send(inner, start.said, upto, ask.base, ms, app, start.go),
    }
}

/// `part` (of what the judge was `asked` about) in what is said `now`, and what was said after
/// it: something must have been, unless the user went `quiet` after it. The recognizer fixes words as it goes ("calculatorcul" a moment later is "calculator"):
/// what the judge read is matched to them by place.
fn still_said(now: &str, asked: &str, part: &str, quiet: bool) -> Option<(String, String)> {
    if let Some(rest) = after(now, part) {
        // Said after it (or they went quiet there): what the judge went by is still there.
        return (quiet || !rest.trim().is_empty()).then(|| (part.to_string(), rest));
    }
    let rest = after(asked, part)?;
    let n = asked.split_whitespace().count() - rest.split_whitespace().count();
    let bare = |w: &str| w.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let (a, b): (Vec<&str>, Vec<&str>) = (asked.split_whitespace().collect(), now.split_whitespace().collect());
    let close = |x: &str, y: &str| {
        let (x, y) = (bare(x), bare(y));
        x == y || x.len() >= 4 && y.len() >= 4 && (x.starts_with(&y) || y.starts_with(&x))
    };
    ((b.len() > n || quiet && b.len() == n) && a[..n].iter().zip(&b[..n]).all(|(x, y)| close(x, y))).then(|| (b[..n].join(" ").trim_end_matches(',').to_string(), b[n..].join(" ")))
}

/// `full` up to its last words, `rest`.
fn before(full: &str, rest: &str) -> String {
    let n = full.split_whitespace().count().saturating_sub(rest.split_whitespace().count());
    full.split_whitespace().take(n).collect::<Vec<_>>().join(" ").trim_end_matches(',').to_string()
}

/// What was said after `part`, if `text` still says it (word for word, punctuation aside).
pub(crate) fn after(text: &str, part: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let want: Vec<String> = part.split_whitespace().map(bare).filter(|w| !w.is_empty()).collect();
    if want.is_empty() {
        return None;
    }
    let have: Vec<String> = words.iter().map(|w| bare(w)).collect();
    (0..have.len()).find_map(|i| {
        let mut j = i;
        for w in &want {
            while have.get(j).is_some_and(String::is_empty) {
                j += 1;
            }
            if have.get(j) != Some(w) {
                return None;
            }
            j += 1;
        }
        Some(words[j..].join(" "))
    })
}

/// Safety: "no", "wait", "actually", "I mean": what was said next may undo what came before.
fn takes_back(after: &str) -> bool {
    let w: Vec<String> = after.split_whitespace().map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>().to_lowercase()).collect();
    w.iter().enumerate().any(|(i, x)| {
        matches!(x.as_str(), "no" | "nope" | "not" | "don't" | "dont" | "wait" | "actually" | "sorry" | "instead" | "cancel" | "scratch")
            || i > 0 && matches!((w[i - 1].as_str(), x.as_str()), ("i", "mean") | ("never", "mind") | ("hold", "on"))
    })
}

/// What follows still belongs to it: "go back | to", "scroll down | to the comments", "open Safari
/// | in a new window". The judge at times cuts there. Never a right start: none of the 229 starts
/// labelled in `judge/` is followed by one of these.
fn belongs(text: &str, after: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut next = words.len() - after.split_whitespace().count().min(words.len());
    let stopped = next == 0 || words[next - 1].ends_with(['.', '!', '?', ';', ':']);
    while words.get(next).is_some_and(|w| hesitation(w)) {
        next += 1;
    }
    !stopped && words.get(next).is_some_and(|w| matches!(bare(w).as_str(), "to" | "into" | "onto" | "in" | "on" | "at" | "from" | "of"))
}

/// Quiet after "um" is not the end of it.
fn trails_off(text: &str) -> bool {
    text.split_whitespace().last().is_some_and(hesitation)
}

/// "um": said while they think of the next word, which is still to come.
fn hesitation(w: &str) -> bool {
    matches!(bare(w).as_str(), "um" | "uh" | "umm" | "uhm" | "hmm" | "er" | "erm" | "ah")
}

/// Whether anything was said in `rest`.
fn has_words(rest: &str) -> bool {
    rest.split_whitespace().any(|w| w.contains(char::is_alphanumeric) && !hesitation(w))
}

fn so_far(inner: &Inner) -> String {
    let (readings, arrows) = inner.read(|s| (heard(s), s.arrows_in_play(inner.now_ms())));
    voice::corrected(inner, &readings, arrows, false).0
}

/// Starts the next part of the turn (`said`; `upto`: all started with it), if nothing else did
/// since `after`. Its id.
fn take(inner: &Arc<Inner>, said: &str, upto: String, after: u64, what: Started, place: Option<String>, note: String, ms: u64) -> Option<u64> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let taken = inner.update(|s| {
        if !free(s) || base(s) != after {
            return false;
        }
        // Only a name Glide knows, never their words: a mishearing shows before anything is clicked.
        s.voice.going_to = place.unwrap_or_default();
        let did = match &what {
            Started::Opening(app) => format!("{} on “{said}” ({ms} ms to decide)", crate::prompts::did(app)),
            _ => format!("sent “{said}” to the agent ({ms} ms to decide)"),
        };
        s.head_log = Some(match s.head_log.take() {
            Some((before, at)) => (format!("{before}; {did}"), at),
            None => (did, inner.now_ms()),
        });
        let parts = s.head.as_ref().map_or(0, |h| h.parts) + 1;
        let (done, opened) = hand_over(s);
        s.head = Some(Head { id, said: upto, part: said.into(), what, held: false, done, parts, base: 0, before: None, more: false, opened });
        tell_opened(s);
        s.feed.push(FeedKind::Route, note);
        true
    });
    if let (true, Some(t)) = (taken, &inner.trace) {
        t.voice("head", Some(said), None);
    }
    taken.then_some(id)
}

/// The head start so far makes way for the next: what the agent has by now, if anything, and the
/// apps it hasn't heard of.
fn hand_over(s: &mut State) -> (Option<String>, Vec<(String, String)>) {
    let Some(h) = s.head.take() else { return (None, Vec::new()) };
    let opened = h.apps();
    (if h.what == Started::Sent { Some(h.said) } else { h.done }, opened)
}

/// The agent is about to get a part: with it, the apps Glide opened for the ones before.
fn tell_opened(s: &mut State) {
    if let Some(h) = s.head.as_mut().filter(|h| h.what == Started::Sending) {
        let notes = std::mem::take(&mut h.opened);
        s.inbox.extend(notes.iter().map(|(app, part)| prompts::opened_for_user(part, app)));
    }
}

/// Head start `id` is with whoever does it: on to what was said meanwhile, if it's still this
/// turn's.
fn on_from(inner: &Arc<Inner>, id: u64) {
    if inner.read(|s| s.head.as_ref().is_some_and(|h| h.id == id)) {
        on_words(inner);
    }
}

/// Head start `id` is `what` now (if it's still this turn's).
fn settle(inner: &Inner, id: u64, what: Started) {
    inner.update(|s| {
        if let Some(h) = s.head.as_mut().filter(|h| h.id == id) {
            h.what = what;
        }
    });
}

fn open(inner: &Arc<Inner>, said: String, upto: String, after: u64, app: String, ms: u64) {
    let quick = glide_core::quick::quick(&app).is_some();
    let note = if quick { format!("Doing “{app}” while you talk.") } else { format!("Opening {app} while you talk.") };
    let Some(id) = take(inner, &said, upto, after, Started::Opening(app.clone()), (!quick).then(|| app.clone()), note, ms) else { return };
    let inner = inner.clone();
    // Off the voice thread: the user is still talking, and their words must keep coming in.
    std::thread::spawn(move || {
        // Not over a Stop, a takeover or a task that began meanwhile.
        let was = inner.update(|s| {
            let was = s.phase.clone();
            matches!(was, Phase::Idle | Phase::Starting).then(|| {
                s.gate.reset();
                s.phase = Phase::Acting;
                was
            })
        });
        let Some(was) = was else { return settle(&inner, id, Started::Failed) };
        let started = Instant::now();
        let done = crate::tools::open_app_talking(&inner, &app);
        if let Some(t) = &inner.trace {
            let result = match &done { Ok(r) | Err(r) => r.clone() };
            t.tool("open_app_now", &serde_json::json!({ "said": said, "app": app, "talking": true }), started.elapsed().as_millis() as u64, done.is_err(), &result);
        }
        inner.update(|s| {
            // The turn ended meanwhile and its request has the phase now, and the agent may be
            // driving: what's left is its own.
            let ours = s.head.as_ref().is_some_and(|h| h.id == id);
            if ours {
                s.stage.driving = false;
                s.stage.target = None;
            }
            if ours && matches!(s.phase, Phase::Thinking | Phase::Acting) {
                // Not back to Starting: the agent may have come up meanwhile, and nothing else
                // would say so.
                s.phase = if was == Phase::Starting && !s.provider.ready { was } else { Phase::Idle };
            }
        });
        settle(&inner, id, if done.is_ok() { Started::Opened(app) } else { Started::Failed });
        on_from(&inner, id);
    });
}

fn send(inner: &Arc<Inner>, said: String, upto: String, after: u64, ms: u64, opens: Option<String>, go: bool) {
    let place = go.then(|| crate::places::named_in(inner, &said)).flatten();
    let Some(id) = take(inner, &said, upto, after, Started::Sending, place, format!("Started on “{said}” while you talk."), ms) else { return };
    let inner = inner.clone();
    std::thread::spawn(move || {
        // A session starting can take a while: if the turn ended meanwhile, its whole request
        // went on its own, and this part mustn't come after it.
        let up = crate::foreground::ensure(&inner);
        // Still on the part before: this one goes with its next result, or as its turn ends.
        let next = inner.update(|s| {
            let on_it = s.phase.is_busy() && s.head.as_ref().is_some_and(|h| h.id == id && h.what == Started::Sending && h.done.is_some());
            if on_it {
                let message = prompts::next_part(&said);
                let had = s.head.as_ref().and_then(|h| h.done.clone());
                s.rest = Some(match s.rest.take() {
                    Some(r) => {
                        let older = if r.had.is_none() { Some(Box::new(r.clone())) } else { r.older };
                        crate::state::Rest { message: format!("{}\n\n{message}", r.message), said: r.said, opens: r.opens, had: r.had.or(had), older }
                    }
                    None => crate::state::Rest { said: String::new(), message, had, opens: opens.map(|name| (name, said.clone())), older: None },
                });
            }
            on_it
        });
        if next {
            settle(&inner, id, Started::Sent);
            return on_from(&inner, id);
        }
        // Mid-task, it's said while the agent works: it hears it as that, not as a new request.
        // After another part it did: the same request goes on.
        let later = inner.read(|s| s.head.as_ref().is_some_and(|h| h.id == id && h.done.is_some()));
        let part = if inner.read(|s| s.phase.is_busy()) {
            prompts::head_start_mid(&said)
        } else if later {
            prompts::next_part(&said)
        } else {
            prompts::head_start(&said)
        };
        let sent = up && route::head_to_agent(&inner, &said, &part, id);
        settle(&inner, id, if sent { Started::Sent } else { Started::Failed });
        on_from(&inner, id);
    });
}

/// The parts waiting for the agent, before it gets them: if the user has taken back the last of
/// them since ("open Xcode and, no wait"), none go. The whole request does, at the end.
pub(crate) fn recheck(inner: &Inner) {
    let waiting = |s: &State| s.rest.as_ref().is_some_and(|r| r.had.is_some()) && s.head.as_ref().is_some_and(|h| h.what == Started::Sent && !h.held);
    let Some(id) = inner.read(|s| s.head.as_ref().filter(|_| waiting(s)).map(|h| h.id)) else { return };
    // Right behind it: a "not" further on is in what they say next.
    let since = left(inner, &so_far(inner));
    if !takes_back(&since.split_whitespace().take(3).collect::<Vec<_>>().join(" ")) {
        return;
    }
    inner.update(|s| {
        if waiting(s) && s.head.as_ref().is_some_and(|h| h.id == id) {
            // A request from before this one that waits with them still goes.
            let (had, older) = s.rest.take().map_or((None, None), |r| (r.had, r.older));
            s.rest = older.map(|r| *r);
            if let Some(h) = &mut s.head {
                (h.what, h.done) = (Started::Failed, had);
            }
        }
    });
}

/// The agent just finished an action, and the next part they've said is only to open something
/// Glide can open itself: now, rather than after another turn of the agent's.
pub(crate) fn open_next(inner: &Inner) {
    recheck(inner);
    let Some((name, said)) = inner.update(|s| if s.is_paused() || s.stopping { None } else { s.rest.as_mut().and_then(|r| r.opens.take()) }) else { return };
    if crate::tools::open_app_talking(inner, &name).is_ok() {
        inner.update(|s| {
            if let Some(r) = &mut s.rest {
                r.message = r.message.replacen(&prompts::next_part(&said), &prompts::next_part_done(&said, &name), 1);
            }
        });
    }
}

/// The agent is thinking on `had` (head start `held`), and it turns out to be `part`: that goes
/// in its place, to be done now.
fn instead(inner: &Arc<Inner>, held: u64, part: String, upto: String, had: &str) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 48);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let taken = inner.update(|s| {
        let (busy, paused) = (s.phase.is_busy(), s.is_paused());
        let Some(h) = s.head.as_mut().filter(|h| !paused && h.id == held && h.held && h.what == Started::Sent) else { return false };
        (h.id, h.said, h.part, h.what, h.held) = (id, upto, part.clone(), Started::Sending, false);
        h.parts += 1;
        s.ahead.reply = None;
        s.ahead.unheard = busy;
        true
    });
    if !taken {
        return;
    }
    if let Some(t) = &inner.trace {
        t.voice("head", Some(&part), None);
    }
    let message = prompts::part_instead(&part, had);
    let inner = inner.clone();
    std::thread::spawn(move || {
        let sent = route::head_to_agent(&inner, &part, &message, id);
        settle(&inner, id, if sent { Started::Sent } else { Started::Failed });
        on_from(&inner, id);
    });
}

/// The user has paused after words that sound finished: the agent gets them now and thinks while
/// Glide makes sure they're done. Nothing it wants to do runs before that ([`hold`]). They were
/// done: it's a pause ahead, and has all of it. They go on: it gets the whole, as always, and what
/// it planned is refused.
pub fn think_ahead(inner: &Arc<Inner>, now_ms: u64) {
    let paused = |s: &State| agent_free(s) && s.last_loud_ms != 0 && now_ms.saturating_sub(s.last_loud_ms) >= AHEAD_QUIET_MS;
    if !on() || !inner.read(paused) || !crate::judge::available(inner) {
        return;
    }
    let due = inner.update_quiet(|s| {
        let text = s.transcript.text();
        // The main recognizer's words only, once it has caught up: they're what will be sent.
        // Something in it may start at once: that comes first, and it's being asked.
        // Unless it's a thing to do, which never starts on these words alone.
        let asking = !s.head_do && s.head_asked != s.head_judged && now_ms.saturating_sub(s.last_loud_ms) < ASKING_MAX_MS;
        let caught_up = s.utt != Some(s.early.0) || voice::word_count(&text) >= voice::word_count(&s.early.1);
        let due = caught_up && !asking && voice::word_count(&text) >= 3 && s.ahead_tried != text && voice::may_end_early(&text, s.arrows_in_play(now_ms));
        if due {
            s.ahead_tried = text;
        }
        due
    });
    if !due {
        return;
    }
    // As it will be sent: the main recognizer's words.
    let (readings, arrows) = inner.read(|s| (s.transcript.readings(), s.arrows_in_play(now_ms)));
    let text = voice::corrected(inner, &readings, arrows, false).0;
    // What Glide does itself, or learns from, needs no agent.
    let ctx = glide_core::IntentContext { review_open: false, paused: false, busy: false };
    let glides = !matches!(glide_core::classify(&text, ctx), glide_core::Command::Message(_)) || glide_core::learn::correction(&text).is_some() || route::app_to_open(inner, &text).is_some();
    if !glides {
        think(inner, text, None, &paused);
    }
}

/// `text` without the "and" or "then" that joins it to what follows.
fn unjoined(text: &str) -> &str {
    let mut t = text.trim_end();
    while let Some((before, _)) = t.rsplit_once(char::is_whitespace).filter(|(_, w)| matches!(bare(w).as_str(), "and" | "then")) {
        t = before.trim_end();
    }
    t
}

/// The agent has nothing to do, and nothing waits for it: it can think on what's being said. (A
/// part started before is over: an app opened, or the agent did it.)
fn agent_free(s: &State) -> bool {
    s.talk == Talk::HandsFree
        && s.phase == Phase::Idle
        && matches!(&s.head, None | Some(Head { what: Started::Opened(_) | Started::Sent, held: false, .. }))
        && s.rest.is_none()
        && s.review.is_none()
        && s.training.is_none()
        && s.experts.is_empty()
        && !s.scripting
        && s.utt.is_some()
        && s.closing.is_empty()
}

/// What's asked about begins with a thing to do, which waits for the next one ([`crate::judge`]).
/// Said up to "and", it's most likely whole: the agent thinks on it from there, a word or two
/// before the next one's verb lets it go. "Trips and Falls": it's told, and nothing was done.
pub(crate) fn waits(inner: &Arc<Inner>, ask: &crate::judge::Ask, a_do: bool) {
    inner.update_quiet(|s| {
        if ask.turn == s.head_turn && ask.base == base(s) {
            s.head_do = a_do;
        }
        false
    });
    let ands = |t: &str| t.split_whitespace().last().is_some_and(|w| bare(w) == "and");
    if !a_do || !ands(&ask.text) || !inner.read(|s| ask.turn == s.head_turn && ask.base == base(s) && agent_free(s)) {
        return;
    }
    let full = so_far(inner);
    // Still said, whatever came since: it goes up to that "and".
    let Some((asked, rest)) = still_said(&left(inner, &full), &ask.text, &ask.text, true) else { return };
    let up_to = |t: &str| t.trim_end().rsplit_once(char::is_whitespace).map(|(t, _)| t.trim_end_matches(',').to_string());
    let (Some(part), Some(upto)) = (up_to(&asked), up_to(&before(&full, &rest))) else { return };
    if voice::word_count(&part) >= 3 && !takes_back(&rest) {
        think(inner, upto, Some(part), &agent_free);
    }
}

/// Gives the agent all that's said up to `text` to think on, its actions held; or, of that, just
/// `part`.
fn think(inner: &Arc<Inner>, text: String, part: Option<String>, free: &dyn Fn(&State) -> bool) {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 32);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let taken = inner.update(|s| {
        if !free(s) {
            return false;
        }
        // All of it is started already.
        if s.head.as_ref().is_some_and(|h| same_words(&h.said, &text)) {
            return false;
        }
        let (base, parts) = (base(s), s.head.as_ref().map_or(0, |h| h.parts));
        let before = s.head.as_ref().map(|h| h.said.clone());
        let (done, opened) = hand_over(s);
        s.head = Some(Head { id, said: text.clone(), part: part.clone().unwrap_or_else(|| text.clone()), what: Started::Sending, held: true, done, parts, base, before, more: part.is_some(), opened });
        tell_opened(s);
        s.ahead.reply = None;
        if s.head_log.is_none() {
            s.head_log = Some(("the agent thought ahead in the pause".into(), inner.now_ms()));
        }
        true
    });
    if !taken {
        return;
    }
    if let Some(t) = &inner.trace {
        t.voice("ahead", Some(&text), None);
    }
    let inner = inner.clone();
    std::thread::spawn(move || {
        let done = inner.read(|s| s.head.as_ref().and_then(|h| h.done.clone()));
        let message = match (&part, done) {
            (Some(part), Some(_)) => prompts::next_part(part),
            (Some(part), None) => prompts::head_start(part),
            (None, Some(done)) => prompts::whole_request(&text, &done),
            (None, None) => prompts::so_far(&text),
        };
        let sent = crate::foreground::ensure(&inner) && route::head_to_agent(&inner, part.as_deref().unwrap_or(&text), &message, id);
        settle(&inner, id, if sent { Started::Sent } else { Started::Failed });
    });
}

/// The agent has all that was said so far, and the user may still go on.
pub fn held(s: &State) -> bool {
    given(s) && s.head.as_ref().is_some_and(|h| h.held)
}

/// The agent wants to ask something about words the user is still saying: not yet. It hears when
/// they're done, whatever they say next.
pub(crate) fn not_yet(inner: &Inner) -> bool {
    inner.update(|s| {
        let early = s.head.is_some() && given(s) && !s.is_paused() && !s.stopping;
        s.ahead.asked |= early;
        early
    })
}

/// Before the agent acts or speaks: if it's thinking ahead, wait for the user to be done. It goes
/// on only if that request was let go. `Err` (for the agent) for anything else: they went on, and
/// what it planned was for less than they asked; or stopped it, or the turn or session is gone.
pub fn hold(inner: &Inner) -> Result<(), String> {
    let Some(id) = inner.read(|s| s.head.as_ref().filter(|_| held(s)).map(|h| h.id)) else {
        return inner.update(|s| {
            // Its turn was dropped or stopped, and this was on its way.
            if s.stopping {
                return Err("Not done: this was called off.".into());
            }
            // Stopped before the message had left: it went after that.
            if s.is_paused() {
                return Err("Not done: the user stopped you.".into());
            }
            // Planned before it heard they went on, or along with one just refused.
            if s.ahead.unheard {
                return Err(refuse(s));
            }
            if s.ahead.refused.is_some_and(|t| t.elapsed() < REFUSED_WITH) {
                return Err(WENT_ON.into());
            }
            Ok(())
        });
    };
    let started = Instant::now();
    while inner.read(|s| held(s) && s.head.as_ref().is_some_and(|h| h.id == id) && !s.is_paused()) {
        if started.elapsed() > HOLD_MAX {
            // It has given up on this: at the turn's end it gets the request again.
            inner.update(|s| {
                if let Some(h) = s.head.as_mut().filter(|h| h.id == id) {
                    h.said.clear();
                }
            });
            return Err("Not done: the user is still talking. End your turn: their whole request comes next.".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    inner.update(|s| {
        if s.is_paused() {
            return Err("Not done: the user stopped you.".into());
        }
        if s.ahead.let_go == id {
            return Ok(());
        }
        Err(refuse(s))
    })
}

const WENT_ON: &str = "Not done: the user went on. Go by their whole request.";

/// The words are in this answer: the action the agent plans next has heard them.
fn refuse(s: &mut State) -> String {
    s.ahead.refused = Some(Instant::now());
    s.ahead.unheard = false;
    s.gate.take().map_or_else(|| WENT_ON.into(), |words| format!("Not done: the user went on: “{words}”. Go by their whole request."))
}

/// The session is gone, and with it all it was given: a message still waiting for it doesn't go
/// to the next one.
pub(crate) fn session_gone(s: &mut State) {
    if given(s) {
        if s.head.as_ref().is_some_and(|h| h.held) {
            drop_message(s);
        }
        s.head = None;
    }
    (s.ahead.unheard, s.ahead.refused, s.ahead.reply) = (false, None, None);
}

/// What the agent was to think ahead on doesn't leave if it hasn't yet: what went with it goes
/// with what's said next.
fn drop_message(s: &mut State) {
    s.ahead.dropped = s.head.as_ref().map_or(0, |h| h.id);
    if let Some((_, notes)) = s.ahead.notes.take() {
        s.inbox.splice(0..0, notes);
    }
}

/// Head start `id`'s message is about to leave: not if it was thinking on a turn that was dropped.
pub(crate) fn leaves(s: &mut State, id: u64) -> bool {
    if s.ahead.dropped == id {
        return false;
    }
    if s.ahead.notes.as_ref().is_some_and(|(of, _)| *of == id) {
        s.ahead.notes = None;
    }
    true
}

/// The same words, whatever the punctuation, case and hesitations.
pub(crate) fn same_words(a: &str, b: &str) -> bool {
    let words = |t: &str| {
        t.split_whitespace()
            // Around a word, not in it: "1.5" isn't "15".
            .map(|w| w.trim_start_matches(['“', '"', '(', '…']).trim_end_matches(['.', ',', ';', ':', '!', '?', '…', '—', '–', '”', '"', ')']).to_lowercase())
            .filter(|w| !w.is_empty() && !matches!(w.as_str(), "um" | "uh" | "hmm" | "er"))
            .collect::<Vec<_>>()
    };
    words(a) == words(b)
}

/// The turn is over and about to be sent: wait for a head start still under way. One that
/// isn't done by then is given up: the whole request goes as if it never started.
pub fn ready(inner: &Inner) {
    let started = Instant::now();
    let busy = |s: &State| matches!(&s.head, Some(Head { what: Started::Opening(_) | Started::Sending, .. }));
    while inner.read(busy) && started.elapsed() < SETTLE_MAX {
        std::thread::sleep(Duration::from_millis(10));
    }
    inner.update(|s| {
        if let Some(h) = s.head.as_mut().filter(|h| h.what == Started::Sending) {
            h.what = Started::Failed;
        }
    });
}

/// The turn is gone (sent, or dropped): the next one may have its own head start.
pub fn over(inner: &Inner) {
    let running = inner.update(|s| {
        // An app still opening for a turn that's dropped: its worker no longer owns the phase.
        if matches!(s.head, Some(Head { what: Started::Opening(_), .. })) && s.phase == Phase::Acting {
            s.phase = Phase::Idle;
            s.stage.driving = false;
            s.stage.target = None;
        }
        // Thinking on words that turned out to be nothing to send: it stops, and does none of it.
        let mut running = false;
        if held(s) {
            drop_message(s);
            s.ahead.reply = None;
            // Nothing it still says or leaves undone is for anyone.
            (s.to_the_end, s.quiet_turn) = (None, false);
            if s.phase.is_busy() {
                s.phase = Phase::Idle;
                // On already: its end is its own, not that of whatever is asked next.
                running = s.turn_on;
                s.stopping = s.turn_on;
            }
        }
        s.head = None;
        s.ahead.shown = None;
        s.ahead_tried.clear();
        s.head_tried.clear();
        s.head_asked.clear();
        s.head_judged.clear();
        s.head_waits = None;
        s.voice.going_to.clear();
        s.head_do = false;
        s.ahead.asked = false;
        s.head_asks = 0;
        s.head_log = None;
        s.head_turn += 1;
        running
    });
    crate::judge::forget(inner);
    if running {
        if let Some(session) = inner.session() {
            session.interrupt();
        }
    }
}

/// The agent is on the part of this turn it was given: its actions don't wait for the user to
/// finish, which is the point.
pub fn under_way(s: &State) -> bool {
    given(s) && !held(s)
}

/// The agent has words of this turn, or is about to.
pub fn given(s: &State) -> bool {
    matches!(&s.head, Some(Head { what: Started::Sending | Started::Sent, .. }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{NoScreen, Recorded};
    use glide_provider::AgentEvent;

    fn head(id: u64, said: &str, what: Started) -> Head {
        Head { id, said: said.into(), part: said.into(), what, held: false, done: None, parts: 1, base: 0, before: None, more: false, opened: Vec::new() }
    }

    /// Listening hands-free, idle, with a session that records what it's sent.
    fn listening() -> (Arc<Inner>, Arc<Recorded>) {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| {
            s.phase = Phase::Idle;
            s.talk = Talk::HandsFree;
            s.utt = Some(1);
            (s.screen_words, s.screen_words_ms) = (vec!["Documents".into()], Some(0));
        });
        fake_judge(&inner);
        (inner, session)
    }

    /// A stand-in for the model: the first action once "and"/"then" and a next verb are heard,
    /// or a short move on quiet.
    fn fake_judge(inner: &Inner) {
        *inner.judge.fake.lock().unwrap() = Some(Box::new(|a: &crate::judge::Ask| {
            const NEXT: &[&str] = &["reply", "write", "build", "search", "open", "add", "find", "tell", "sort", "play"];
            let w: Vec<&str> = a.text.split_whitespace().collect();
            let low = |s: &str| s.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
            let go = |said: &str| ["go", "open", "switch"].contains(&low(said.split_whitespace().next().unwrap_or("")).as_str());
            for i in 1..w.len() {
                if matches!(low(w[i]).as_str(), "and" | "then") && w.get(i + 1).is_some_and(|n| NEXT.contains(&low(n).as_str())) {
                    let said = w[..i].join(" ").trim_end_matches(',').to_string();
                    return Some(crate::judge::Start { go: go(&said), said, next: None });
                }
            }
            (a.quiet && w.len() <= 3 && go(&a.text)).then(|| crate::judge::Start { said: a.text.clone(), go: true, next: None })
        }));
    }

    fn hear(inner: &Arc<Inner>, text: &str) {
        inner.update(|s| s.transcript.guess(text));
        on_words(inner);
        ready(inner);
    }

    fn sent(inner: &Arc<Inner>, session: &Recorded) -> Vec<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        inner.queue_send(move || tx.send(()).unwrap());
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        session.0.lock().unwrap().clone()
    }

    /// The turn ends as `voice` ends it.
    fn turn_over(inner: &Arc<Inner>) {
        let text = inner.update(|s| std::mem::take(&mut s.transcript).text());
        route::submit(inner, &text);
        over(inner);
    }

    fn agent_turn_ends(inner: &Arc<Inner>) {
        crate::foreground::apply(inner, AgentEvent::TurnEnd { ok: true, interrupted: false, text: String::new(), duration_ms: 0 });
    }

    const WHOLE: &str = "Go to Basecamp and reply to Sarah saying I'm late";

    #[test]
    fn the_agent_starts_on_the_first_part_once_the_next_has_begun() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp.");
        assert!(sent(&inner, &session).is_empty(), "a full stop isn't the user going on");
        hear(&inner, "Go to Basecamp and reply to");
        hear(&inner, "Go to Basecamp and reply to Sarah and open Notes");
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 1, "one head start a turn: {got:?}");
        assert!(got[0].contains("Go to Basecamp\n") && !got[0].contains("Sarah"), "{got:?}");
        assert!(inner.read(under_way));
    }

    /// A judge as the real one is on moves: whole as soon as it could be.
    fn eager_judge(inner: &Inner) -> Arc<std::sync::Mutex<Vec<(String, bool)>>> {
        let asked: Arc<std::sync::Mutex<Vec<(String, bool)>>> = Default::default();
        let log = asked.clone();
        *inner.judge.fake.lock().unwrap() = Some(Box::new(move |a: &crate::judge::Ask| {
            log.lock().unwrap().push((a.text.clone(), a.quiet));
            let w: Vec<&str> = a.text.split_whitespace().collect();
            let n = match w[..] {
                [_, _, "to"] => return None,
                [_, _, "to", ..] => 4,
                _ => 2,
            };
            Some(crate::judge::Start { said: w[..n].join(" "), go: true, next: None })
        }));
        asked
    }

    #[test]
    fn go_back_waits_to_hear_where_to() {
        let (inner, session) = listening();
        eager_judge(&inner);
        for heard in ["Go back", "Go back to", "Go back to Basecamp"] {
            hear(&inner, heard);
            assert!(sent(&inner, &session).is_empty(), "started on “{heard}”");
        }
        hear(&inner, "Go back to Basecamp and");
        let got = sent(&inner, &session);
        assert!(got.len() == 1 && got[0].starts_with("Go back to Basecamp\n"), "{got:?}");
    }

    #[test]
    fn a_move_that_goes_on_is_not_past_yet() {
        // The real judge, asked at "go back to", at times still answers "go back".
        let (inner, session) = listening();
        *inner.judge.fake.lock().unwrap() = Some(Box::new(|_: &crate::judge::Ask| Some(crate::judge::Start { said: "Go back".into(), go: true, next: None })));
        for heard in ["Go back", "Go back um", "Go back um to", "Go back to", "Go back to Basecamp"] {
            hear(&inner, heard);
        }
        assert!(sent(&inner, &session).is_empty());
        assert!(!belongs("Open Mail. In the inbox find it", "In the inbox find it") && belongs("scroll down to the comments", "to the comments") && !belongs("go back tomorrow", "tomorrow"));
    }

    #[test]
    fn a_move_they_stop_at_starts_in_the_quiet_without_asking_again() {
        let (inner, session) = listening();
        let asked = eager_judge(&inner);
        inner.update(|s| s.last_loud_ms = inner.now_ms().max(1));
        hear(&inner, "Go back");
        on_quiet(&inner, inner.now_ms());
        assert!(sent(&inner, &session).is_empty(), "not quiet long enough");
        std::thread::sleep(Duration::from_millis(OPEN_QUIET_OPEN_MS + 30));
        on_quiet(&inner, inner.now_ms());
        ready(&inner);
        assert_eq!(sent(&inner, &session).len(), 1);
        assert_eq!(*asked.lock().unwrap(), [("Go back".to_string(), false)], "it had said so already");
    }

    #[test]
    fn an_app_named_in_full_starts_at_once() {
        let desk: Arc<dyn glide_desktop::Desktop> = Arc::new(crate::testing::Apps(&["Calculator", "Google Chrome", "Google Chrome Beta"]));
        let inner = Inner::new(desk, Default::default(), crate::testing::own_dir());
        assert!(route::whole_app(&inner, "Open Calculator") && route::whole_app(&inner, "open chrome"));
        assert!(!route::whole_app(&inner, "go back") && !route::whole_app(&inner, "scroll down"));
        crate::places::went(&inner, &glide_desktop::Action::OpenApp { name: "Google Chrome Beta".into() });
        assert!(!route::whole_app(&inner, "open chrome"), "they use the other one: one more word");
    }

    #[test]
    fn an_app_whose_name_goes_on_as_something_else_waits() {
        let (inner, session) = listening();
        let open = || Some(crate::judge::Start { said: "Open Xcode".into(), go: true, next: None });
        inner.update(|s| s.transcript.guess("Open Xcode videos on YouTube"));
        let ask = crate::judge::Ask { text: "Open Xcode".into(), quiet: false, turn: inner.read(|s| s.head_turn), seq: 1, base: 0 };
        decided(&inner, &ask, open(), 0);
        assert!(sent(&inner, &session).is_empty() && inner.read(|s| s.head.is_none()));
    }

    #[test]
    fn quiet_after_um_starts_nothing() {
        let (inner, session) = listening();
        eager_judge(&inner);
        inner.update(|s| s.last_loud_ms = 1);
        std::thread::sleep(Duration::from_millis(OPEN_QUIET_OPEN_MS + 30));
        hear(&inner, "Go back um");
        on_quiet(&inner, inner.now_ms());
        ready(&inner);
        assert!(sent(&inner, &session).is_empty());
    }

    #[test]
    fn an_answer_that_comes_in_the_quiet_starts_at_once() {
        let (inner, session) = listening();
        eager_judge(&inner);
        inner.update(|s| s.last_loud_ms = 1);
        std::thread::sleep(Duration::from_millis(OPEN_QUIET_OPEN_MS + 30));
        hear(&inner, "Go back");
        assert_eq!(sent(&inner, &session).len(), 1);
    }

    #[test]
    fn a_quiet_answer_waits_when_they_went_on_meanwhile() {
        let (inner, session) = listening();
        inner.update(|s| s.transcript.guess("Go back to"));
        let ask = crate::judge::Ask { text: "Go back".into(), quiet: true, turn: inner.read(|s| s.head_turn), seq: 1, base: 0 };
        decided(&inner, &ask, Some(crate::judge::Start { said: "Go back".into(), go: true, next: None }), 0);
        assert!(sent(&inner, &session).is_empty());
    }

    #[test]
    fn the_panel_names_the_place_it_goes_to_never_their_words() {
        let (inner, _session) = listening();
        eager_judge(&inner);
        hear(&inner, "Go back to Lisp and");
        assert_eq!(inner.read(|s| s.voice.going_to.clone()), "", "no such place");
        over(&inner);
        *inner.places.open.lock().unwrap() = vec![glide_desktop::OpenPlace { app: "Basecamp".into(), titles: vec![] }];
        inner.update(|s| s.head = None);
        hear(&inner, "Go back to basecamp and");
        assert_eq!(inner.read(|s| s.voice.going_to.clone()), "Basecamp");
        over(&inner);
        assert_eq!(inner.read(|s| s.voice.going_to.clone()), "", "gone with the turn");
    }

    #[test]
    fn the_whole_request_goes_with_the_agents_next_result() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and reply to");
        inner.update(|s| s.transcript.guess(WHOLE));
        turn_over(&inner);
        assert_eq!(sent(&inner, &session).len(), 1, "not as a message: it's on the first part");
        let notice = inner.update(|s| s.take_notices()).expect("with the next result");
        assert!(notice.contains(WHOLE), "{notice}");
        agent_turn_ends(&inner);
        assert_eq!(sent(&inner, &session).len(), 1, "once");
        assert!(!inner.read(under_way));
    }

    #[test]
    fn the_whole_request_goes_next_if_the_turn_ends_first() {
        for ends_before_the_user in [false, true] {
            let (inner, session) = listening();
            hear(&inner, "Go to Basecamp and reply to");
            inner.update(|s| s.transcript.guess(WHOLE));
            if ends_before_the_user {
                agent_turn_ends(&inner);
                turn_over(&inner);
            } else {
                turn_over(&inner);
                agent_turn_ends(&inner);
            }
            let got = sent(&inner, &session);
            assert_eq!(got.len(), 2, "{got:?}");
            assert!(got[1].contains(WHOLE), "{got:?}");
            assert_eq!(inner.read(|s| s.phase.clone()), Phase::Thinking);
        }
    }

    #[test]
    fn after_a_stop_continue_brings_the_rest() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and reply to");
        inner.update(|s| s.transcript.guess(WHOLE));
        turn_over(&inner);
        crate::engine::pause(&inner, false);
        agent_turn_ends(&inner);
        assert_eq!(sent(&inner, &session).len(), 1, "not while stopped");
        route::submit(&inner, "continue");
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[1].starts_with("[Resume]") && got[1].contains(WHOLE), "{got:?}");
    }

    #[test]
    fn after_a_stop_something_new_replaces_the_rest() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and reply to");
        inner.update(|s| s.transcript.guess(WHOLE));
        turn_over(&inner);
        crate::engine::pause(&inner, false);
        agent_turn_ends(&inner);
        route::submit(&inner, "open my calendar instead");
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 2);
        assert!(!got[1].contains("Sarah"), "{got:?}");
    }

    #[test]
    fn the_wording_around_a_head_start_neither_points_nor_keeps_going() {
        // "Do just this part", "go by these": not the user asking about what's under the pointer.
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and reply to");
        inner.update(|s| s.transcript.guess(WHOLE));
        turn_over(&inner);
        agent_turn_ends(&inner);
        let got = sent(&inner, &session);
        assert!(got.iter().all(|m| !m.contains("[Pointer]")), "{got:#?}");
        assert!(inner.read(|s| s.stage.picked.is_none() && s.to_the_end.is_none()));
    }

    #[test]
    fn a_stale_head_start_never_reaches_the_next_request() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and reply to");
        crate::foreground::end_session(&inner);
        assert!(inner.read(|s| s.head.is_none()), "the new session never saw it");
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 2 });
        inner.update(|s| s.phase = Phase::Idle);
        route::submit(&inner, WHOLE);
        assert!(!sent(&inner, &session).last().unwrap().contains("You already have"));
    }

    #[test]
    fn a_request_split_at_a_pause_keeps_its_first_half() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and reply to");
        inner.update(|s| s.transcript.guess("Go to Basecamp and reply to Sarah"));
        turn_over(&inner);
        // The turn ended on a pause; the user goes on.
        route::submit(&inner, "saying I'm late");
        let notice = inner.update(|s| s.take_notices()).expect("with the next result");
        assert!(notice.contains("Go to Basecamp and reply to Sarah") && notice.contains("saying I'm late"), "{notice}");
        assert!(notice.find("reply to Sarah") < notice.find("saying I'm late"), "in the order said: {notice}");
        let _ = session;
    }

    #[test]
    fn keep_going_survives_the_hand_over() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and reply to");
        inner.update(|s| s.transcript.guess("Go to Basecamp and reply to every email until it's done"));
        turn_over(&inner);
        let notice = inner.update(|s| s.take_notices()).unwrap();
        assert!(notice.contains(prompts::TO_THE_END), "{notice}");
        // Stopped before it went, then "continue".
        let (inner, session2) = (listening().0, session);
        hear(&inner, "Go to Basecamp and reply to");
        inner.update(|s| s.transcript.guess("Go to Basecamp and reply to every email until it's done"));
        turn_over(&inner);
        crate::engine::pause(&inner, false);
        route::submit(&inner, "continue");
        assert!(inner.read(|s| s.to_the_end.is_some()));
        let _ = session2;
    }

    #[test]
    fn a_new_session_gets_the_request_as_said() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and reply to");
        inner.update(|s| s.transcript.guess(WHOLE));
        turn_over(&inner);
        crate::foreground::apply(&inner, AgentEvent::Exited(None));
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 2 });
        crate::route::send_rest_afresh(&inner);
        let got = sent(&inner, &session);
        assert!(!got.last().unwrap().contains("You already have"), "{got:#?}");
    }

    #[test]
    fn typed_while_the_first_part_is_on_its_way_goes_as_typed() {
        let (inner, session) = listening();
        inner.update(|s| s.head = Some(head(3, "Go to Basecamp", Started::Sending)));
        route::submit(&inner, WHOLE);
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 1);
        assert!(!got[0].contains("You already have"), "{got:#?}");
        assert!(!route::head_to_agent(&inner, "Go to Basecamp", "Go to Basecamp", 3), "the turn took it: the part doesn't go after");
    }

    #[test]
    fn a_request_made_while_its_app_opens_is_a_request() {
        let (inner, session) = listening();
        inner.update(|s| {
            s.head = Some(head(4, "Open Xcode", Started::Opening("Xcode".into())));
            s.phase = Phase::Acting;
        });
        route::submit(&inner, "Open Xcode and build the app");
        let got = sent(&inner, &session);
        assert!(!got[0].starts_with("[Said while you were working]"), "{got:#?}");
        // The opener finishing later leaves the request's phase alone.
        settle(&inner, 4, Started::Opened("Xcode".into()));
        assert_eq!(inner.read(|s| s.phase.clone()), Phase::Thinking);
    }

    #[test]
    fn a_late_worker_leaves_the_next_head_start_alone() {
        let (inner, _) = listening();
        inner.update(|s| s.head = Some(head(7, "Open Notes", Started::Opening("Notes".into()))));
        settle(&inner, 6, Started::Failed);
        assert_eq!(inner.read(|s| s.head.clone().unwrap().what), Started::Opening("Notes".into()));
    }

    #[test]
    fn nothing_starts_while_stopped_or_over_a_question() {
        let (inner, session) = listening();
        inner.update(|s| s.phase = Phase::Paused { took_over: false });
        hear(&inner, WHOLE);
        assert!(inner.read(|s| s.head.is_none()));
        inner.update(|s| {
            s.phase = Phase::Idle;
            let review = glide_core::Review { id: 1, kind: glide_core::ReviewKind::Point, prompt: "Which one?".into(), detail: None };
            s.review = Some(crate::state::PendingReview { review, reply: std::sync::mpsc::channel().0 });
        });
        hear(&inner, "Go to Outlook and reply to Tom");
        assert!(sent(&inner, &session).is_empty() && inner.read(|s| s.head.is_none()));
    }

    #[test]
    fn an_app_opened_meanwhile_is_told_with_the_request() {
        let (inner, session) = listening();
        inner.update(|s| {
            s.head = Some(head(0, "Open Notes", Started::Opened("Notes".into())));
            s.transcript.guess("Open Notes and write buy milk");
        });
        turn_over(&inner);
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 1);
        assert!(got[0].contains("Glide opened Notes as soon as it heard “Open Notes”") && got[0].contains("Open Notes and write buy milk"), "{got:?}");
    }

    #[test]
    fn what_starts_must_still_be_what_is_said() {
        assert_eq!(after("Go to Basecamp and reply to Sarah", "Go to Basecamp").as_deref(), Some("and reply to Sarah"));
        assert_eq!(after("Okay, go to Basecamp, and reply", "go to basecamp").as_deref(), Some("and reply"));
        assert_eq!(after("Go to Outlook and reply", "Go to Basecamp"), None);
        assert_eq!(after("Go to Basecamp", ""), None);
    }

    #[test]
    fn a_word_the_recognizer_fixed_meanwhile_is_still_the_same_part() {
        let asked = "Open calculatorcul and workout";
        assert_eq!(still_said("Open calculator and workout 12", asked, "Open calculatorcul", false), Some(("Open calculator".into(), "and workout 12".into())));
        assert_eq!(still_said("Open Chrome and workout 12", asked, "Open calculatorcul", false), None);
        assert_eq!(still_said("Open calculator", asked, "Open calculatorcul", false), None, "nothing said after it yet");
    }

    #[test]
    fn nothing_starts_once_it_is_taken_back() {
        for t in ["no, Chrome", "and, wait", "actually go to Outlook", "I mean the other one", "never mind"] {
            assert!(takes_back(t), "{t}");
        }
        for t in ["and reply to Sarah", "then open the meaning of life", "and mind the gap"] {
            assert!(!takes_back(t), "{t}");
        }
    }

    #[test]
    fn mid_task_the_agent_hears_it_as_said_while_it_works() {
        let (inner, session) = listening();
        inner.update(|s| s.phase = Phase::Acting);
        hear(&inner, "Go to Basecamp and reply to");
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].starts_with("[Said while you were working] Go to Basecamp") && got[0].contains("alongside what you're doing"), "{got:?}");
        // What the agent is reminded the user said is their words, not Glide's around them.
        let noted = inner.read(|s| s.gate.clone());
        assert!(!format!("{noted:?}").contains("still talking"), "{noted:?}");
    }

    #[test]
    fn the_judges_words_must_still_be_heard_and_not_taken_back() {
        let (inner, session) = listening();
        inner.update(|s| s.transcript.guess("Go to Basecamp, no, Outlook and reply"));
        decided(&inner, &crate::judge::Ask { text: "Go to Basecamp and".into(), quiet: false, turn: 0, seq: u64::MAX, base: 0 }, Some(crate::judge::Start { said: "Go to Basecamp".into(), go: true, next: None }), 500);
        inner.update(|s| s.transcript = Default::default());
        inner.update(|s| s.transcript.guess("Go to Outlook and reply"));
        decided(&inner, &crate::judge::Ask { text: "Go to Basecamp and".into(), quiet: false, turn: 0, seq: u64::MAX, base: 0 }, Some(crate::judge::Start { said: "Go to Basecamp".into(), go: true, next: None }), 500);
        assert!(sent(&inner, &session).is_empty() && inner.read(|s| s.head.is_none()));
    }

    /// The first part sent and taken up: the agent is on it.
    fn head_sent(inner: &Arc<Inner>) {
        hear(inner, "Go to Basecamp and reply to");
        assert!(inner.read(under_way));
        inner.update(|s| s.phase = Phase::Thinking);
    }

    const TO_THE_END_SAID: &str = "Go to Basecamp and reply to every unread email, keep going until it's done";

    #[test]
    fn a_held_rest_is_not_drowned_in_keep_going() {
        for reply in ["", "Finished: Basecamp is open."] {
            let (inner, session) = listening();
            head_sent(&inner);
            route::submit(&inner, TO_THE_END_SAID);
            over(&inner);
            assert!(inner.read(|s| s.rest.is_some()), "held while the agent is on the part");
            crate::foreground::apply(&inner, AgentEvent::TurnEnd { ok: true, interrupted: false, text: reply.into(), duration_ms: 0 });
            let got = sent(&inner, &session);
            assert!(!got.iter().any(|m| m == prompts::KEEP_GOING), "{reply:?}: {got:#?}");
            let last = got.last().unwrap();
            assert!(last.contains("every unread email"), "{reply:?}: {got:#?}");
            assert_eq!(last.matches(prompts::TO_THE_END).count(), 1, "{last}");
            assert!(inner.read(|s| s.to_the_end.is_some() && s.rest.is_none()));
        }
    }

    #[test]
    fn a_head_start_too_late_to_go_leaves_the_request_alone() {
        let (inner, _session) = listening();
        inner.update(|s| {
            s.head = None;
            s.to_the_end = Some(prompts::TO_THE_END_TURNS);
            s.phase = Phase::Thinking;
        });
        assert!(!route::head_to_agent(&inner, "Go to Basecamp", &prompts::head_start("Go to Basecamp"), 12345));
        assert!(inner.read(|s| s.to_the_end.is_some()), "a refused head start cleared to_the_end");
        assert!(inner.seen_front.lock().unwrap().is_none());
    }

    #[test]
    fn a_session_gone_while_stopped_starts_nothing() {
        let (inner, _session) = listening();
        head_sent(&inner);
        route::submit(&inner, WHOLE);
        over(&inner);
        crate::engine::pause(&inner, false);
        crate::foreground::apply(&inner, AgentEvent::Exited(None));
        assert!(inner.read(|s| s.rest.is_none()));
        assert!(inner.read(|s| s.feed.items().iter().any(|f| f.text.contains("say it again"))), "the user is told");
        // Nothing went: no session was started for the rest behind the user's stop.
        assert!(inner.foreground.lock().unwrap().is_none());
    }

    /// Opens apps, slowly.
    struct SlowApps(std::sync::atomic::AtomicUsize);
    impl glide_desktop::Desktop for SlowApps {
        fn permissions(&self) -> glide_core::Permissions {
            Default::default()
        }
        fn request_permissions(&self) {}
        fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<glide_desktop::Observation, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn element_frame(&self, _: glide_desktop::ElementId) -> Option<glide_core::Rect> {
            None
        }
        fn perform(&self, a: &glide_desktop::Action) -> Result<String, glide_desktop::DesktopError> {
            if matches!(a, glide_desktop::Action::OpenApp { .. }) {
                std::thread::sleep(Duration::from_millis(400));
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            Ok("ok".into())
        }
        fn pointer(&self) -> glide_core::Point {
            Default::default()
        }
        fn screen(&self) -> glide_core::Rect {
            Default::default()
        }
        fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), glide_desktop::DesktopError> {
            Ok(())
        }
        fn app_names(&self) -> Vec<String> {
            vec!["Xcode".into()]
        }
    }

    #[test]
    fn a_cancelled_turn_while_its_app_opens_leaves_glide_idle() {
        let desk = Arc::new(SlowApps(Default::default()));
        let inner = Arc::new(Inner::new(desk.clone(), Default::default(), crate::testing::own_dir()));
        fake_judge(&inner);
        let session = Arc::new(Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session, generation: 1 });
        inner.update(|s| {
            (s.phase, s.talk, s.utt) = (Phase::Idle, Talk::HandsFree, Some(1));
            s.transcript.guess("Open Xcode and build the app");
        });
        on_words(&inner);
        let until = |what: &dyn Fn() -> bool| {
            let t = std::time::Instant::now();
            while !what() {
                assert!(t.elapsed() < Duration::from_secs(5), "timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        until(&|| inner.read(|s| s.stage.driving));
        // The user cancels the utterance (VoiceEvent::Cancelled): voice calls over(), no submit.
        over(&inner);
        until(&|| desk.0.load(std::sync::atomic::Ordering::SeqCst) > 0);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(inner.read(|s| s.phase.clone()), Phase::Idle, "panel stuck busy after a cancelled turn");
        assert!(!inner.read(|s| s.stage.driving), "driving stuck on");
    }

    #[test]
    fn a_rest_left_over_from_an_offline_turn_doesnt_ride_the_next_request() {
        let (inner, session) = listening();
        head_sent(&inner);
        route::submit(&inner, WHOLE);
        over(&inner);
        assert!(inner.read(|s| s.rest.is_some()));
        // The provider signs out mid-turn: Offline, and the turn ends.
        inner.update(|s| s.phase = Phase::Offline { reason: "signed out".into() });
        crate::foreground::apply(&inner, AgentEvent::TurnEnd { ok: false, interrupted: false, text: String::new(), duration_ms: 0 });
        // Signed in again, the user asks for something else.
        inner.update(|s| s.phase = Phase::Idle);
        route::submit(&inner, "What's the weather in Paris");
        let _ = sent(&inner, &session);
        let notice = inner.update(|s| s.take_notices()).unwrap_or_default();
        assert!(!notice.contains("reply to Sarah"), "the old request rides the new one's first tool result: {notice}");
    }

    #[test]
    fn an_open_that_ends_late_leaves_the_agents_driving_alone() {
        let desk = Arc::new(SlowApps(Default::default()));
        let inner = Arc::new(Inner::new(desk.clone(), Default::default(), crate::testing::own_dir()));
        fake_judge(&inner);
        let session = Arc::new(Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session, generation: 1 });
        inner.update(|s| {
            (s.phase, s.talk, s.utt) = (Phase::Idle, Talk::HandsFree, Some(1));
            s.transcript.guess("Open Xcode and build the app");
        });
        on_words(&inner);
        assert!(inner.read(|s| matches!(s.head, Some(Head { what: Started::Opening(_), .. }))));
        let until = |what: &dyn Fn() -> bool| {
            let t = std::time::Instant::now();
            while !what() {
                assert!(t.elapsed() < Duration::from_secs(5), "timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        // Its worker under way: the app is opening.
        until(&|| inner.read(|s| s.stage.driving));
        // The turn ends before the app is up, and the agent starts driving.
        route::submit(&inner, "Open Xcode and build the app");
        over(&inner);
        inner.update(|s| s.stage.driving = true);
        until(&|| desk.0.load(std::sync::atomic::Ordering::SeqCst) > 0);
        std::thread::sleep(Duration::from_millis(100));
        assert!(inner.read(|s| s.stage.driving), "the late open cleared the agent's driving");
    }

    #[test]
    fn a_held_rest_survives_the_next_utterances_head_start() {
        let (inner, session) = listening();
        head_sent(&inner);
        route::submit(&inner, WHOLE);
        over(&inner);
        assert!(inner.read(|s| s.rest.is_some()), "held while the agent is on the part");
        // The user goes on (a new hands-free turn) before the agent's next tool result.
        hear(&inner, "Open my calendar and add a meeting at three");
        assert!(inner.read(under_way), "a mid-task head start for the second utterance");
        turn_over(&inner);
        let _ = sent(&inner, &session);
        let notice = inner.update(|s| s.take_notices()).unwrap_or_default();
        assert!(notice.contains("reply to Sarah"), "the first request's whole was lost: {notice}");
    }

    #[test]
    fn an_answer_about_the_last_turn_starts_nothing_in_this_one() {
        let (inner, session) = listening();
        // Turn N was "Delete the old files and then empty the trash"; it ended and went whole.
        // Turn N+1 is under way: the user narrows it down.
        let turn_n = inner.read(|s| s.head_turn);
        over(&inner);
        inner.update(|s| s.transcript.guess("Delete the old files only in Downloads"));
        // The judge's answer about turn N lands now (slow answer, or asked after a rotation).
        decided(&inner, &crate::judge::Ask { text: "Delete the old files and then empty".into(), quiet: false, turn: turn_n, seq: u64::MAX, base: 0 }, Some(crate::judge::Start { said: "Delete the old files".into(), go: false, next: None }), 2500);
        ready(&inner);
        let got = sent(&inner, &session);
        assert!(got.is_empty() && inner.read(|s| s.head.is_none()), "turn N's answer started turn N+1: {got:?}");
    }

    #[test]
    fn an_older_answer_coming_late_is_passed_over() {
        let (inner, session) = listening();
        inner.update(|s| s.transcript.guess("launch Mail and Messages"));
        let turn = inner.read(|s| s.head_turn);
        let ask = |text: &str, seq| crate::judge::Ask { text: text.into(), quiet: false, turn, seq, base: 0 };
        decided(&inner, &ask("launch Mail and Messages", 9), None, 500);
        decided(&inner, &ask("launch Mail and", 8), Some(crate::judge::Start { said: "launch Mail".into(), go: true, next: None }), 900);
        assert!(sent(&inner, &session).is_empty() && inner.read(|s| s.head.is_none()));
    }

    #[test]
    fn no_judge_on_a_model_that_runs_on_this_mac() {
        let (inner, session) = listening();
        inner.settings.write().unwrap().provider = "ollama".into();
        hear(&inner, "Go to Basecamp and reply to");
        assert!(sent(&inner, &session).is_empty() && inner.read(|s| s.head.is_none() && s.head_asks == 0));
    }

    #[test]
    fn nothing_said_after_it_is_not_gone_past_it() {
        let asked = "Search for flights to Lisbon and sort";
        assert_eq!(still_said("Search for flights to Lisbon", asked, "Search for flights to Lisbon", false), None, "the second verb the judge saw is gone");
    }

    #[test]
    fn a_quiet_answer_is_not_lost_to_the_final_of_the_same_words() {
        let (inner, _session) = listening();
        inner.update(|s| s.transcript.guess("Go to Basecamp."));
        let turn = inner.read(|s| s.head_turn);
        let ask = |text: &str, quiet, seq| crate::judge::Ask { text: text.into(), quiet, turn, seq, base: 0 };
        // The Final's question (newer, not quiet) is answered first: the judge goes by the full stop.
        decided(&inner, &ask("Go to Basecamp.", false, 21), Some(crate::judge::Start { said: "Go to Basecamp.".into(), go: true, next: None }), 500);
        // The quiet question (older) comes in after it.
        decided(&inner, &ask("Go to Basecamp", true, 20), Some(crate::judge::Start { said: "Go to Basecamp".into(), go: true, next: None }), 600);
        // (Alone, or in the other order, the quiet answer starts it.)
        assert!(inner.read(|s| s.head.is_some()), "the quiet answer was passed over for a refused newer one");
    }

    #[test]
    fn a_combined_rest_keeps_its_requests_apart() {
        let (inner, session) = listening();
        head_sent(&inner);
        route::submit(&inner, WHOLE);
        over(&inner);
        hear(&inner, "Open my calendar and add a meeting at three");
        turn_over(&inner);
        let before = sent(&inner, &session).len();
        // The session ended (foreground: Exited): idle, and the rest goes to the next one.
        inner.update(|s| s.phase = Phase::Idle);
        route::send_rest_afresh(&inner);
        let got = sent(&inner, &session);
        let afresh = got[before..].join("\n");
        assert!(!afresh.contains("I'm late Open my calendar"), "run together: {afresh}");
    }

    // The newer answer (words the recognizer has changed since) is refused; the older one, told the user went
    // quiet, must still hold.
    #[test]
    fn a_refused_newer_start_leaves_the_older_quiet_answer() {
        let (inner, _session) = listening();
        inner.update(|s| s.transcript.guess("Go to Basecamp"));
        let turn = inner.read(|s| s.head_turn);
        let ask = |text: &str, quiet, seq| crate::judge::Ask { text: text.into(), quiet, turn, seq, base: 0 };
        decided(&inner, &ask("Go to Figma", false, 21), Some(crate::judge::Start { said: "Go to Figma".into(), go: true, next: None }), 500);
        assert!(inner.read(|s| s.head.is_none()), "refused: not what is said");
        decided(&inner, &ask("Go to Basecamp", true, 20), Some(crate::judge::Start { said: "Go to Basecamp".into(), go: true, next: None }), 600);
        assert!(inner.read(|s| s.head.is_some()), "the older quiet answer was passed over");
    }

    #[test]
    fn the_voice_log_says_what_started_early() {
        let (inner, _session) = listening();
        hear(&inner, "Go to");
        hear(&inner, "Go to Basecamp and reply to");
        let (did, _) = inner.read(|s| s.head_log.clone()).unwrap();
        assert_eq!(did, "sent “Go to Basecamp” to the agent (0 ms to decide)");
        assert_eq!(inner.read(|s| s.head_asks), 3, "and about what came after it");
        over(&inner);
        assert!(inner.read(|s| s.head_log.is_none() && s.head_asks == 0), "each turn its own");
    }

    /// The user said `text` and has been quiet for a while; the main recognizer has it all.
    fn pause_after(inner: &Arc<Inner>, text: &str) {
        inner.update(|s| {
            s.transcript.guess(text);
            s.last_loud_ms = 1_000;
        });
        think_ahead(inner, 1_000 + AHEAD_QUIET_MS);
        let up = Instant::now();
        while inner.read(|s| matches!(&s.head, Some(Head { what: Started::Sending, .. }))) && up.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// What the agent's action gets when it's held, once `then` has happened.
    fn held_until(inner: &Arc<Inner>, then: impl FnOnce()) -> Result<(), String> {
        let waiting = { let inner = inner.clone(); std::thread::spawn(move || hold(&inner)) };
        std::thread::sleep(Duration::from_millis(60));
        assert!(!waiting.is_finished(), "it acted while the user may still go on");
        then();
        waiting.join().unwrap()
    }

    const NOTE: &str = "Make a note about the offsite";

    #[test]
    fn a_pause_ahead_the_agent_thinks_and_acts_once_they_are_done() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        assert_eq!(sent(&inner, &session).len(), 1);
        assert!(inner.read(held) && !inner.read(under_way));
        // The final words differ in punctuation only: it has them all.
        inner.update(|s| s.transcript.guess("Um, make a note about the offsite."));
        assert_eq!(held_until(&inner, || turn_over(&inner)), Ok(()));
        assert_eq!(sent(&inner, &session).len(), 1, "sent once");
        assert_eq!(inner.read(|s| s.requests.clone()), ["Um, make a note about the offsite."]);
        assert!(inner.read(|s| s.phase.is_busy() && !s.gate.has_pending()));
    }

    #[test]
    fn they_go_on_and_nothing_planned_for_the_half_runs() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        inner.update(|s| s.transcript.guess("Make a note about the offsite in Lisbon"));
        let got = held_until(&inner, || turn_over(&inner)).unwrap_err();
        assert!(got.contains("in Lisbon"), "{got}");
        let all = sent(&inner, &session);
        assert!(all.len() == 2 && all[1].contains("in Lisbon"), "{all:?}");
        assert!(hold(&inner).is_err(), "planned with the one refused");
        std::thread::sleep(REFUSED_WITH);
        assert_eq!(hold(&inner), Ok(()), "what it plans next runs");
        assert!(!inner.read(|s| s.gate.has_pending()), "refused once, not twice");
    }

    #[test]
    fn it_answered_before_they_went_on() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        agent_turn_ends(&inner);
        inner.update(|s| s.transcript.guess("Make a note about the offsite in Lisbon"));
        turn_over(&inner);
        let all = sent(&inner, &session);
        assert!(all.len() == 2 && all[1].contains("in Lisbon"), "{all:?}");
    }

    #[test]
    fn a_dropped_turn_is_not_acted_on() {
        let (inner, _session) = listening();
        pause_after(&inner, NOTE);
        assert!(held_until(&inner, || over(&inner)).is_err());
    }

    #[test]
    fn it_thinks_ahead_only_on_words_for_the_agent_that_sound_finished() {
        for text in ["Open Safari and", "stop", "Make a", "Make a note about the"] {
            let (inner, session) = listening();
            pause_after(&inner, text);
            assert!(sent(&inner, &session).is_empty(), "{text}");
        }
        // The quicker recognizer has more: the main one's words aren't all in yet.
        let (inner, session) = listening();
        inner.update(|s| s.early = (1, format!("{NOTE} in Lisbon")));
        pause_after(&inner, NOTE);
        assert!(sent(&inner, &session).is_empty());
    }

    #[test]
    fn a_move_the_judge_clears_goes_ahead_without_the_wait() {
        let (inner, session) = listening();
        pause_after(&inner, "Go to my Basecamp");
        assert!(inner.read(held));
        let turn = inner.read(|s| s.head_turn);
        let ask = crate::judge::Ask { text: "Go to my Basecamp".into(), quiet: true, turn, seq: 99, base: 0 };
        decided(&inner, &ask, Some(crate::judge::Start { said: "Go to my Basecamp".into(), go: true, next: None }), 500);
        assert!(inner.read(under_way));
        assert_eq!(hold(&inner), Ok(()));
        turn_over(&inner);
        assert_eq!(sent(&inner, &session).len(), 1, "it has it all");
    }

    #[test]
    fn the_quicker_ear_starts_it_before_the_main_one_has_the_words() {
        let (inner, session) = listening();
        inner.update(|s| {
            s.transcript.guess("Go to");
            s.early = (1, "Go to Basecamp and reply".into());
        });
        on_words(&inner);
        ready(&inner);
        assert!(sent(&inner, &session)[0].contains("Go to Basecamp\n"));
        // Another utterance's early words are nothing to this one.
        inner.update(|s| s.early.0 = 7);
        assert_eq!(so_far(&inner), "Go to");
    }

    // From the simulator: "called Invoices" was taken as complete, "2026" came in meanwhile, and a
    // folder with the wrong name was made.
    #[test]
    fn a_thing_to_do_waits_for_more_in_the_words_the_judge_saw() {
        let (inner, _session) = listening();
        inner.update(|s| s.transcript.guess("Make a folder called Invoices 2026"));
        let turn = inner.read(|s| s.head_turn);
        let ask = |text: &str, seq| crate::judge::Ask { text: text.into(), quiet: false, turn, seq, base: 0 };
        let start = |said: &str| Some(crate::judge::Start { said: said.into(), go: false, next: None });
        decided(&inner, &ask("Make a folder called Invoices", 21), start("Make a folder called Invoices"), 500);
        assert!(inner.read(|s| s.head.is_none()));
        inner.update(|s| s.transcript.guess("Make a folder called Invoices 2026 and open"));
        decided(&inner, &ask("Make a folder called Invoices 2026 and open", 22), start("Make a folder called Invoices 2026"), 500);
        assert!(inner.read(|s| s.head.is_some()));
    }

    #[test]
    fn with_its_part_done_the_agent_thinks_ahead_on_the_rest() {
        let (inner, session) = listening();
        hear(&inner, WHOLE);
        assert_eq!(sent(&inner, &session).len(), 1);
        pause_after(&inner, WHOLE);
        assert_eq!(sent(&inner, &session).len(), 1, "still on its part");
        agent_turn_ends(&inner);
        inner.update(|s| s.ahead_tried.clear());
        pause_after(&inner, WHOLE);
        let all = sent(&inner, &session);
        assert!(all.len() == 2 && all[1].contains("You already have its first part, “Go to Basecamp”"), "{all:?}");
        inner.update(|s| s.transcript.guess("Go to Basecamp and reply to Sarah saying I'm late tonight"));
        let got = held_until(&inner, || turn_over(&inner)).unwrap_err();
        assert!(got.contains("tonight"), "{got}");
        let all = sent(&inner, &session);
        assert!(all.len() == 3 && all[2].contains("“Go to Basecamp” is done"), "{all:?}");
    }

    #[test]
    fn each_part_starts_as_soon_as_it_is_said() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and open");
        assert_eq!(sent(&inner, &session).len(), 1);
        // Still on the first part: the second goes with its next result, not as a correction.
        hear(&inner, "Go to Basecamp and open the first email and reply");
        let next = inner.update(|s| s.take_notices()).unwrap();
        assert!(next.contains("[They go on] open the first email\n"), "{next}");
        assert!(!next.contains("Apply it before going on"), "{next}");
        assert_eq!(sent(&inner, &session).len(), 1);
        // Done with those: the next is a message of its own.
        agent_turn_ends(&inner);
        hear(&inner, "Go to Basecamp and open the first email and reply saying yes then search");
        let all = sent(&inner, &session);
        assert!(all.len() == 2 && all[1].contains("reply saying yes\n"), "{all:?}");
        agent_turn_ends(&inner);
        inner.update(|s| s.transcript.guess("Go to Basecamp and open the first email and reply saying yes then search for flights"));
        turn_over(&inner);
        let all = sent(&inner, &session);
        assert!(all.len() == 3 && all[2].contains("“Go to Basecamp and open the first email and reply saying yes”"), "{all:?}");
    }

    #[test]
    fn a_next_part_that_never_got_to_the_agent_isnt_said_to_be_done() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and open");
        hear(&inner, "Go to Basecamp and open the first email and reply");
        assert!(inner.read(|s| s.rest.is_some()));
        inner.update(|s| s.phase = Phase::Idle);
        inner.update(|s| s.transcript.guess("Go to Basecamp and open the first email and reply saying yes"));
        turn_over(&inner);
        let last = sent(&inner, &session).pop().unwrap();
        assert!(last.contains("“Go to Basecamp”") && !last.contains("part, “Go to Basecamp and open"), "{last}");
    }

    #[test]
    fn a_late_answer_about_a_part_already_started_starts_nothing() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and open");
        let turn = inner.read(|s| s.head_turn);
        inner.update(|s| s.transcript.guess("Go to Basecamp and go to Basecamp and open"));
        let ask = crate::judge::Ask { text: "Go to Basecamp and open".into(), quiet: false, turn, seq: u64::MAX, base: 0 };
        decided(&inner, &ask, Some(crate::judge::Start { said: "Go to Basecamp".into(), go: true, next: None }), 500);
        ready(&inner);
        assert!(sent(&inner, &session).len() == 1 && inner.read(|s| s.rest.is_none()));
    }

    fn plain_answer(inner: &Arc<Inner>, text: &str) {
        crate::foreground::apply(inner, AgentEvent::TurnEnd { ok: true, interrupted: false, text: text.into(), duration_ms: 0 });
    }

    #[test]
    fn stop_while_held_lets_nothing_go() {
        let (inner, _session) = listening();
        pause_after(&inner, NOTE);
        assert!(held_until(&inner, || crate::engine::pause(&inner, false)).is_err(), "let go by the Stop itself");
    }

    #[test]
    fn every_tool_planned_for_the_half_is_refused() {
        let (inner, _session) = listening();
        pause_after(&inner, NOTE);
        inner.update(|s| s.transcript.guess("Make a note about the offsite in Lisbon"));
        let other = { let inner = inner.clone(); std::thread::spawn(move || hold(&inner)) };
        let one = held_until(&inner, || turn_over(&inner));
        let two = other.join().unwrap();
        assert!(one.is_err() && two.is_err(), "{one:?} {two:?}");
    }

    #[test]
    fn a_model_change_while_held_lets_nothing_go() {
        let (inner, _session) = listening();
        pause_after(&inner, NOTE);
        assert!(held_until(&inner, || crate::foreground::end_session(&inner)).is_err());
    }

    #[test]
    fn a_session_gone_while_held_lets_nothing_go() {
        let (inner, _session) = listening();
        pause_after(&inner, NOTE);
        assert!(held_until(&inner, || crate::foreground::apply(&inner, AgentEvent::Exited(None))).is_err());
    }

    #[test]
    fn a_plain_answer_waits_for_the_end() {
        let (inner, session) = listening();
        pause_after(&inner, "How much is five plus ninety");
        sent(&inner, &session);
        plain_answer(&inner, "**95**");
        assert!(inner.read(|s| s.reply.is_none()), "answered while they may still go on");
    }

    #[test]
    fn a_plain_answer_given_ahead_is_still_there_at_the_end() {
        let (inner, session) = listening();
        pause_after(&inner, "How much is five plus ninety");
        sent(&inner, &session);
        plain_answer(&inner, "**95**");
        turn_over(&inner);
        let n = sent(&inner, &session).len();
        assert!(n == 2 || inner.read(|s| s.reply.is_some()), "no answer on show and none coming");
    }

    #[test]
    fn a_dropped_turn_still_in_the_outbox_is_not_sent() {
        let (inner, session) = listening();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        inner.queue_send(move || wait.recv().unwrap());
        pause_after(&inner, NOTE);
        over(&inner);
        go.send(()).unwrap();
        assert!(sent(&inner, &session).is_empty(), "sent after its interrupt");
    }

    #[test]
    fn a_request_right_after_a_dropped_turn_keeps_the_panel_busy() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        over(&inner);
        route::submit(&inner, "What's the weather in Paris");
        sent(&inner, &session);
        crate::foreground::apply(&inner, AgentEvent::TurnEnd { ok: false, interrupted: true, text: String::new(), duration_ms: 0 });
        assert!(inner.read(|s| s.phase.is_busy()), "the interrupted turn's end ended the new one");
    }

    #[test]
    fn a_dropped_turn_leaves_no_note_once_the_agent_is_done() {
        let (inner, _session) = listening();
        pause_after(&inner, NOTE);
        agent_turn_ends(&inner);
        over(&inner);
        assert!(!inner.read(|s| s.gate.has_pending()), "refuses the next watch script or background turn");
    }

    #[test]
    fn the_agent_thinks_on_the_main_recognizers_words() {
        let (inner, session) = listening();
        inner.update(|s| s.early = (1, "Make a boat about the offsite".into()));
        pause_after(&inner, NOTE);
        let got = sent(&inner, &session);
        assert!(got[0].contains(NOTE), "{got:?}");
    }

    #[test]
    fn a_number_corrected_at_the_end_is_not_the_same_words() {
        let (inner, _session) = listening();
        pause_after(&inner, "Set the line spacing to 15");
        inner.update(|s| s.transcript.guess("Set the line spacing to 1.5"));
        assert!(held_until(&inner, || turn_over(&inner)).is_err(), "15 went ahead for 1.5");
    }

    #[test]
    fn a_next_part_keeps_the_last_request_waiting() {
        let (inner, session) = listening();
        head_sent(&inner);
        route::submit(&inner, WHOLE);
        over(&inner);
        hear(&inner, "Open my calendar and add a meeting");
        hear(&inner, "Open my calendar and add a meeting at three and search");
        // The session dies: the first request goes afresh to the next one.
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 2 });
        let before = sent(&inner, &session).len();
        inner.update(|s| s.phase = Phase::Idle);
        route::send_rest_afresh(&inner);
        let got = sent(&inner, &session);
        assert!(got[before..].iter().any(|m| m.contains("reply to Sarah")), "lost: {:?}", &got[before..]);
    }

    #[test]
    fn two_parts_that_never_got_there_are_not_said_to_be_done() {
        let (inner, session) = listening();
        hear(&inner, "Go to Basecamp and open");
        hear(&inner, "Go to Basecamp and open the first email and reply");
        hear(&inner, "Go to Basecamp and open the first email and reply saying yes and search");
        crate::engine::pause(&inner, true);
        inner.update(|s| s.transcript.guess("Go to Basecamp and open the first email and reply saying yes and search for flights"));
        turn_over(&inner);
        let last = sent(&inner, &session).pop().unwrap();
        assert!(last.contains("first part, “Go to Basecamp”"), "{last}");
    }

    #[test]
    fn an_app_opened_in_a_finished_turn_is_not_told_as_part_of_the_next() {
        let (inner, session) = listening();
        inner.update(|s| {
            s.head = Some(head(1, "Open Notes", Started::Opened("Notes".into())));
            hand_over(s);
            s.head = Some(Head { said: "Open Notes and open Calendar".into(), part: "open Calendar".into(), parts: 2, ..head(2, "", Started::Opened("Calendar".into())) });
            s.transcript.guess("Open Notes and open Calendar");
        });
        turn_over(&inner);
        inner.update(|s| s.utt = Some(2));
        route::submit(&inner, "What's the weather in Paris");
        let got = sent(&inner, &session);
        assert!(!got[0].contains("while they were still saying this"), "{got:?}");
    }

    #[test]
    fn a_pause_between_two_things_lets_the_first_go_once_the_next_begins() {
        let (inner, session) = listening();
        pause_after(&inner, "Make a folder called Trips");
        assert!(inner.read(held));
        hear(&inner, "Make a folder called Trips then open");
        assert!(inner.read(under_way));
        assert_eq!(hold(&inner), Ok(()));
        assert_eq!(sent(&inner, &session).len(), 1);
    }

    /// Held with the whole of it, nothing used to start until the user was done, seconds later.
    #[test]
    fn a_pause_after_several_things_doesnt_hold_up_the_first() {
        let (inner, session) = listening();
        pause_after(&inner, "Make a folder called Trips then open Notes");
        assert!(inner.read(held));
        sent(&inner, &session);
        hear(&inner, "Make a folder called Trips then open Notes and");
        assert!(inner.read(under_way), "nothing starts until they're done");
        let got = sent(&inner, &session);
        assert!(got.len() == 2 && got[1].contains("] Make a folder called Trips\n"), "{got:?}");
        assert!(hold(&inner).is_err(), "what it planned for the whole goes before it heard");
        assert_eq!(left(&inner, "Make a folder called Trips then open Notes and"), "open Notes and");
    }

    #[test]
    fn the_main_recognizers_words_win_and_the_quicker_one_adds_to_them() {
        let early = "Open chromeand Delta chess.com then make a";
        assert_eq!(joined("Open Chrome and go to chess.com", early), "Open Chrome and go to chess.com then make a");
        assert_eq!(joined("Open Chrome and go to", "Open chrome and Delta chess"), "Open Chrome and go to");
        assert_eq!(joined("put it in my doc", "put it in my documents folder"), "put it in my documents folder");
        assert_eq!(joined("Open", "Open Chrome and go"), "Open Chrome and go");
        assert_eq!(joined("Open Chrome and go", "Open"), "Open Chrome and go");
    }

    #[test]
    fn words_that_changed_after_they_were_acted_on_dont_stop_the_next_part() {
        let (inner, session) = listening();
        hear(&inner, "Open calendar and Delta Basecamp and reply");
        inner.update(|s| s.head = Some(head(7, "Open calendar and Delta Basecamp", Started::Sent)));
        hear(&inner, "Open Calendar and go to Basecamp then make a folder called Trips then open");
        // The agent is on the part before: with its next result.
        let next = inner.read(|s| s.rest.as_ref().map(|r| r.message.clone())).unwrap_or_default();
        assert!(next.contains("make a folder called Trips"), "{next:?} {:?}", sent(&inner, &session));
    }

    #[test]
    fn it_doesnt_think_ahead_while_something_may_start() {
        let (inner, _session) = listening();
        inner.update(|s| s.head_asked = NOTE.into());
        pause_after(&inner, NOTE);
        assert!(inner.read(|s| s.head.is_none()));
        inner.update(|s| s.head_judged = NOTE.into());
        think_ahead(&inner, 1_000 + AHEAD_QUIET_MS);
        assert!(inner.read(held));
    }

    fn asked(inner: &Inner, text: &str) -> crate::judge::Ask {
        inner.read(|s| crate::judge::Ask { text: text.into(), quiet: false, turn: s.head_turn, seq: u64::MAX, base: base(s) })
    }

    #[test]
    fn a_thing_to_do_said_up_to_and_is_thought_on_and_goes_with_the_next() {
        let (inner, session) = listening();
        hear(&inner, "Make a folder called Trips and");
        waits(&inner, &asked(&inner, "Make a folder called Trips and"), true);
        ready(&inner);
        assert!(inner.read(held));
        assert!(sent(&inner, &session)[0].starts_with("Make a folder called Trips\n"), "{:?}", sent(&inner, &session));
        hear(&inner, "Make a folder called Trips and then open");
        assert!(inner.read(under_way));
        assert_eq!((hold(&inner), sent(&inner, &session).len()), (Ok(()), 1));
    }

    #[test]
    fn a_name_with_and_in_it_does_nothing_on_its_half() {
        let (inner, session) = listening();
        hear(&inner, "Make a folder called Trips and");
        waits(&inner, &asked(&inner, "Make a folder called Trips and"), true);
        ready(&inner);
        let ran = held_until(&inner, || {
            inner.update(|s| s.transcript.guess("Make a folder called Trips and Falls"));
            turn_over(&inner);
        });
        assert!(ran.is_err());
        assert!(sent(&inner, &session).pop().unwrap().contains("Make a folder called Trips and Falls"));
    }

    #[test]
    fn a_thing_to_do_is_thought_on_in_a_pause_before_the_judge_answers() {
        let (inner, _session) = listening();
        inner.update(|s| (s.head_asked, s.head_do) = (NOTE.into(), true));
        pause_after(&inner, NOTE);
        assert!(inner.read(held));
    }

    #[test]
    fn the_next_app_is_opened_as_the_agent_finishes_its_action() {
        let (inner, session, desk) = listening_with_apps();
        inner.update(|s| (s.phase, s.head) = (Phase::Acting, Some(head(5, "Make a folder called Trips", Started::Sent))));
        inner.update(|s| s.transcript.guess("Make a folder called Trips then open Xcode and"));
        decided(&inner, &asked(&inner, "open Xcode and"), Some(crate::judge::Start { said: "open Xcode".into(), go: true, next: None }), 0);
        ready(&inner);
        assert_eq!(desk.0.load(std::sync::atomic::Ordering::SeqCst), 0, "not over the agent's own action");
        open_next(&inner);
        assert_eq!(desk.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        let note = inner.update(|s| s.take_notices()).unwrap();
        assert!(note.contains("Glide has just opened Xcode"), "{note}");
        assert!(sent(&inner, &session).is_empty());
    }

    #[test]
    fn a_typed_stop_stops_it_while_it_thinks() {
        let (inner, _session) = listening();
        pause_after(&inner, NOTE);
        assert!(held_until(&inner, || route::submit(&inner, "stop")).is_err());
        assert!(inner.read(State::is_paused));
    }

    #[test]
    fn an_answer_kept_back_shows_once_its_part_is_cleared() {
        let (inner, session) = listening();
        pause_after(&inner, "Work out five plus ninety");
        sent(&inner, &session);
        plain_answer(&inner, "**95**");
        hear(&inner, "Work out five plus ninety then open TextEdit");
        assert!(inner.read(|s| s.head.as_ref().is_some_and(|h| !h.held)), "cleared by the judge");
        inner.update(|s| s.transcript.guess("Work out five plus ninety then open TextEdit please"));
        turn_over(&inner);
        let last = sent(&inner, &session).pop().unwrap();
        assert!(inner.read(|s| s.reply.is_some()) || !last.contains("don't do that again"), "never shown, and told not to do it again: {last}");
    }

    #[test]
    fn a_call_that_comes_after_they_went_on_is_refused_too() {
        use glide_mcp::ToolHandler;
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        inner.update(|s| s.transcript.guess("Make a note about the offsite in Lisbon"));
        turn_over(&inner);
        // Still writing the call as they finished: it arrives now, planned for the half.
        let out = crate::tools::Tools::new(inner.clone()).call("tell_user", &serde_json::json!({ "text": "Noted the offsite." }));
        assert!(out.is_error && inner.read(|s| s.reply.is_none()), "spoke for the half: {}", out.first_text());
    }

    #[test]
    fn a_call_that_comes_after_the_turn_was_dropped_is_refused() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        over(&inner);
        assert!(inner.read(|s| s.stopping), "interrupted, its end not in yet");
        assert!(hold(&inner).is_err(), "a call already on its way acts for a dropped turn");
    }

    #[test]
    fn a_dropped_turns_answer_is_not_shown() {
        let (inner, session) = listening();
        pause_after(&inner, "How much is five plus ninety");
        sent(&inner, &session);
        over(&inner);
        // It was done just before the interrupt got there.
        plain_answer(&inner, "**95**");
        assert!(inner.read(|s| s.reply.is_none()));
    }

    #[test]
    fn a_dropped_turn_is_not_kept_going() {
        let (inner, session) = listening();
        pause_after(&inner, "Reply to every email until it's done");
        sent(&inner, &session);
        over(&inner);
        assert_eq!((sent(&inner, &session).len(), inner.read(|s| s.to_the_end.is_some())), (1, false));
        plain_answer(&inner, "Three of five done.");
        let got = sent(&inner, &session);
        assert!(!got.iter().any(|m| m == prompts::KEEP_GOING), "{got:?}");
    }

    #[test]
    fn notes_that_went_with_an_unsent_message_are_kept() {
        let (inner, session) = listening();
        inner.update(|s| s.inbox.push(prompts::opened_for_user("open Notes", "Notes")));
        inner.queue_send(|| std::thread::sleep(Duration::from_millis(200)));
        pause_after(&inner, NOTE);
        over(&inner);
        route::submit(&inner, "What's the weather in Paris");
        let got = sent(&inner, &session);
        assert!(got.len() == 1 && got[0].contains("Glide opened Notes"), "{got:?}");
    }

    #[test]
    fn after_a_pause_inside_a_part_it_still_starts_once_the_next_begins() {
        let (inner, session) = listening();
        pause_after(&inner, "Make a folder called Trips");
        assert_eq!(sent(&inner, &session).len(), 1);
        hear(&inner, "Make a folder called Trips in my Documents then open");
        assert!(inner.read(under_way), "nothing starts for the rest of the turn");
    }

    #[test]
    fn a_stop_while_it_thinks_ahead_holds_when_they_go_on() {
        let (inner, session) = listening();
        pause_after(&inner, "Make a folder called Trips");
        sent(&inner, &session);
        crate::engine::pause(&inner, false);
        hear(&inner, "Make a folder called Trips in my Documents then open");
        let got = sent(&inner, &session);
        assert!(inner.read(State::is_paused) && got.len() == 1, "un-stopped itself: {:?} {got:?}", inner.read(|s| s.phase.clone()));
    }

    #[test]
    fn a_model_change_keeps_a_half_request_from_the_new_session() {
        let (inner, _old) = listening();
        inner.queue_send(|| std::thread::sleep(Duration::from_millis(200)));
        pause_after(&inner, NOTE);
        crate::foreground::end_session(&inner);
        let new = Arc::new(Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: new.clone(), generation: 2 });
        let got = sent(&inner, &new);
        assert!(got.is_empty() || hold(&inner).is_err(), "sent with nothing holding it: {got:?}");
    }

    #[test]
    fn a_new_session_is_not_refused_for_the_last_ones_words() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        inner.update(|s| s.transcript.guess("Make a note about the offsite in Lisbon"));
        turn_over(&inner);
        crate::foreground::apply(&inner, AgentEvent::Exited(None));
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 2 });
        route::submit(&inner, "What's the weather in Paris");
        sent(&inner, &session);
        assert_eq!(hold(&inner), Ok(()));
    }

    #[test]
    fn a_request_after_a_stop_is_not_refused_for_the_last_ones_words() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        inner.update(|s| s.transcript.guess("Make a note about the offsite in Lisbon"));
        turn_over(&inner);
        sent(&inner, &session);
        crate::engine::pause(&inner, false);
        route::submit(&inner, "What's the weather in Paris");
        sent(&inner, &session);
        // The stopped turn's end, then the new one's first call.
        crate::foreground::apply(&inner, AgentEvent::TurnEnd { ok: false, interrupted: true, text: String::new(), duration_ms: 0 });
        assert_eq!(hold(&inner), Ok(()));
    }

    #[test]
    fn a_look_planned_with_it_doesnt_let_a_late_call_through() {
        use glide_mcp::ToolHandler;
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        inner.update(|s| s.transcript.guess("Make a note about the offsite in Lisbon"));
        turn_over(&inner);
        // Two calls written together before it heard: a look, and the words for the half.
        let tools = crate::tools::Tools::new(inner.clone());
        tools.call("observe", &serde_json::json!({}));
        let out = tools.call("tell_user", &serde_json::json!({ "text": "Noted the offsite." }));
        assert!(out.is_error && inner.read(|s| s.reply.is_none()), "spoke for the half");
    }

    #[test]
    fn a_call_that_comes_after_a_stop_and_the_turns_end_is_refused() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        crate::engine::pause(&inner, false);
        turn_over(&inner);
        assert!(inner.read(|s| s.is_paused() && s.stopping), "stopped, its end not in yet");
        assert!(hold(&inner).is_err(), "goes though the user stopped it");
    }

    #[test]
    fn a_plain_answer_right_after_a_dropped_turn_is_shown() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        over(&inner);
        route::submit(&inner, "How much is five plus ninety");
        sent(&inner, &session);
        crate::foreground::apply(&inner, AgentEvent::TurnEnd { ok: false, interrupted: true, text: String::new(), duration_ms: 0 });
        plain_answer(&inner, "**95**");
        assert!(inner.read(|s| s.reply.is_some()), "nobody sees the answer");
    }

    /// Listening on a desktop that opens apps, and counts them.
    fn listening_with_apps() -> (Arc<Inner>, Arc<Recorded>, Arc<SlowApps>) {
        let desk = Arc::new(SlowApps(Default::default()));
        let inner = Arc::new(Inner::new(desk.clone(), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| (s.phase, s.talk, s.utt) = (Phase::Idle, Talk::HandsFree, Some(1)));
        fake_judge(&inner);
        (inner, session, desk)
    }

    /// The agent writes an `act` call that opens an app, as its stream brings it.
    fn agent_writes_an_act(inner: &Arc<Inner>) {
        crate::foreground::apply(inner, AgentEvent::ToolInputDelta { index: 0, json: r#"{"actions": [{"do": "open_app", "name": "Xcode"}"#.into() });
        std::thread::sleep(Duration::from_millis(700));
    }

    #[test]
    fn a_dropped_turns_act_still_being_written_runs_nothing() {
        let (inner, session, desk) = listening_with_apps();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        crate::tools::early_start(&inner, 0, "mcp__glide__act");
        // Quiet since (`pause_after`: last heard at 1 s). The recognizer cancels the utterance, as `voice` does it.
        std::thread::sleep(Duration::from_millis(1_700));
        inner.update(|s| (s.transcript, s.utt) = (Default::default(), None));
        over(&inner);
        agent_writes_an_act(&inner);
        assert_eq!(desk.0.load(std::sync::atomic::Ordering::SeqCst), 0, "opened an app for a dropped turn");
    }

    #[test]
    fn a_dropped_turns_act_doesnt_leave_the_panel_working() {
        let (inner, session, _desk) = listening_with_apps();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        crate::tools::early_start(&inner, 0, "mcp__glide__act");
        // Quiet since (`pause_after`: last heard at 1 s). The recognizer cancels the utterance, as `voice` does it.
        std::thread::sleep(Duration::from_millis(1_700));
        inner.update(|s| (s.transcript, s.utt) = (Default::default(), None));
        over(&inner);
        agent_writes_an_act(&inner);
        crate::foreground::apply(&inner, AgentEvent::TurnEnd { ok: false, interrupted: true, text: String::new(), duration_ms: 0 });
        assert_eq!(inner.read(|s| s.phase.clone()), Phase::Idle, "nothing runs, and the panel says it does");
    }

    #[test]
    fn a_stop_before_the_message_left_holds_after_the_turns_end() {
        let (inner, session) = listening();
        inner.queue_send(|| std::thread::sleep(Duration::from_millis(200)));
        pause_after(&inner, NOTE);
        crate::engine::pause(&inner, false);
        turn_over(&inner);
        let got = sent(&inner, &session);
        assert!(inner.read(State::is_paused));
        assert!(got.is_empty() || hold(&inner).is_err(), "stopped, yet the agent got it and its calls go: {got:?}");
    }

    #[test]
    fn a_word_the_two_hear_split_is_not_said_twice() {
        assert_eq!(joined("Make a folder called Roadmap", "make a folder called road map then open"), "Make a folder called Roadmap then open");
        assert_eq!(joined("Go to chess.com", "go to chess dot com then open"), "Go to chess.com then open");
    }

    #[test]
    fn an_address_the_quicker_one_spells_out_opens_as_said() {
        let (inner, _session) = listening();
        inner.update(|s| s.early = (1, "go to chess dot com then open".into()));
        hear(&inner, "Go to chess.com");
        let did = inner.read(|s| s.head_log.clone()).map(|l| l.0).unwrap_or_default();
        assert!(!did.contains("chess.com.com"), "{did}");
    }

    #[test]
    fn a_half_spelled_address_is_not_opened() {
        let (inner, _session) = listening();
        // The main recognizer spells its last word out: ".com" is ".co" for a moment.
        inner.update(|s| s.transcript.guess("Go to chess.co"));
        let turn = inner.read(|s| s.head_turn);
        let ask = crate::judge::Ask { text: "Go to chess.co".into(), quiet: false, turn, seq: u64::MAX, base: 0 };
        decided(&inner, &ask, Some(crate::judge::Start { said: "Go to chess.co".into(), go: true, next: None }), 500);
        let did = inner.read(|s| s.head_log.clone()).map(|l| l.0).unwrap_or_default();
        assert!(!did.contains("opened chess.co "), "{did}");
    }

    /// Has the draw.io app, and keeps what it's told to do.
    #[derive(Default)]
    struct DrawIo(std::sync::Mutex<Vec<String>>);
    impl glide_desktop::Desktop for DrawIo {
        fn permissions(&self) -> glide_core::Permissions {
            Default::default()
        }
        fn request_permissions(&self) {}
        fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<glide_desktop::Observation, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn element_frame(&self, _: glide_desktop::ElementId) -> Option<glide_core::Rect> {
            None
        }
        fn perform(&self, a: &glide_desktop::Action) -> Result<String, glide_desktop::DesktopError> {
            self.0.lock().unwrap().push(format!("{a:?}"));
            Ok("ok".into())
        }
        fn pointer(&self) -> glide_core::Point {
            Default::default()
        }
        fn screen(&self) -> glide_core::Rect {
            Default::default()
        }
        fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), glide_desktop::DesktopError> {
            Ok(())
        }
        fn app_names(&self) -> Vec<String> {
            vec!["draw.io".into()]
        }
    }

    #[test]
    fn an_installed_app_named_like_a_site_opens_as_the_app() {
        let desk = Arc::new(DrawIo::default());
        let inner = Arc::new(Inner::new(desk.clone(), Default::default(), crate::testing::own_dir()));
        crate::tools::open_app_talking(&inner, &route::app_to_open(&inner, "Open draw.io").unwrap()).unwrap();
        let did = desk.0.lock().unwrap().clone();
        assert!(did.iter().any(|a| a.starts_with("OpenApp")), "{did:?}");
    }

    #[test]
    fn a_site_whose_open_was_lost_still_opens() {
        let (inner, session, desk) = listening_with_apps();
        inner.update(|s| s.transcript.guess("chess.com. Then start"));
        decided(&inner, &asked(&inner, "chess.com. Then start"), Some(crate::judge::Start { said: "chess.com".into(), go: true, next: None }), 0);
        ready(&inner);
        assert!(inner.read(|s| matches!(&s.head, Some(Head { what: Started::Opened(at), .. }) if at == "chess.com")), "{:?}", inner.read(|s| s.head.clone()));
        assert!(sent(&inner, &session).is_empty());
        drop(desk);
    }

    #[test]
    fn a_move_after_an_okay_is_asked_for_once() {
        let (inner, session) = listening();
        pause_after(&inner, "Okay so go to my Basecamp");
        assert!(inner.read(held));
        let turn = inner.read(|s| s.head_turn);
        let ask = crate::judge::Ask { text: "Okay so go to my Basecamp".into(), quiet: true, turn, seq: u64::MAX, base: 0 };
        decided(&inner, &ask, Some(crate::judge::Start { said: "go to my Basecamp".into(), go: true, next: None }), 500);
        ready(&inner);
        turn_over(&inner);
        agent_turn_ends(&inner);
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 1, "it had the whole already: {got:#?}");
    }

    /// The agent is on "Make a folder called Trips", and "open Xcode" waits for its next result.
    fn xcode_waits() -> (Arc<Inner>, Arc<SlowApps>) {
        let (inner, _session, desk) = listening_with_apps();
        inner.update(|s| (s.phase, s.head) = (Phase::Acting, Some(head(5, "Make a folder called Trips", Started::Sent))));
        hear(&inner, "Make a folder called Trips then open Xcode and");
        ready(&inner);
        if !inner.read(|s| s.rest.as_ref().is_some_and(|r| r.opens.is_some())) {
            decided(&inner, &asked(&inner, "open Xcode and"), Some(crate::judge::Start { said: "open Xcode".into(), go: true, next: None }), 0);
            ready(&inner);
        }
        assert!(inner.read(|s| s.rest.as_ref().is_some_and(|r| r.opens.is_some())), "the setup: it waits");
        (inner, desk)
    }

    fn opened(desk: &SlowApps) -> usize {
        desk.0.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[test]
    fn the_next_app_isnt_opened_after_a_plan_before_the_agent_did_anything() {
        use glide_mcp::ToolHandler;
        let (inner, desk) = xcode_waits();
        let out = crate::tools::Tools::new(inner.clone()).call("plan", &serde_json::json!({ "steps": [{ "title": "Make the folder", "status": "active" }, { "title": "Open Xcode", "status": "pending" }] }));
        assert!(!out.is_error, "{}", out.first_text());
        assert_eq!(opened(&desk), 0, "Xcode came up before the folder was made: {}", out.first_text());
    }

    #[test]
    fn the_next_app_isnt_opened_after_an_action_that_failed() {
        use glide_mcp::ToolHandler;
        let (inner, desk) = xcode_waits();
        let out = crate::tools::Tools::new(inner.clone()).call("act", &serde_json::json!({ "actions": [{ "do": "click", "element": 9999 }] }));
        assert!(out.is_error, "the setup: it fails: {}", out.first_text());
        assert_eq!(opened(&desk), 0, "Xcode came up over a folder that isn't made: {}", out.first_text());
    }

    #[test]
    fn the_next_app_isnt_opened_once_they_took_it_back() {
        let (inner, desk) = xcode_waits();
        hear(&inner, "Make a folder called Trips then open Xcode and no wait don't open Xcode");
        open_next(&inner);
        assert_eq!(opened(&desk), 0, "opened after \"no wait, don't open Xcode\"");
    }

    #[test]
    fn what_glide_opened_before_a_pause_is_not_asked_about_again() {
        let (inner, session) = listening();
        inner.update(|s| s.head = Some(Head { part: "go to chess.com".into(), parts: 2, ..head(5, "Open Chrome and go to chess.com", Started::Opened("chess.com".into())) }));
        pause_after(&inner, "Open Chrome and go to chess.com Then make a new folder in my documents");
        ready(&inner);
        assert!(inner.read(held));
        hear(&inner, "Open Chrome and go to chess.com Then make a new folder in my documents and then open");
        // The folder is the first thing left, and what the agent is thinking on: it's let go.
        assert!(!inner.read(held), "the folder still waits");
        assert_eq!(hold(&inner), Ok(()));
        assert_eq!(sent(&inner, &session).len(), 1);
    }

    #[test]
    fn the_next_app_opens_once_the_agent_says_it_is_done() {
        use glide_mcp::ToolHandler;
        for (finishes, opens) in [(false, 0), (true, 1)] {
            let (inner, desk) = xcode_waits();
            let out = crate::tools::Tools::new(inner.clone()).call("act", &serde_json::json!({ "actions": [{ "do": "wait", "ms": 1 }], "observe_after": false, "last": finishes }));
            assert!(!out.is_error, "{}", out.first_text());
            assert_eq!(opened(&desk), opens, "finishes: {finishes}: {}", out.first_text());
            assert!(out.first_text().contains("open Xcode"), "it hears of it either way: {}", out.first_text());
        }
    }

    #[test]
    fn a_plan_for_all_they_said_isnt_dropped_for_its_first_part_unless_they_go_on() {
        let (inner, session) = listening();
        inner.update(|s| s.head = Some(head(5, "Open Calculator", Started::Opened("Calculator".into()))));
        pause_after(&inner, "Open Calculator and work out 12 times 12, then copy the result.");
        assert!(inner.read(held));
        let first = |asked: &str| {
            let ask = crate::judge::Ask { quiet: true, ..self::asked(&inner, asked) };
            decided(&inner, &ask, Some(crate::judge::Start { said: "work out 12 times 12".into(), go: false, next: Some("copy".into()) }), 500);
            ready(&inner);
        };
        first("work out 12 times 12, then copy the result.");
        assert!(inner.read(held), "they said nothing more: they may be done");
        assert_eq!(sent(&inner, &session).len(), 1);
        inner.update(|s| s.transcript.guess("Open Calculator and work out 12 times 12, then copy the result. Then paste it"));
        first("work out 12 times 12, then copy the result. Then paste it");
        assert!(inner.read(under_way), "they go on: the first part starts");
    }

    #[test]
    fn a_question_waits_for_the_user_to_be_done() {
        use glide_mcp::ToolHandler;
        let (inner, session) = listening();
        pause_after(&inner, "Make a folder called Trips.");
        assert!(inner.read(held));
        let ask = || crate::tools::Tools::new(inner.clone()).call("ask_user", &serde_json::json!({ "question": "Where?" }));
        let out = ask();
        assert!(out.is_error && out.first_text().contains("still talking"), "{}", out.first_text());
        assert!(inner.read(|s| s.review.is_none()), "in the way of what they say next");
        // It ended its turn, and that was all they said: it hears so, and can ask.
        agent_turn_ends(&inner);
        turn_over(&inner);
        let got = sent(&inner, &session);
        assert!(got.len() == 2 && got[1].contains("whole request"), "{got:#?}");
        assert!(!not_yet(&inner));
    }

    #[test]
    fn a_not_in_the_next_part_doesnt_take_back_the_one_waiting() {
        let (inner, desk) = xcode_waits();
        hear(&inner, "Make a folder called Trips then open Xcode and write that I'm not coming");
        open_next(&inner);
        assert_eq!(opened(&desk), 1);
    }

    #[test]
    fn a_request_that_ends_on_the_held_part_is_told_thats_all() {
        let (inner, session) = listening();
        hear(&inner, "Tell me what's on my calendar and");
        waits(&inner, &asked(&inner, "Tell me what's on my calendar and"), true);
        ready(&inner);
        assert!(inner.read(held));
        // The recognizer's final words: that "and" was a breath.
        inner.update(|s| s.transcript.guess("Tell me what's on my calendar."));
        assert_eq!(held_until(&inner, || turn_over(&inner)), Ok(()));
        let notes = inner.update(|s| s.take_notices());
        let got = sent(&inner, &session);
        assert!(got.len() > 1 || notes.is_some(), "all it ever got says the rest follows and nothing to tell them: {got:?}");
    }

    // ---- Eighth review: each of these fails on the working tree over 548aa7c. ----

    /// The agent, on "Make a folder called Trips", wants to know where, is told to wait, and ends its turn.
    fn asks_where(inner: &Arc<Inner>) {
        use glide_mcp::ToolHandler;
        let out = crate::tools::Tools::new(inner.clone()).call("ask_user", &serde_json::json!({ "question": "Where?" }));
        assert!(out.is_error && out.first_text().contains("still talking"), "the setup: {}", out.first_text());
    }

    #[test]
    fn a_question_on_the_first_part_is_asked_when_glide_opened_the_last() {
        let (inner, session, desk) = listening_with_apps();
        inner.update(|s| (s.phase, s.head) = (Phase::Acting, Some(head(5, "Make a folder called Trips", Started::Sent))));
        inner.update(|s| s.transcript.guess("Make a folder called Trips then open Xcode"));
        asks_where(&inner);
        agent_turn_ends(&inner);
        decided(&inner, &crate::judge::Ask { quiet: true, ..asked(&inner, "open Xcode") }, Some(crate::judge::Start { said: "open Xcode".into(), go: true, next: None }), 0);
        ready(&inner);
        assert_eq!(opened(&desk), 1, "the setup: Glide opens it");
        turn_over(&inner);
        let got = sent(&inner, &session);
        assert!(!got.is_empty(), "it was told it would hear when they're done; nothing came, and the folder is never made");
    }

    #[test]
    fn a_question_on_the_first_part_is_asked_when_the_last_went_with_a_result() {
        let (inner, session, _desk) = listening_with_apps();
        inner.update(|s| (s.phase, s.head) = (Phase::Acting, Some(head(5, "Make a folder called Trips", Started::Sent))));
        inner.update(|s| s.transcript.guess("Make a folder called Trips then open Xcode"));
        asks_where(&inner);
        decided(&inner, &asked(&inner, "open Xcode"), Some(crate::judge::Start { said: "open Xcode".into(), go: true, next: None }), 0);
        ready(&inner);
        agent_turn_ends(&inner);
        turn_over(&inner);
        agent_turn_ends(&inner);
        let got = sent(&inner, &session);
        assert!(got.iter().any(|m| m.contains("whole request")), "never told they're done, so it never asks: {got:#?}");
    }

    #[test]
    fn a_question_is_asked_though_the_agent_closed_with_a_few_words() {
        let (inner, session) = listening();
        pause_after(&inner, "Make a folder called Trips.");
        sent(&inner, &session);
        asks_where(&inner);
        plain_answer(&inner, "I'll ask where the folder goes once they're done.");
        turn_over(&inner);
        let got = sent(&inner, &session);
        assert!(got.len() > 1, "its closing words passed for the answer: no question, no folder: {got:#?}");
    }

    #[test]
    fn taking_back_a_part_doesnt_lose_the_request_waiting_before_it() {
        let (inner, session, _desk) = listening_with_apps();
        // The last request's whole still waits for the agent's next result, and they go on to another.
        inner.update(|s| {
            s.rest = Some(crate::state::Rest { said: "Go to Basecamp and reply to Sarah".into(), message: "REPLY TO SARAH".into(), had: None, opens: None, older: None });
            (s.phase, s.head) = (Phase::Acting, Some(head(5, "Make a folder called Trips", Started::Sent)));
            s.transcript.guess("Make a folder called Trips then open Xcode and");
        });
        decided(&inner, &asked(&inner, "open Xcode and"), Some(crate::judge::Start { said: "open Xcode".into(), go: true, next: None }), 0);
        ready(&inner);
        assert!(inner.read(|s| s.rest.as_ref().is_some_and(|r| r.message.contains("SARAH") && r.message.contains("open Xcode"))), "the setup: both wait");
        inner.update(|s| s.transcript.guess("Make a folder called Trips then open Xcode and no wait don't"));
        recheck(&inner);
        let note = inner.update(|s| s.take_notices()).unwrap_or_default();
        agent_turn_ends(&inner);
        turn_over(&inner);
        let got = sent(&inner, &session);
        assert!(note.contains("SARAH") || got.iter().any(|m| m.contains("SARAH")), "the reply to Sarah is gone: {note:?} {got:#?}");
    }

    // ---- Ninth review ----

    #[test]
    fn a_stop_holds_though_a_question_waited() {
        let (inner, session) = listening();
        pause_after(&inner, NOTE);
        sent(&inner, &session);
        asks_where(&inner);
        crate::engine::pause(&inner, false);
        assert!(inner.read(State::is_paused), "the setup: stopped while it worked");
        turn_over(&inner);
        let got = sent(&inner, &session);
        assert!(inner.read(State::is_paused) && got.len() == 1, "stopped, and started again by the end of the same words: {got:#?}");
    }

    #[test]
    fn a_stop_holds_though_the_agent_was_told_more_would_follow() {
        let (inner, session) = listening();
        hear(&inner, "Make a folder called Trips and");
        waits(&inner, &asked(&inner, "Make a folder called Trips and"), true);
        ready(&inner);
        assert!(inner.read(held));
        crate::engine::pause(&inner, false);
        assert!(inner.read(State::is_paused), "the setup: stopped while it thought");
        inner.update(|s| s.transcript.guess("Make a folder called Trips."));
        turn_over(&inner);
        let got = sent(&inner, &session);
        assert!(inner.read(State::is_paused) && got.len() == 1, "stopped, and started again by the end of the same words: {got:#?}");
    }

    #[test]
    fn a_question_doesnt_lose_the_request_waiting_before_it_with_the_session() {
        let (inner, session) = listening();
        inner.update(|s| {
            s.rest = Some(crate::state::Rest { said: "Reply to Sarah".into(), message: "Reply to Sarah".into(), had: None, opens: None, older: None });
            (s.phase, s.head) = (Phase::Acting, Some(head(5, NOTE, Started::Sent)));
            s.transcript.guess(NOTE);
        });
        asks_where(&inner);
        turn_over(&inner);
        // The session dies before its next result: the next one gets what was said.
        inner.update(|s| s.phase = Phase::Idle);
        route::send_rest_afresh(&inner);
        let got = sent(&inner, &session);
        assert!(got.iter().any(|m| m.contains("Sarah")), "the reply to Sarah is gone: {got:#?}");
    }

    #[test]
    fn a_name_on_screen_is_not_the_site() {
        let (inner, _session, _desk) = listening_with_apps();
        // A "GitHub" tab or channel in front of them: what "go to GitHub" means, as for an app's name.
        inner.update(|s| s.screen_words = ["GitHub".to_string()].into_iter().collect());
        assert_eq!(route::app_to_open(&inner, "Go to GitHub"), None);
    }

    #[test]
    fn the_installed_app_in_front_is_not_its_site() {
        struct Chat;
        impl glide_desktop::Desktop for Chat {
            fn permissions(&self) -> glide_core::Permissions {
                Default::default()
            }
            fn request_permissions(&self) {}
            fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<glide_desktop::Observation, glide_desktop::DesktopError> {
                Err(glide_desktop::DesktopError::Failed("no".into()))
            }
            fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
                Err(glide_desktop::DesktopError::Failed("no".into()))
            }
            fn element_frame(&self, _: glide_desktop::ElementId) -> Option<glide_core::Rect> {
                None
            }
            fn perform(&self, _: &glide_desktop::Action) -> Result<String, glide_desktop::DesktopError> {
                Ok("ok".into())
            }
            fn pointer(&self) -> glide_core::Point {
                Default::default()
            }
            fn screen(&self) -> glide_core::Rect {
                Default::default()
            }
            fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), glide_desktop::DesktopError> {
                Ok(())
            }
            fn app_names(&self) -> Vec<String> {
                vec!["ChatGPT".into()]
            }
        }
        let inner = Inner::new(Arc::new(Chat), Default::default(), crate::testing::own_dir());
        assert_eq!(route::app_to_open(&inner, "Go to ChatGPT").as_deref(), Some("ChatGPT"));
        // Its name is on screen (a menu, a Dock label): still not the web site.
        inner.update(|s| s.screen_words = ["ChatGPT".to_string()].into_iter().collect());
        assert_ne!(route::app_to_open(&inner, "Go to ChatGPT").as_deref(), Some("chatgpt.com"));
    }
}
