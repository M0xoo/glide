//! The small LLM between the user's voice and the agent: shown what has been said so far, it
//! decides whether the first action in it can start now, before the user has finished.
//!
//! It is the agent provider's fastest model (Haiku with Claude), in a session of its own kept
//! warm: starting one takes seconds, a question to a warm one about half a second. Questions
//! come with every partial transcript. Three sessions take them, so a new one never waits behind
//! the answer to an older one; only the newest waits (the words before it have moved on). The
//! answer goes to [`crate::headstart`], which acts on it.

use crate::inner::Inner;
use glide_provider::{AgentEvent, Session, SessionSpec, ToolProfile};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// What it's told, once a session.
pub const PROMPT: &str = include_str!("judge.txt");

/// Questions before a session starts over, so its context stays small and its answers quick.
const QUESTIONS_PER_SESSION: u32 = 30;
/// The longest one answer may take: by then the words have moved on.
const ANSWER_MAX: Duration = Duration::from_secs(4);
/// The first answer of a session, which reads its instructions in (and may wait for its start).
const PRIME_MAX: Duration = Duration::from_secs(20);
/// After a session failed to start, the next try waits this long: not a new process per question.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// Its answer: the first action's words, and whether it only goes somewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    pub said: String,
    pub go: bool,
    /// For a thing to do: the verb of the next action, whose start says this one is over.
    pub next: Option<String>,
}

impl Start {
    /// A move, or a thing to do with the next one begun after it in `asked`, as it says: asked to
    /// name it, the model no longer takes "…called Trips in" for the start of something else.
    fn follows(&self, asked: &str) -> bool {
        let Some(rest) = crate::headstart::after(asked, &self.said).filter(|_| !self.go) else { return self.go };
        self.next.as_deref().is_some_and(|next| !next.trim().is_empty() && !crate::headstart::same_words(next, "and") && crate::headstart::after(&rest, next).is_some())
    }
}

/// The question: what was said so far (`text`), and whether the user has gone `quiet` after it;
/// which turn it's about, and its place among the questions asked (an answer to an older one,
/// coming late, is passed over).
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub text: String,
    pub quiet: bool,
    pub turn: u64,
    pub seq: u64,
    /// The head start its words come after (0: none): once another part has started, an answer
    /// about the ones before is no use.
    pub base: u64,
}

/// Sessions kept warm: a question never waits behind the answer to an older one. The words change
/// about four times a second and an answer takes 0.5–1 s, so two were often both busy.
const SESSIONS: usize = 3;

/// What the sessions are asked next.
#[derive(Default)]
struct Queue {
    /// The newest question (older ones are about words that have moved on).
    ask: Option<Ask>,
    /// Asked to warm up this many times: each session does, once per time.
    warm: u64,
    started: bool,
}

/// Tests: what the model would answer.
#[cfg(test)]
pub type Fake = Box<dyn Fn(&Ask) -> Option<Start> + Send>;

#[derive(Default)]
pub struct Judge {
    queue: Mutex<Queue>,
    ready: Condvar,
    /// Tests: answers without a model.
    #[cfg(test)]
    pub fake: Mutex<Option<Fake>>,
}

/// Start its sessions now, so the first question doesn't wait for one.
pub fn warm(inner: &Arc<Inner>) {
    queue(inner, |q| q.warm += 1);
    inner.judge.ready.notify_all();
}

/// Ask about `ask`; the answer comes to [`crate::headstart::decided`].
pub fn ask(inner: &Arc<Inner>, ask: Ask) {
    #[cfg(test)]
    {
        let fake = inner.judge.fake.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(f) = fake.as_ref() {
            let answer = f(&ask);
            drop(fake);
            return crate::headstart::decided(inner, &ask, answer, 0);
        }
    }
    queue(inner, |q| q.ask = Some(ask));
    inner.judge.ready.notify_one();
}

/// The turn is over: a question about it still waiting is dropped.
pub fn forget(inner: &Inner) {
    inner.judge.queue.lock().unwrap_or_else(|p| p.into_inner()).ask = None;
}

/// Whether the provider has a model of its own for the judge: one that runs on this Mac is the
/// agent's own, and questions a few times a second would slow the agent down.
pub fn available(inner: &Inner) -> bool {
    inner.provider().id() != "ollama"
}

