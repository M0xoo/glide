//! Starts on what the user is saying before they've finished saying it.
//!
//! Every time words come in, the chunk model ([`glide_core::chunk`]) cuts them into actions. The
//! first one starts right away when nothing said later can make it wrong or harmful:
//!
//! - **opening an installed app** ("open Notes and write…", "go back to Chrome"): Glide does it
//!   itself, as soon as the app's whole name is heard and the user has gone on to the next action
//!   or made a short pause. Whatever comes next, the app they named is open;
//! - **going anywhere else** ("go to Gmail and reply to…"): the agent gets that part, only once
//!   the user has begun the next action, and only if the place isn't on screen already.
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
    /// The user's words for it.
    pub said: String,
    pub what: Started,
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

/// This much quiet after "Open Notes." is enough to open it (the turn itself ends after the
/// user's learned pause, 1–1.7 s: they may well go on, and the app is right either way)…
const OPEN_QUIET_MS: u64 = 300;
/// …and this much after "open Notes" with no full stop yet: "…in Chrome" may still come.
const OPEN_QUIET_OPEN_MS: u64 = 600;
/// The turn's end waits this long at most for a head start still under way: an app's launch
/// (`OPEN_MAX` + `OPEN_SETTLE_MAX` in glide-desktop), or a session starting.
const SETTLE_MAX: Duration = Duration::from_secs(8);

fn on() -> bool {
    std::env::var("GLIDE_HEAD_START").map_or(true, |v| v != "0")
}

/// May something start now? Only on a fresh turn, with Glide doing nothing else: mid-task, what
/// the user says may be a correction, and an open question takes their words as its answer.
fn free(s: &State) -> bool {
    matches!(s.talk, Talk::HandsFree | Talk::Held { .. })
        && s.head.is_none()
        && matches!(s.phase, Phase::Idle | Phase::Starting)
        && s.review.is_none()
        && s.training.is_none()
        && s.closing.is_empty()
        && !s.transcript.is_empty()
        && !s.scripting
}

/// New words came in.
pub fn on_words(inner: &Arc<Inner>) {
    if !on() || !inner.read(free) {
        return;
    }
    let text = so_far(inner);
    // "Open Calculator and…": the app's whole name, and the user has gone on. Whatever they say
    // next ("workout 12 times 12", a verb the model doesn't know), the app is right.
    if let Some((said, app)) = app_then_more(inner, &text) {
        return open(inner, said, app);
    }
    let Some(first) = glide_core::chunk::head_start(&text) else { return };
    if let Some(app) = route::app_to_open(inner, &first.text) {
        open(inner, first.text, app);
    } else if inner.read(|s| s.phase == Phase::Idle && elsewhere(s, &first.text)) {
        send(inner, first.text);
    }
}

/// A place that isn't on screen yet (a site, another folder): getting there takes a step and a
/// load, which the user's own talking can cover. What's already on screen is one click that the
/// agent does in the same step as the rest; handed over alone it costs a step (measured: +1.1 s).
fn elsewhere(s: &State, text: &str) -> bool {
    glide_core::chunk::names_a_place(text) && s.screen_words_ms.is_some() && !s.screen_words.iter().any(|w| glide_core::chunk::mentions(text, w))
}

/// The user has been quiet a moment (called a few times a second): the whole of what they said
/// so far may be an app to open.
pub fn on_quiet(inner: &Arc<Inner>, now_ms: u64) {
    if !on() {
        return;
    }
    let due = inner.update_quiet(|s| {
        let text = s.transcript.text();
        let wait = if text.trim_end().ends_with(['.', '!', '?']) { OPEN_QUIET_MS } else { OPEN_QUIET_OPEN_MS };
        let due = free(s) && s.last_loud_ms != 0 && now_ms.saturating_sub(s.last_loud_ms) >= wait && s.head_tried != text;
        if due {
            s.head_tried = s.transcript.text();
        }
        due
    });
    if !due {
        return;
    }
    let text = so_far(inner);
    let said = without_joins(&text);
    if let Some(app) = route::app_to_open(inner, said) {
        open(inner, said.to_string(), app);
    }
}

/// The installed app the words open before an "and", a "then" or a comma, and those words.
fn app_then_more(inner: &Inner, text: &str) -> Option<(String, String)> {
    let raw: Vec<&str> = text.split_whitespace().collect();
    (1..raw.len()).find_map(|i| {
        let word = raw[i].trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        let broke = matches!(word.as_str(), "and" | "then") || raw[i - 1].ends_with([',', '.', ';']);
        let said = raw[..i].join(" ");
        broke.then(|| route::app_to_open(inner, &said).map(|app| (said, app))).flatten()
    })
}

