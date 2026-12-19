//! Where what the user says goes, typed or spoken: the quick commands (stop, continue, yes,
//! no) are decided here by rules; everything else goes to the agent, as an interjection if it
//! is working.

use crate::foreground;
use crate::inner::Inner;
use crate::engine::pause;
use crate::prompts;
use glide_core::{classify, quiet, Command, FeedKind, IntentContext, Phase, ReviewKind, Verdict};
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub fn submit(inner: &Arc<Inner>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if let Some(t) = &inner.trace {
        t.submit(text);
    }
    let ctx = inner.read(|s| IntentContext { review_open: s.review.is_some(), paused: s.is_paused(), busy: s.phase.is_busy() });
    match classify(text, ctx) {
        Command::Stop => pause(inner, false),
        Command::Resume => {
            if glide_core::to_the_end(text) {
                inner.update(|s| s.to_the_end = Some(prompts::TO_THE_END_TURNS));
            }
            resume(inner)
        }
        Command::Approve => answer(inner, Verdict::Approved),
        Command::Deny => answer(inner, Verdict::Denied),
        Command::Message(t) => message(inner, &t),
    }
}

fn message(inner: &Arc<Inner>, text: &str) {
    // An open question takes the text as its answer; an open confirmation is declined
    // and the text goes to the agent as new instructions.
    let answered = inner.update(|s| {
        s.feed.push(FeedKind::User, text);
        s.asked = quiet::is_question(text);
        // The user has moved on: the last answer makes way.
        s.reply = None;
        match s.review.as_ref().map(|r| &r.review.kind) {
            Some(ReviewKind::Ask { .. }) => {
                s.close_review(Verdict::Answer(text.into()));
                true
            }
            Some(ReviewKind::Confirm { .. }) => {
                s.close_review(Verdict::Denied);
                false
            }
            None => false,
        }
    });
    if answered {
        return;
    }
    let was = inner.read(|s| s.phase.clone());
    // "down", "right, arrow": the key goes out now. Mid-task, the agent decides what it means.
    if !was.is_busy() {
        if let Some(keys) = glide_core::spoken_arrows(text) {
            return arrows(inner, text, keys);
        }
    }
    // "keep going", "finish it": carry on until it's over, not a few steps and a question.
    // Anything else the user says is a new instruction, which ends that.
    let to_the_end = glide_core::to_the_end(text);
    inner.update(|s| s.to_the_end = to_the_end.then_some(prompts::TO_THE_END_TURNS));
    let text = &if to_the_end { format!("{text}\n\n{}", prompts::TO_THE_END) } else { text.to_string() };
    if !foreground::ensure(inner) {
        return;
    }
    let Some(session) = inner.session() else { return };
    // A new request: say what's in front, so the model can often act without looking first.
    let front = if was.is_busy() { None } else { inner.desktop.front() };
    // The phase as it is now, not as read above: a turn that ended meanwhile reset the gate, and
    // a note made after that would hold up the next turn's first action.
    let outgoing = inner.update(|s| match s.phase.clone() {
        ref p if p.is_busy() => {
            s.gate.note(text);
            // A reply to a question ("what are you doing?") may be worth showing; to a
            // correction, the change on screen is the reply.
            s.reply_due = s.asked;
            s.feed.push(FeedKind::Route, "Heard you mid-task. Glide will adjust before its next action.");
            Outgoing::Now(prompts::interjection(text))
        }
        Phase::Paused { .. } => {
            s.gate.reset();
            s.phase = Phase::Thinking;
            Outgoing::AfterPause(text.to_string())
        }
        _ => {
            s.gate.reset();
            s.phase = Phase::Thinking;
            let mut notes = std::mem::take(&mut s.inbox);
            notes.extend(front.as_ref().map(|(app, window)| prompts::in_front(app, window.as_deref())));
            Outgoing::Request(with_notes(notes, text))
        }
    });
    wait_for_earlier_sends(inner);
    match outgoing {
        Outgoing::Now(message) => session.send(&message),
        // The screen goes with it, so the model can act on what's there without looking first
        // (a step, ~1.4 s; reading it takes tens of ms).
        Outgoing::Request(message) => send_with_screen(inner, session, move |screen| match screen {
            Some(screen) => prompts::request_seen(&message, &screen),
            None => message,
        }),
        Outgoing::AfterPause(text) => send_with_screen(inner, session, move |screen| match screen {
            Some(screen) => prompts::after_pause_seen(&text, &screen),
            None => format!("{text}\n\n(You were paused; the screen may have changed. Observe before acting.)"),
        }),
    }
}