fn queue(inner: &Arc<Inner>, f: impl FnOnce(&mut Queue)) {
    let mut q = inner.judge.queue.lock().unwrap_or_else(|p| p.into_inner());
    f(&mut q);
    if !std::mem::replace(&mut q.started, true) {
        for i in 0..SESSIONS {
            let weak = Arc::downgrade(inner);
            let _ = std::thread::Builder::new().name(format!("glide-judge-{i}")).spawn(move || run(&weak));
        }
    }
}

struct Open {
    session: Box<dyn Session>,
    events: Receiver<AgentEvent>,
    /// The provider and model it runs on: another, after a change in settings, starts over.
    on: (String, String),
    asked: u32,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.session.kill();
    }
}

enum Job {
    Warm,
    Ask(Ask),
}

/// One session's loop: the newest question, else a warm-up asked for.
fn run(inner: &Weak<Inner>) {
    let mut open: Option<Open> = None;
    let mut warmed = 0;
    let mut failed: Option<Instant> = None;
    loop {
        let Some(inner) = inner.upgrade() else { return };
        if inner.is_closed() {
            return;
        }
        let job = {
            let q = inner.judge.queue.lock().unwrap_or_else(|p| p.into_inner());
            let (mut q, _) = inner.judge.ready.wait_timeout_while(q, Duration::from_millis(500), |q| q.ask.is_none() && q.warm == warmed).unwrap_or_else(|p| p.into_inner());
            match q.ask.take() {
                Some(a) => Some(Job::Ask(a)),
                None if q.warm != warmed => {
                    warmed = q.warm;
                    Some(Job::Warm)
                }
                None => None,
            }
        };
        // Its provider has no model of its own for this now (switched to one on this Mac): the
        // sessions close within one wait, asked or not.
        if !available(&inner) {
            open = None;
            continue;
        }
        let Some(job) = job else { continue };
        if open.is_none() && failed.is_some_and(|f| f.elapsed() < RETRY_AFTER) {
            continue;
        }
        if let Err(e) = ensure(&inner, &mut open) {
            failed = Some(Instant::now());
            if let Some(t) = &inner.trace {
                t.error(&format!("judge: {e}"));
            }
            continue;
        }
        failed = None;
        let Job::Ask(ask) = job else { continue };
        // Something already started this turn (or the turn is over): no need to ask.
        if !crate::headstart::open_to_start(&inner) {
            continue;
        }
        let started = Instant::now();
        let answer = question(open.as_mut().expect("ensured"), &ask, ANSWER_MAX);
        let ms = started.elapsed().as_millis() as u64;
        match answer {
            Ok(text) => {
                if let Some(t) = &inner.trace {
                    t.voice("judge", Some(&format!("{} → {}", ask.text, text.trim())), Some(ms));
                }
                let start = parse(&text).filter(|a| a.follows(&ask.text));
                let a_do = start.is_none() && begins_with_a_do(&text);
                crate::headstart::decided(&inner, &ask, start, ms);
                crate::headstart::waits(&inner, &ask, a_do);
            }
            // A failed answer ends the session: its late events would read as the next answer.
            Err(e) => {
                if let Some(t) = &inner.trace {
                    t.error(&format!("judge: {e}"));
                }
                open = None;
            }
        }
    }
}

/// A warm session on the provider's fastest model.
fn ensure(inner: &Inner, open: &mut Option<Open>) -> Result<(), String> {
    let provider = inner.provider();
    let model = provider.models().first().map(|m| m.id.clone()).unwrap_or_else(|| provider.default_model());
    let on = (provider.id().to_string(), model.clone());
    if open.as_ref().is_some_and(|o| o.on != on || o.asked >= QUESTIONS_PER_SESSION || !o.session.is_alive()) {
        *open = None;
    }
    if open.is_some() {
        return Ok(());
    }
    let cwd = inner.support_dir.join("work").join("judge");
    let _ = std::fs::create_dir_all(&cwd);
    let spec = SessionSpec { system_prompt: PROMPT.into(), model, effort: None, profile: ToolProfile::Bare, hard: false, mcp: None, cwd };
    let (session, events) = provider.start(spec)?;
    let mut o = Open { session, events, on, asked: 0 };
    // Its first answer is the slow one (the instructions are read in): not a real question's.
    question(&mut o, &Ask { text: "Open".into(), quiet: false, turn: 0, seq: 0, base: 0 }, PRIME_MAX)?;
    *open = Some(o);
    Ok(())
}