/// "Open Notes and…": the app is named, the rest is still to come.
fn without_joins(text: &str) -> &str {
    let mut t = text.trim_end();
    loop {
        let bare = t.trim_end_matches(|c: char| !c.is_alphanumeric());
        let cut = ["and", "then"].iter().find_map(|j| {
            let at = bare.len().checked_sub(j.len())?;
            let (rest, word) = (bare.get(..at)?, bare.get(at..)?);
            (word.eq_ignore_ascii_case(j) && rest.ends_with(char::is_whitespace)).then(|| rest.trim_end())
        });
        match cut {
            Some(rest) => t = rest,
            None => return t,
        }
    }
}

fn so_far(inner: &Inner) -> String {
    let (readings, arrows) = inner.read(|s| (s.transcript.readings(), s.arrows_in_play(inner.now_ms())));
    voice::corrected(inner, &readings, arrows, false).0
}

/// Takes the turn's one head start, if it's still free. Its id.
fn take(inner: &Arc<Inner>, said: &str, what: Started, note: String) -> Option<u64> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let taken = inner.update(|s| {
        if !free(s) {
            return false;
        }
        s.head = Some(Head { id, said: said.into(), what });
        s.feed.push(FeedKind::Route, note);
        true
    });
    if let (true, Some(t)) = (taken, &inner.trace) {
        t.voice("head", Some(said), None);
    }
    taken.then_some(id)
}

/// Head start `id` is `what` now (if it's still this turn's).
fn settle(inner: &Inner, id: u64, what: Started) {
    inner.update(|s| {
        if let Some(h) = s.head.as_mut().filter(|h| h.id == id) {
            h.what = what;
        }
    });
}

fn open(inner: &Arc<Inner>, said: String, app: String) {
    let Some(id) = take(inner, &said, Started::Opening(app.clone()), format!("Opening {app} while you talk.")) else { return };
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
    });
}

fn send(inner: &Arc<Inner>, said: String) {
    let Some(id) = take(inner, &said, Started::Sending, format!("Started on “{said}” while you talk.")) else { return };
    let inner = inner.clone();
    std::thread::spawn(move || {
        // A session starting can take a while: if the turn ended meanwhile, its whole request
        // went on its own, and this part mustn't come after it.
        let up = crate::foreground::ensure(&inner);
        let sent = up && route::head_to_agent(&inner, &said, &prompts::head_start(&said), id);
        settle(&inner, id, if sent { Started::Sent } else { Started::Failed });
    });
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
    inner.update(|s| {
        // An app still opening for a turn that's dropped: its worker no longer owns the phase.
        if matches!(s.head, Some(Head { what: Started::Opening(_), .. })) && s.phase == Phase::Acting {
            s.phase = Phase::Idle;
            s.stage.driving = false;
            s.stage.target = None;
        }
        s.head = None;
        s.head_tried.clear();
    });
}

