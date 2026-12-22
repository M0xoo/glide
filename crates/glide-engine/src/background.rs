//! Work done off screen while the agent goes on: research (`spawn_background`, web only) and
//! hard questions put to a stronger model (`ask_expert`). Each is a session of its own. What
//! comes of it goes to the foreground agent with its next tool result, or as a message if it
//! is idle.

use crate::inner::Inner;
use crate::prompts;
use glide_core::{BgStatus, BgTask, FeedKind, Phase, Thinking};
use crate::state::State;
use glide_provider::{AgentEvent, Session, SessionSpec, ToolProfile};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The longest an expert may think: past it the agent is told to go on without.
const EXPERT_MAX: Duration = Duration::from_secs(240);
/// Experts at work at once, at most.
const EXPERTS_MAX: usize = 3;
/// How often a wait for a session looks up (stopped? too long? Glide quitting?).
const TICK: Duration = Duration::from_millis(100);

pub fn spawn(inner: &Arc<Inner>, title: &str, instructions: &str) -> Result<u64, String> {
    let (provider, model, effort) = inner.choice();
    let spec = SessionSpec {
        system_prompt: format!("{}{}", prompts::BACKGROUND, crate::profile::for_prompt(&inner.support_dir)),
        model,
        effort,
        profile: ToolProfile::WebOnly,
        hard: false,
        mcp: None,
        cwd: inner.support_dir.join("background"),
    };
    let (session, events) = provider.start(spec)?;
    session.send(instructions);
    let id = inner.update(|s| {
        let id = s.next_id();
        s.background.push(BgTask { id, title: title.into(), status: BgStatus::Running, result: None, delivered: false });
        s.feed.push(FeedKind::Notice, format!("Started in the background: {title}"));
        id
    });
    let inner = inner.clone();
    let title = title.to_string();
    std::thread::Builder::new()
        .name("glide-background".into())
        .spawn(move || {
            let (ok, result) = match outcome(&events, || inner.is_closed().then(String::new)) {
                Ok(text) => (true, text),
                Err(e) => (false, e),
            };
            session.kill();
            if !inner.is_closed() {
                finish(&inner, id, &title, ok, result);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

/// What a one-question session answers, or why it didn't. `give_up` is asked all along.
fn outcome(events: &Receiver<AgentEvent>, give_up: impl Fn() -> Option<String>) -> Result<String, String> {
    let mut last_text = String::new();
    loop {
        if let Some(why) = give_up() {
            return Err(why);
        }
        match events.recv_timeout(TICK) {
            Ok(AgentEvent::Text(t)) => last_text = t,
            Ok(AgentEvent::TurnEnd { ok, text, .. }) => {
                let text = if text.is_empty() { last_text } else { text };
                return if ok { Ok(text) } else { Err(text) };
            }
            Ok(AgentEvent::Error(e)) => return Err(e),
            Ok(AgentEvent::Exited(_)) | Err(RecvTimeoutError::Disconnected) => return Err("The background session stopped.".into()),
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// A question a stronger model is working on. Being in [`State::experts`] is what makes it go
/// on: whoever takes it out (an answer, a stop, a model change) ends it, and only they say what
/// the agent hears, so an answer can't slip past a stop.
pub struct Expert {
    pub view: Thinking,
    /// Its session, once there is one.
    session: Option<Arc<dyn Session>>,
}

#[cfg(test)]
impl Expert {
    pub fn of(view: Thinking) -> Self {
        Self { view, session: None }
    }
}

/// Put a hard question to a stronger model, with the screen as it is now. Returns at once with
/// the model's name; the answer comes to the agent when it's there.
pub fn ask_expert(inner: &Arc<Inner>, question: &str, context: Option<&str>) -> Result<String, String> {
    let Some((provider, model, effort)) = inner.expert() else {
        return Err("There's no stronger model to ask here: work it out yourself.".into());
    };
    let label = provider.models().into_iter().find(|m| m.id == model).map_or_else(|| model.clone(), |m| m.label);
    let started_ms = inner.now_ms();
    // Listed before its session starts, so a stop in between is one it hears.
    let (id, requests) = inner.update(|s| {
        if s.experts.iter().any(|e| e.view.question == question) {
            return Err(format!("{label} is already on that: its answer will reach you."));
        }
        if s.experts.len() >= EXPERTS_MAX {
            return Err(format!("{EXPERTS_MAX} questions are out already: wait for an answer (end your turn), or work this out yourself."));
        }
        let id = s.next_id();
        s.background.push(BgTask { id, title: question.into(), status: BgStatus::Running, result: None, delivered: false });
        s.experts.push(Expert { view: Thinking { id, model: label.clone(), question: question.into(), started_ms, elapsed_s: 0 }, session: None });
        s.feed.push(FeedKind::Notice, format!("Asked {label}: {question}"));
        Ok((id, s.requests.clone()))
    })?;
    let crate::tools::Seen { words, picture } = crate::tools::seen_for_expert(inner);
    let started = provider.start(SessionSpec {
        system_prompt: format!("{}{}", prompts::EXPERT, crate::profile::for_prompt(&inner.support_dir)),
        model,
        effort,
        profile: ToolProfile::WebOnly,
        hard: true,
        mcp: None,
        cwd: inner.support_dir.join("background"),
    });
    let (session, events) = match started {
        Ok((session, events)) => (Arc::<dyn Session>::from(session), events),
        Err(e) => {
            take(inner, id, Err(&e));
            return Err(format!("Couldn't ask {label}: {e}. Work it out yourself."));
        }
    };
    let going = inner.update(|s| {
        let e = s.experts.iter_mut().find(|e| e.view.id == id);
        e.map(|e| e.session = Some(session.clone())).is_some()
    });
    if !going {
        session.kill();
        return Err("The user stopped it.".into());
    }
    let message = prompts::expert_question(question, context, &requests, words.as_deref());
    match picture {
        Some(jpeg) => session.send_with_image(&message, &jpeg),
        None => session.send(&message),
    }
    let (thread_inner, question, name) = (inner.clone(), question.to_string(), label.clone());
    let spawned = std::thread::Builder::new().name("glide-expert".into()).spawn(move || {
        let inner = thread_inner;
        let since = Instant::now();
        let answer = outcome(&events, || {
            if inner.is_closed() || !inner.read(|s| s.experts.iter().any(|e| e.view.id == id)) {
                return Some("It was stopped.".into());
            }
            (since.elapsed() > EXPERT_MAX).then(|| "It took too long.".into())
        });
        session.kill();
        if let Some(t) = &inner.trace {
            let (Ok(text) | Err(text)) = &answer;
            t.tool("expert_answer", &serde_json::json!({ "question": question, "model": name }), since.elapsed().as_millis() as u64, answer.is_err(), text);
        }
        answered(&inner, id, answer);
    });
    if let Err(e) = spawned {
        if let Some(session) = take(inner, id, Err("It couldn't start.")).and_then(|e| e.session) {
            session.kill();
        }
        return Err(format!("Couldn't ask {label}: {e}. Work it out yourself."));
    }
    Ok(label)
}

/// Take an expert off the list, if it's still there.
fn take(inner: &Inner, id: u64, result: Result<&str, &str>) -> Option<Expert> {
    inner.update(|s| take_in(s, id, result))
}

fn take_in(s: &mut State, id: u64, result: Result<&str, &str>) -> Option<Expert> {
    let i = s.experts.iter().position(|e| e.view.id == id)?;
    let (Ok(text) | Err(text)) = result;
    close(s, id, result.is_ok(), text);
    Some(s.experts.remove(i))
}

/// An expert is done (or failed): the agent hears, unless the question was dropped meanwhile.
fn answered(inner: &Arc<Inner>, id: u64, answer: Result<String, String>) {
    let told = inner.update(|s| {
        let Some(Expert { view, .. }) = take_in(s, id, answer.as_deref().map_err(String::as_str)) else { return false };
        let (feed, note) = match &answer {
            Ok(text) => (format!("{} answered: {}", view.model, view.question), prompts::expert_answer(&view.question, text)),
            Err(why) => (format!("No answer from {}: {why}", view.model), prompts::expert_failed(&view.question, why)),
        };
        s.feed.push(FeedKind::Notice, feed);
        s.inbox.push(note);
        true
    });
    if told {
        deliver_waiting(inner);
    }
}

/// Stop one expert (× on its chip). An agent at work goes on without it; an idle one was only
/// waiting for it, so that's the end of the task.
pub(crate) fn stop_expert(inner: &Inner, id: u64) {
    let gone = inner.update(|s| {
        let e = take_in(s, id, Err("Stopped."))?;
        let note = if s.phase.is_busy() { prompts::expert_failed(&e.view.question, "The user stopped it.") } else { prompts::expert_stopped(&e.view.question) };
        s.inbox.push(note);
        if !s.phase.is_busy() && s.experts.is_empty() {
            s.to_the_end = None; // "Finish it" was for the task that waited on this.
        }
        Some(e)
    });
    kill(gone);
}

/// The user stopped everything: the experts too, and their end wakes nobody.
pub(crate) fn stop_experts(inner: &Inner) {
    let gone = inner.update(|s| {
        let gone = std::mem::take(&mut s.experts);
        for e in &gone {
            close(s, e.view.id, false, "Stopped.");
            s.inbox.push(prompts::expert_stopped(&e.view.question));
        }
        if !gone.is_empty() && !s.phase.is_busy() {
            s.to_the_end = None;
        }
        gone
    });
    kill(gone);
}

/// The agent that asked is gone: nobody to tell, and the next one mustn't get its answers.
pub(crate) fn drop_experts(inner: &Inner) {
    let gone = inner.update(|s| {
        let gone = std::mem::take(&mut s.experts);
        for e in &gone {
            close(s, e.view.id, false, "Stopped.");
        }
        s.inbox.retain(|n| !n.starts_with(prompts::EXPERT_NOTICE));
        if !gone.is_empty() {
            s.to_the_end = None;
        }
        gone
    });
    kill(gone);
}

fn kill(gone: impl IntoIterator<Item = Expert>) {
    for session in gone.into_iter().filter_map(|e| e.session) {
        session.kill();
    }
}

fn close(s: &mut State, id: u64, ok: bool, result: &str) {
    if let Some(t) = s.background.iter_mut().find(|t| t.id == id) {
        t.status = if ok { BgStatus::Done } else { BgStatus::Failed };
        t.result = Some(result.to_string());
        t.delivered = true;
    }
}

/// Notes about background work left for an idle agent start its next turn. (A busy one gets
/// them with its next tool result; a paused one when the user goes on.)
pub(crate) fn deliver_waiting(inner: &Arc<Inner>) {
    let Some(session) = inner.session() else { return };
    let notes = inner.update(|s| {
        let waiting = s.inbox.iter().any(|n| n.starts_with(prompts::BACKGROUND_NOTICE));
        if s.phase != Phase::Idle || !waiting {
            return None;
        }
        s.phase = Phase::Thinking;
        Some(std::mem::take(&mut s.inbox))
    });
    let Some(mut notes) = notes else { return };
    let inner_ = inner.clone();
    inner.queue_send(move || {
        let inner = inner_;
        let is_answer = |n: &String| n.starts_with(prompts::EXPERT_NOTICE);
        // An answer to act on goes with the screen, so the agent needn't look first. Reading it
        // takes a moment, in which the user may have stopped Glide (the notes wait for them to
        // go on) or the agent was replaced (the answers aren't for the next one; the rest is).
        let seen = notes.iter().any(is_answer).then(|| crate::route::screen_now_for(&inner)).flatten();
        let now = crate::route::current_session(&inner, session.clone());
        if !Arc::ptr_eq(&now, &session) {
            notes.retain(|n| !is_answer(n));
        }
        if notes.is_empty() {
            return;
        }
        let held = inner.update(|s| {
            let paused = s.is_paused();
            if paused {
                s.inbox.splice(0..0, notes.iter().cloned());
            }
            paused
        });
        if !held {
            let message = notes.join("\n");
            now.send(&seen.map_or_else(|| message.clone(), |screen| prompts::request_seen(&message, &screen)));
        }
    });
}

pub(crate) fn finish(inner: &Arc<Inner>, id: u64, title: &str, ok: bool, result: String) {
    let send_now = inner.update(|s| {
        close(s, id, ok, &result);
        s.feed.push(FeedKind::Notice, format!("Background task finished: {title}"));
        if s.phase == Phase::Idle {
            s.phase = Phase::Thinking;
            true
        } else {
            s.inbox.push(prompts::background_notice(title, &result));
            false
        }
    });
    if send_now {
        match inner.session() {
            Some(fg) => {
                let message = prompts::background_done(title, &result);
                let sender = inner.clone();
                inner.queue_send(move || crate::route::current_session(&sender, fg).send(&message));
            }
            None => inner.update(|s| s.phase = Phase::Idle),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{NoScreen, Recorded};
    use glide_mcp::ToolHandler;
    use std::sync::mpsc::channel;

    /// An engine with a live agent and Opus on "Which route?" (id 7).
    fn waiting(phase: Phase) -> (Arc<Inner>, Arc<Recorded>) {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), crate::testing::own_dir()));
        let session = Arc::new(Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| {
            s.phase = phase;
            s.background.push(BgTask { id: 7, title: "Which route?".into(), status: BgStatus::Running, result: None, delivered: false });
            let view = Thinking { id: 7, model: "Opus".into(), question: "Which route?".into(), started_ms: 0, elapsed_s: 0 };
            s.experts.push(Expert { view, session: None });
        });
        (inner, session)
    }

    fn sent(inner: &Arc<Inner>, session: &Recorded) -> Vec<String> {
        let (tx, rx) = channel();
        inner.queue_send(move || tx.send(()).unwrap());
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        session.0.lock().unwrap().clone()
    }

    fn answer(inner: &Arc<Inner>) {
        answered(inner, 7, Ok("114".into()));
    }

    #[test]
    fn an_answer_starts_an_idle_agents_next_turn() {
        let (inner, session) = waiting(Phase::Idle);
        answer(&inner);
        let sent = sent(&inner, &session);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].contains("Which route?") && sent[0].contains("114"));
        assert_eq!(inner.read(|s| (s.phase.clone(), s.experts.len(), s.background[0].status)), (Phase::Thinking, 0, BgStatus::Done));
    }

    #[test]
    fn an_answer_mid_task_comes_with_the_next_tool_result() {
        let (inner, session) = waiting(Phase::Acting);
        answer(&inner);
        assert!(sent(&inner, &session).is_empty(), "the turn goes on undisturbed");
        let out = crate::tools::Tools::new(inner.clone()).call("observe", &serde_json::json!({}));
        assert!(out.first_text().contains("114"), "{}", out.first_text());
    }

    #[test]
    fn an_answer_for_a_paused_agent_waits_and_comes_when_the_user_goes_on() {
        let (inner, session) = waiting(Phase::Acting);
        answer(&inner);
        // The user takes over while a tool runs: its result goes to a turn that was cut off, so
        // the answer mustn't go with it.
        crate::engine::pause(&inner, true);
        let _ = crate::tools::Tools::new(inner.clone()).call("observe", &serde_json::json!({}));
        assert!(sent(&inner, &session).is_empty());
        crate::route::resume(&inner);
        let sent = sent(&inner, &session);
        assert!(sent.len() == 1 && sent[0].contains("114") && sent[0].contains("[Resume]"), "{sent:?}");
        assert!(inner.read(|s| s.inbox.is_empty()));
    }

    #[test]
    fn taking_over_leaves_the_expert_at_it() {
        let (inner, _) = waiting(Phase::Acting);
        crate::engine::pause(&inner, true);
        assert_eq!(inner.read(|s| s.experts.len()), 1);
    }

    #[test]
    fn every_way_to_stop_stops_the_expert_and_starts_nothing() {
        type Stop = fn(&Arc<Inner>);
        let ways: [(&str, Stop); 4] = [
            ("said", |i| crate::route::submit(i, "stop")),
            ("esc esc", |i| crate::takeover::on_signal(i, glide_desktop::UserSignal::EscapeTwice)),
            ("stop button", |i| crate::engine::pause(i, false)),
            ("the chip", |i| stop_expert(i, 7)),
        ];
        for (how, stop) in ways {
            let (inner, session) = waiting(Phase::Idle);
            stop(&inner);
            // An answer that was on its way as the user stopped it.
            answer(&inner);
            // Nor later, when something else (an app opened at once) looks for waiting notes.
            deliver_waiting(&inner);
            assert!(sent(&inner, &session).is_empty(), "{how}");
            assert_eq!(inner.read(|s| (s.phase.clone(), s.experts.len(), s.background[0].status)), (Phase::Idle, 0, BgStatus::Failed), "{how}");
        }
    }

    #[test]
    fn stopping_the_wait_ends_finish_it() {
        type Stop = fn(&Arc<Inner>);
        let ways: [Stop; 3] = [|i| crate::engine::pause(i, false), |i| stop_expert(i, 7), |i| drop_experts(i)];
        for stop in ways {
            let (inner, _) = waiting(Phase::Idle);
            inner.update(|s| s.to_the_end = Some(5));
            stop(&inner);
            assert_eq!(inner.read(|s| s.to_the_end), None);
        }
    }

    #[test]
    fn stopped_as_the_answer_goes_out_it_waits_for_the_user() {
        let (inner, session) = waiting(Phase::Idle);
        // The outbox is busy, so the answer is still in it when the user presses Stop.
        let (go, gate) = channel::<()>();
        inner.queue_send(move || { let _ = gate.recv_timeout(Duration::from_secs(5)); });
        answer(&inner);
        crate::engine::pause(&inner, false);
        go.send(()).unwrap();
        assert!(sent(&inner, &session).is_empty());
        assert!(inner.read(|s| s.is_paused() && s.inbox.iter().any(|n| n.contains("114"))));
    }

    #[test]
    fn a_held_answer_behind_a_note_still_goes_with_its_agent() {
        let (inner, session) = waiting(Phase::Idle);
        let (go, gate) = channel::<()>();
        inner.queue_send(move || { let _ = gate.recv_timeout(Duration::from_secs(5)); });
        inner.update(|s| s.inbox.push("[Meanwhile] Glide opened Chrome.".into()));
        answer(&inner);
        crate::engine::pause(&inner, false);
        go.send(()).unwrap();
        assert!(sent(&inner, &session).is_empty());
        drop_experts(&inner);
        assert_eq!(inner.read(|s| s.inbox.clone()), ["[Meanwhile] Glide opened Chrome."]);
    }

    #[test]
    fn a_busy_agent_goes_on_without_a_stopped_expert() {
        let (inner, _) = waiting(Phase::Acting);
        stop_expert(&inner, 7);
        assert!(inner.update(|s| s.take_notices()).unwrap().contains("work it out yourself"));
        assert_eq!(inner.read(|s| s.phase.clone()), Phase::Acting);
    }

    #[test]
    fn the_next_agent_never_hears_the_last_ones_answer() {
        // It came before the old agent went, or comes after; a note about something else stays.
        for before in [true, false] {
            let (inner, session) = waiting(Phase::Acting);
            inner.update(|s| s.inbox.push(prompts::opened_for_user("open chrome", "Google Chrome")));
            if before {
                answer(&inner);
            }
            drop_experts(&inner);
            answer(&inner);
            assert!(sent(&inner, &session).is_empty());
            assert!(inner.read(|s| s.inbox.len() == 1 && s.experts.is_empty()));
        }
    }

    #[test]
    fn the_same_question_isnt_asked_twice() {
        let (inner, _) = waiting(Phase::Thinking);
        assert!(ask_expert(&inner, "Which route?", None).unwrap_err().contains("already on that"));
    }

    #[test]
    fn a_session_that_dies_hangs_or_fails_ends_the_wait() {
        let (tx, rx) = channel();
        tx.send(AgentEvent::Exited(Some(1))).unwrap();
        assert!(outcome(&rx, || None).is_err());
        let (tx, rx) = channel();
        tx.send(AgentEvent::Error("rate limited".into())).unwrap();
        assert_eq!(outcome(&rx, || None), Err("rate limited".into()));
        let (_tx, rx) = channel();
        let since = Instant::now();
        assert_eq!(outcome(&rx, || (since.elapsed() > Duration::from_millis(150)).then(|| "too long".into())), Err("too long".into()));
    }
}