fn question(open: &mut Open, ask: &Ask, max: Duration) -> Result<String, String> {
    open.asked += 1;
    let q = format!("{}{}", if ask.quiet { "Heard so far, and they went quiet: " } else { "Heard so far: " }, serde_json::to_string(&ask.text).unwrap_or_default());
    open.session.send(&q);
    let asked = Instant::now();
    let mut last = String::new();
    loop {
        let left = max.checked_sub(asked.elapsed()).ok_or("no answer in time")?;
        match open.events.recv_timeout(left) {
            Ok(AgentEvent::Text(t)) => last = t,
            Ok(AgentEvent::TurnEnd { ok: true, text, .. }) => return Ok(if text.trim().is_empty() { last } else { text }),
            Ok(AgentEvent::TurnEnd { ok: false, text, .. }) => return Err(if text.is_empty() { "the question failed".into() } else { text }),
            Ok(AgentEvent::Error(e)) => return Err(e),
            Ok(AgentEvent::Exited(_)) | Err(RecvTimeoutError::Disconnected) => return Err("the session stopped".into()),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => return Err("no answer in time".into()),
        }
    }
}

/// `{"start": "Go to Gmail", "as": "go"}` or `{"start": null}`, maybe with words around it. When it
/// thinks again ("Wait, …") and answers twice, the last answer counts.
pub fn parse(text: &str) -> Option<Start> {
    let v = last_answer(text)?;
    let said = v.get("start")?.as_str()?.trim().to_string();
    let next = v.get("next").and_then(|n| n.as_str()).map(str::to_string);
    (!said.is_empty()).then(|| Start { said, go: v.get("as").and_then(|a| a.as_str()) == Some("go"), next })
}

/// Whether it says the first action is a thing to do, started or not.
fn begins_with_a_do(text: &str) -> bool {
    last_answer(text).is_some_and(|v| v.get("as").and_then(|a| a.as_str()) == Some("do"))
}

fn last_answer(text: &str) -> Option<serde_json::Value> {
    let answers = text.match_indices('{').filter_map(|(at, _)| serde_json::Deserializer::from_str(&text[at..]).into_iter::<serde_json::Value>().next()?.ok());
    answers.fold(None, |last, v| if v.get("start").is_some() { Some(v) } else { last })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_can_tell_its_session_from_the_agents() {
        assert!(PROMPT.starts_with(crate::JUDGE_PROMPT_START));
    }

    #[test]
    fn reads_its_answers() {
        assert_eq!(parse(r#"{"start": "Go to Basecamp", "as": "go"}"#), Some(Start { said: "Go to Basecamp".into(), go: true, next: None }));
        assert_eq!(parse("```json\n{\"start\": \"Search for flights\", \"as\": \"do\"}\n```"), Some(Start { said: "Search for flights".into(), go: false, next: None }));
        assert_eq!(parse(r#"{"start": null}"#), None);
        assert_eq!(parse(r#"{"start": ""}"#), None);
        assert_eq!(parse("I think so"), None);
    }

    #[test]
    fn it_says_when_what_waits_is_a_thing_to_do() {
        assert!(begins_with_a_do(r#"{"start": null, "as": "do"}"#) && parse(r#"{"start": null, "as": "do"}"#).is_none());
        assert!(!begins_with_a_do(r#"{"start": null}"#));
    }

    #[test]
    fn an_answer_it_thinks_again_about_is_still_read() {
        let once = "{\"start\": \"open Notes\", \"as\": \"go\"}\n\nWait, the {rule} says so.";
        assert_eq!(parse(once).unwrap().said, "open Notes");
        assert!(parse(&format!("{once}\n{{\"start\": null}}")).is_none());
    }

    #[test]
    fn a_thing_to_do_needs_the_next_ones_verb_in_what_was_said() {
        let start = |a: &str| parse(a).unwrap();
        let folder = r#"{"start": "Make a folder called Trips", "as": "do", "next": "open"}"#;
        assert!(start(folder).follows("Make a folder called Trips and then open"));
        assert!(!start(folder).follows("Make a folder called Trips in"));
        assert!(!start(r#"{"start": "Make a folder called Trips", "as": "do", "next": "and"}"#).follows("Make a folder called Trips and"));
        assert!(!start(r#"{"start": "Make a folder called Trips", "as": "do"}"#).follows("Make a folder called Trips in"));
        assert!(start(r#"{"start": "Open Notes", "as": "go"}"#).follows("Open Notes"));
    }
}