/// The agent is on the part of this turn it was given: its actions don't wait for the user to
/// finish, which is the point.
pub fn under_way(s: &State) -> bool {
    matches!(&s.head, Some(Head { what: Started::Sending | Started::Sent, .. }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{NoScreen, Recorded};
    use glide_provider::AgentEvent;

    /// Listening hands-free, idle, with a session that records what it's sent.
    fn listening() -> (Arc<Inner>, Arc<Recorded>) {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), std::env::temp_dir()));
        let session = Arc::new(Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| {
            s.phase = Phase::Idle;
            s.talk = Talk::HandsFree;
            s.utt = Some(1);
            (s.screen_words, s.screen_words_ms) = (vec!["Documents".into()], Some(0));
        });
        (inner, session)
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

    const WHOLE: &str = "Go to Gmail and reply to Sarah saying I'm late";

    #[test]
    fn the_agent_starts_on_the_first_part_once_the_next_has_begun() {
        let (inner, session) = listening();
        hear(&inner, "Go to Gmail.");
        assert!(sent(&inner, &session).is_empty(), "a full stop isn't the user going on");
        hear(&inner, "Go to Gmail and reply to");
        hear(&inner, "Go to Gmail and reply to Sarah and open Notes");
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 1, "one head start a turn: {got:?}");
        assert!(got[0].contains("Go to Gmail\n") && !got[0].contains("Sarah"), "{got:?}");
        assert!(inner.read(under_way));
    }

    #[test]
    fn the_whole_request_goes_with_the_agents_next_result() {
        let (inner, session) = listening();
        hear(&inner, "Go to Gmail and reply to");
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
            hear(&inner, "Go to Gmail and reply to");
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
        hear(&inner, "Go to Gmail and reply to");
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
        hear(&inner, "Go to Gmail and reply to");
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
        hear(&inner, "Go to Gmail and reply to");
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
        hear(&inner, "Go to Gmail and reply to");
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
        hear(&inner, "Go to Gmail and reply to");
        inner.update(|s| s.transcript.guess("Go to Gmail and reply to Sarah"));
        turn_over(&inner);
        // The turn ended on a pause; the user goes on.
        route::submit(&inner, "saying I'm late");
        let notice = inner.update(|s| s.take_notices()).expect("with the next result");
        assert!(notice.contains("Go to Gmail and reply to Sarah") && notice.contains("saying I'm late"), "{notice}");
        assert!(notice.find("reply to Sarah") < notice.find("saying I'm late"), "in the order said: {notice}");
        let _ = session;
    }

    #[test]
    fn keep_going_survives_the_hand_over() {
        let (inner, session) = listening();
        hear(&inner, "Go to Gmail and reply to");
        inner.update(|s| s.transcript.guess("Go to Gmail and reply to every email until it's done"));
        turn_over(&inner);
        let notice = inner.update(|s| s.take_notices()).unwrap();
        assert!(notice.contains(prompts::TO_THE_END), "{notice}");
        // Stopped before it went, then "continue".
        let (inner, session2) = (listening().0, session);
        hear(&inner, "Go to Gmail and reply to");
        inner.update(|s| s.transcript.guess("Go to Gmail and reply to every email until it's done"));
        turn_over(&inner);
        crate::engine::pause(&inner, false);
        route::submit(&inner, "continue");
        assert!(inner.read(|s| s.to_the_end.is_some()));
        let _ = session2;
    }

    #[test]
    fn a_new_session_gets_the_request_as_said() {
        let (inner, session) = listening();
        hear(&inner, "Go to Gmail and reply to");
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
        inner.update(|s| s.head = Some(Head { id: 3, said: "Go to Gmail".into(), what: Started::Sending }));
        route::submit(&inner, WHOLE);
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 1);
        assert!(!got[0].contains("You already have"), "{got:#?}");
        assert!(!route::head_to_agent(&inner, "Go to Gmail", "Go to Gmail", 3), "the turn took it: the part doesn't go after");
    }

    #[test]
    fn a_request_made_while_its_app_opens_is_a_request() {
        let (inner, session) = listening();
        inner.update(|s| {
            s.head = Some(Head { id: 4, said: "Open Xcode".into(), what: Started::Opening("Xcode".into()) });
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
        inner.update(|s| s.head = Some(Head { id: 7, said: "Open Notes".into(), what: Started::Opening("Notes".into()) }));
        settle(&inner, 6, Started::Failed);
        assert_eq!(inner.read(|s| s.head.clone().unwrap().what), Started::Opening("Notes".into()));
    }

    #[test]
    fn what_is_on_screen_waits_for_the_rest() {
        let (inner, session) = listening();
        hear(&inner, "Go to Documents and create a new folder");
        hear(&inner, "Scroll down and find me something interesting");
        assert!(sent(&inner, &session).is_empty());
    }

    #[test]
    fn nothing_starts_mid_task_or_over_a_question() {
        let (inner, session) = listening();
        inner.update(|s| s.phase = Phase::Thinking);
        hear(&inner, WHOLE);
        assert!(inner.read(|s| s.head.is_none()));
        inner.update(|s| s.phase = Phase::Paused { took_over: false });
        hear(&inner, WHOLE);
        assert!(sent(&inner, &session).is_empty());
    }

    #[test]
    fn an_app_opened_meanwhile_is_told_with_the_request() {
        let (inner, session) = listening();
        inner.update(|s| {
            s.head = Some(Head { id: 0, said: "Open Notes".into(), what: Started::Opened("Notes".into()) });
            s.transcript.guess("Open Notes and write buy milk");
        });
        turn_over(&inner);
        let got = sent(&inner, &session);
        assert_eq!(got.len(), 1);
        assert!(got[0].contains("Glide opened Notes as soon as it heard “Open Notes”") && got[0].contains("Open Notes and write buy milk"), "{got:?}");
    }

    #[test]
    fn a_join_left_hanging_is_not_part_of_the_app() {
        assert_eq!(without_joins("Open Notes and"), "Open Notes");
        assert_eq!(without_joins("Open Notes, and then"), "Open Notes,");
        assert_eq!(without_joins("Open Notes."), "Open Notes.");
        assert_eq!(without_joins("Open Finland"), "Open Finland");
        assert_eq!(without_joins("and"), "and");
    }

    /// The first part sent and taken up: the agent is on it.
    fn head_sent(inner: &Arc<Inner>) {
        hear(inner, "Go to Gmail and reply to");
        assert!(inner.read(under_way));
        inner.update(|s| s.phase = Phase::Thinking);
    }

    const TO_THE_END_SAID: &str = "Go to Gmail and reply to every unread email, keep going until it's done";

    #[test]
    fn a_held_rest_is_not_drowned_in_keep_going() {
        for reply in ["", "Finished: Gmail is open."] {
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
        assert!(!route::head_to_agent(&inner, "Go to Gmail", &prompts::head_start("Go to Gmail"), 12345));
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
        let inner = Arc::new(Inner::new(desk.clone(), Default::default(), std::env::temp_dir()));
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
        let inner = Arc::new(Inner::new(desk.clone(), Default::default(), std::env::temp_dir()));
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
}
