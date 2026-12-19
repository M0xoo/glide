//! Where what the user says goes, typed or spoken: the quick commands (stop, continue, yes,
//! no) are decided here by rules; everything else goes to the agent, as an interjection if it
//! is working.

use crate::foreground;
use crate::inner::Inner;
use crate::engine::pause;
use crate::prompts;
use glide_core::{classify, quiet, Command, FeedKind, IntentContext, Phase, ReviewKind, Verdict};
use std::sync::Arc;

pub fn submit(inner: &Arc<Inner>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if let Some(t) = &inner.trace {
        t.submit(text);
    }
    // "No, I said Figma": learned before anything else, so the next utterance has it.
    let learned = crate::learning::learn_from(inner, text);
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
        Command::Message(t) => message(inner, &t, learned),
    }
}

fn message(inner: &Arc<Inner>, text: &str, learned: Option<(String, String)>) {
    // Said, not typed: logged, kept for a "no, I said …" to correct, and sent with the
    // recognizer's other readings when they differ in a word that matters.
    let heard = crate::learning::heard_for(inner, text);
    if let Some(h) = &heard {
        crate::learning::log(inner, h, text, learned.clone());
        // A correction (whether it taught anything or not) isn't a request a later "no, I
        // said …" could correct.
        if glide_core::learn::correction(text).is_none() {
            let h = h.clone();
            inner.update_quiet(|s| {
                s.last_voice_request = Some(h);
                false
            });
        }
    }
    let also = heard.as_ref().and_then(crate::learning::other_readings_note);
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
            Outgoing::Now(with_also(prompts::interjection(text), &also))
        }
        Phase::Paused { .. } => {
            s.gate.reset();
            s.phase = Phase::Thinking;
            Outgoing::AfterPause(with_also(text.to_string(), &also))
        }
        _ => {
            s.gate.reset();
            s.phase = Phase::Thinking;
            let mut notes = std::mem::take(&mut s.inbox);
            notes.extend(front.as_ref().map(|(app, window)| prompts::in_front(app, window.as_deref())));
            Outgoing::Request(with_also(with_notes(notes, text), &also))
        }
    });
    match outgoing {
        // Behind any message still reading the screen, so they arrive in order.
        Outgoing::Now(message) => {
            let sender = inner.clone();
            inner.queue_send(move || current_session(&sender, session).send(&message));
        }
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

/// Read the user's screen and send what `message` makes of it, in the outbox: the caller may
/// be the UI thread (a typed message, the Continue button) or the voice thread, and reading an
/// app's accessibility tree can take a while.
fn send_with_screen(inner: &Arc<Inner>, session: Arc<dyn glide_provider::Session>, message: impl FnOnce(Option<String>) -> String + Send + 'static) {
    let reader = inner.clone();
    inner.queue_send(move || {
        let text = message(screen_within(&reader, SCREEN_BUDGET));
        current_session(&reader, session).send(&text);
    });
}

/// The session to send to now: the one a message was queued for may have been replaced while
/// it waited (a model change restarts it), and a message sent to the old one is lost.
pub(crate) fn current_session(inner: &Inner, queued_for: Arc<dyn glide_provider::Session>) -> Arc<dyn glide_provider::Session> {
    inner.session().unwrap_or(queued_for)
}

/// The user's screen, if it can be read within `budget`: an app that hangs makes every
/// accessibility call wait out its timeout, and the request must not wait on that. A read that
/// ends later is dropped whole, its element ids too (the agent never saw them).
fn screen_within(inner: &Arc<Inner>, budget: std::time::Duration) -> Option<String> {
    let started = std::time::Instant::now();
    // The reader keeps its ids only if it ends a little before the wait does, so a read that
    // made it is always the one sent.
    let keep_by = started + budget.saturating_sub(SCREEN_MARGIN);
    let (tx, rx) = std::sync::mpsc::channel();
    let inner = inner.clone();
    std::thread::spawn(move || {
        let _ = tx.send(crate::tools::screen_now(&inner, keep_by));
    });
    rx.recv_timeout(budget).ok().flatten()
}

/// The longest a message waits for the screen to go with it (a read takes tens of ms; a
/// hung app, seconds).
const SCREEN_BUDGET: std::time::Duration = std::time::Duration::from_millis(500);
/// Between the read's last moment to keep its ids and the end of the wait for it.
const SCREEN_MARGIN: std::time::Duration = std::time::Duration::from_millis(50);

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

/// The user's words, then the recognizer's other readings of them, if any.
fn with_also(message: String, also: &Option<String>) -> String {
    match also {
        Some(a) => format!("{message}\n{a}"),
        None => message,
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A desktop whose screen takes `read` to read.
    struct Slow {
        read: Duration,
    }

    impl glide_desktop::Desktop for Slow {
        fn permissions(&self) -> glide_core::Permissions {
            Default::default()
        }
        fn request_permissions(&self) {}
        fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<glide_desktop::Observation, glide_desktop::DesktopError> {
            std::thread::sleep(self.read);
            Ok(glide_desktop::Observation::default())
        }
        fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn element_frame(&self, _: glide_desktop::ElementId) -> Option<glide_core::Rect> {
            None
        }
        fn perform(&self, _: &glide_desktop::Action) -> Result<String, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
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
    }

    fn inner(read_ms: u64) -> Arc<Inner> {
        Arc::new(Inner::new(Arc::new(Slow { read: Duration::from_millis(read_ms) }), Default::default(), std::env::temp_dir()))
    }

    #[test]
    fn a_hung_app_doesnt_hold_up_the_request() {
        let started = Instant::now();
        assert!(screen_within(&inner(3_000), Duration::from_millis(100)).is_none());
        assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
        assert!(screen_within(&inner(5), Duration::from_millis(500)).is_some());
    }

    #[test]
    fn messages_go_out_in_the_order_they_were_said() {
        let inner = inner(0);
        let (tx, rx) = std::sync::mpsc::channel();
        for n in 0..20 {
            let tx = tx.clone();
            // The first one is slow, as a screen read would be: the rest still wait for it.
            inner.queue_send(move || {
                if n == 0 {
                    std::thread::sleep(Duration::from_millis(80));
                }
                tx.send(n).unwrap();
            });
        }
        let got: Vec<i32> = (0..20).map(|_| rx.recv_timeout(Duration::from_secs(2)).unwrap()).collect();
        assert_eq!(got, (0..20).collect::<Vec<_>>());
    }

    #[test]
    fn one_failed_message_doesnt_stop_the_rest() {
        let inner = inner(0);
        let (tx, rx) = std::sync::mpsc::channel();
        inner.queue_send(|| panic!("a message blew up"));
        inner.queue_send(move || tx.send("next").unwrap());
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok("next"));
    }
}