/// What a message becomes for the agent.
enum Outgoing {
    /// Mid-task words, sent as they are.
    Now(String),
    /// A new request, sent with the screen as it is now.
    Request(String),
    /// Words after a pause, sent with the screen as it is now.
    AfterPause(String),
}

/// Read the user's screen and send what `message` makes of it, on a thread of its own: the
/// caller may be the UI thread (a typed message, the Continue button) or the voice thread, and
/// reading an app's accessibility tree can take a while.
fn send_with_screen(inner: &Arc<Inner>, session: Arc<dyn glide_provider::Session>, message: impl FnOnce(Option<String>) -> String + Send + 'static) {
    // Counted here, on the caller's thread: whatever is said next waits for it.
    inner.sends_pending.fetch_add(1, Ordering::SeqCst);
    let inner = inner.clone();
    std::thread::spawn(move || {
        session.send(&message(crate::tools::screen_now(&inner)));
        inner.sends_pending.fetch_sub(1, Ordering::SeqCst);
    });
}

/// A message being put together on its own thread goes first (a few hundred ms at most).
fn wait_for_earlier_sends(inner: &Inner) {
    let started = std::time::Instant::now();
    while inner.sends_pending.load(Ordering::SeqCst) > 0 && started.elapsed() < SEND_WAIT_MAX {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// How long a message waits for an earlier one still being put together.
const SEND_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(3);

/// Arrow keys said on their own: pressed at once, and the agent told with the next message.
/// On a thread of their own: typed words arrive on the UI thread, which must not sit out the
/// gaps between keys, nor wait for the panel to let go of the keyboard (that needs the UI
/// thread). One press at a time, so "left" then "down" land in that order.
fn arrows(inner: &Arc<Inner>, said: &str, keys: Vec<&'static str>) {
    static PRESSING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let (inner, said) = (inner.clone(), said.to_string());
    std::thread::spawn(move || {
        let _one_at_a_time = PRESSING.lock().unwrap_or_else(|p| p.into_inner());
        match crate::tools::press_keys(&inner, &keys) {
            Ok(()) => inner.update(|s| s.inbox.push(prompts::pressed_for_user(&said, &keys))),
            Err(e) => {
                let message = format!("Couldn't press {}: {e}", keys.join(", "));
                if let Some(t) = &inner.trace {
                    t.error(&message);
                }
                inner.update(|s| s.feed.push(FeedKind::Error, message));
            }
        }
    });
}

/// What happened since the agent's last turn, then the user's new words.
fn with_notes(notes: Vec<String>, text: &str) -> String {
    if notes.is_empty() {
        return text.to_string();
    }
    format!("{}\n\n{text}", notes.join("\n"))
}

pub fn resume(inner: &Arc<Inner>) {
    let resumed = inner.update(|s| {
        if !s.is_paused() {
            return false;
        }
        s.phase = Phase::Thinking;
        s.feed.push(FeedKind::Route, "Continuing.");
        true
    });
    if resumed && foreground::ensure(inner) {
        if let Some(session) = inner.session() {
            let to_the_end = inner.read(|s| s.to_the_end.is_some());
            wait_for_earlier_sends(inner);
            send_with_screen(inner, session, move |screen| {
                let resume = screen.map_or_else(|| prompts::RESUME.to_string(), |screen| prompts::resume_seen(&screen));
                if to_the_end { format!("{resume}\n\n{}", prompts::TO_THE_END) } else { resume }
            });
        }
    }
}

pub fn answer(inner: &Inner, verdict: Verdict) {
    inner.update(|s| s.close_review(verdict));
}
