//! The foreground agent session: started early (so the first request doesn't pay for a
//! cold start) and pumped into engine state.

use crate::inner::{Foreground, Inner};
use crate::prompts;
use glide_core::quiet;
use glide_core::{FeedKind, Phase, ProviderView};
use glide_provider::{AgentEvent, SessionSpec, ToolProfile};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Start the foreground session if there isn't a live one. Returns whether one is running.
pub fn ensure(inner: &Arc<Inner>) -> bool {
    if inner.session().is_some() {
        return true;
    }
    match start(inner) {
        Ok(()) => true,
        Err(reason) => {
            inner.update(|s| {
                s.feed.push(FeedKind::Error, reason.clone());
                s.phase = Phase::Offline { reason };
            });
            false
        }
    }
}

/// (Re)start the session, e.g. after the model changed.
pub fn restart(inner: &Arc<Inner>) {
    if let Some(old) = inner.foreground.lock().unwrap_or_else(|p| p.into_inner()).take() {
        old.session.kill();
    }
    ensure(inner);
}

fn start(inner: &Arc<Inner>) -> Result<(), String> {
    let provider = inner.provider();
    let settings = inner.settings();
    let health = provider.health();
    inner.update(|s| {
        s.provider = ProviderView {
            label: provider.label().into(),
            model: settings.model.clone(),
            ready: health.installed,
            detail: health.detail.clone(),
        }
    });
    if !health.installed {
        return Err(health.detail);
    }
    let spec = SessionSpec {
        // What the user told Glide before goes in the system prompt: cached with it.
        system_prompt: format!("{}{}", prompts::FOREGROUND, crate::profile::for_prompt(&inner.support_dir)),
        model: settings.model,
        effort: settings.effort,
        profile: ToolProfile::Desk,
        mcp: inner.mcp.get().cloned(),
        cwd: inner.support_dir.join("work"),
    };
    let (session, events) = provider.start(spec)?;
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    *inner.foreground.lock().unwrap_or_else(|p| p.into_inner()) = Some(Foreground { session: Arc::from(session), generation });
    inner.update(|s| {
        if matches!(s.phase, Phase::Starting | Phase::Offline { .. }) {
            s.phase = Phase::Idle;
        }
    });
    let pump_inner = inner.clone();
    std::thread::Builder::new()
        .name("glide-foreground".into())
        .spawn(move || pump(&pump_inner, &events, generation))
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn is_current(inner: &Inner, generation: u64) -> bool {
    inner.foreground.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|f| f.generation == generation)
}

fn pump(inner: &Arc<Inner>, events: &Receiver<AgentEvent>, generation: u64) {
    for ev in events {
        if !is_current(inner, generation) {
            return;
        }
        apply(inner, ev);
    }
}

fn apply(inner: &Arc<Inner>, ev: AgentEvent) {
    match ev {
        AgentEvent::Ready { model, .. } => inner.update(|s| {
            if !model.is_empty() {
                s.provider.model = model;
            }
            s.provider.ready = true;
        }),
        // The agent's text is never shown: what the user sees, it shows with `tell_user`. The last
        // of it is kept for "keep going" (has it said it's over?).
        AgentEvent::TextDelta(t) => inner.update(|s| s.narration.push_str(&t)),
        AgentEvent::Text(t) => {
            inner.update(|s| {
                s.narration.clear();
                s.last_reply = Some(t.clone());
                s.feed.push(FeedKind::Agent, t);
            });
        }
        AgentEvent::ToolInputStart { index, name, .. } => crate::tools::early_start(inner, index, &name),
        AgentEvent::ToolInputDelta { index, json } => crate::tools::early_more(inner, index, &json),
        AgentEvent::ToolUse { name, .. } => {
            if let Some(note) = builtin_tool_note(&name) {
                inner.update(|s| s.feed.push(FeedKind::Action, note));
            }
        }
        AgentEvent::TurnEnd { ok, interrupted, text, .. } => {
            if keep_going(inner, ok && !interrupted, &text) {
                return;
            }
            turn_end(inner, ok, interrupted, text);
        }
        AgentEvent::Error(e) => inner.update(|s| {
            if is_sign_in_problem(&e) {
                s.phase = Phase::Offline { reason: "Sign in to Claude Code: run `claude` in Terminal, log in, then try again.".into() };
            }
            s.feed.push(FeedKind::Error, e);
        }),
        AgentEvent::Exited(_) => {
            inner.foreground.lock().unwrap_or_else(|p| p.into_inner()).take();
            inner.update(|s| {
                if !matches!(s.phase, Phase::Offline { .. }) {
                    s.phase = Phase::Idle;
                    s.feed.push(FeedKind::Notice, "The agent session ended; it restarts with your next request.");
                }
            });
        }
    }
}

fn turn_end(inner: &Arc<Inner>, ok: bool, interrupted: bool, text: String) {
    crate::tools::clear_early(inner);
    let session = inner.session();
    let results = inner.update(|s| {
        s.narration.clear();
        s.last_reply = None;
        // Words the user said mid-task that arrived as the turn ended are what the agent's
        // next turn starts from: whatever it plans then has heard them.
        s.gate.reset();
        s.to_the_end = None;
        s.stage.driving = false;
        s.stage.target = None;
        // Answered about: the ring around what the user picked goes.
        if std::mem::take(&mut s.pick_sent) {
            s.stage.picked = None;
        }
        if !ok && !interrupted && !text.is_empty() {
            s.feed.push(FeedKind::Error, text);
        }
        if !s.is_paused() && !matches!(s.phase, Phase::Offline { .. }) {
            s.phase = Phase::Idle;
        }
        // A background task (a watch that hit at once) that finished during the turn waits in
        // the inbox for the next tool result, and there was none: it goes out now, with any
        // other notes, rather than when the user next speaks.
        let waiting = s.inbox.iter().any(|n| n.starts_with(prompts::BACKGROUND_NOTICE));
        if s.phase != Phase::Idle || !waiting || session.is_none() {
            return None;
        }
        s.phase = Phase::Thinking;
        Some(std::mem::take(&mut s.inbox).join("\n"))
    });
    if let (Some(message), Some(session)) = (results, session) {
        let sender = inner.clone();
        inner.queue_send(move || crate::route::current_session(&sender, session).send(&message));
    }
}

/// The user asked for the task to be taken to its end ("keep going", "finish it") and the
/// agent stopped early (a progress report, "shall I go on?"): send it back to work instead of
/// ending the turn. Not when it says it's over, asks for something real (a review is open),
/// or the user stopped it.
fn keep_going(inner: &Arc<Inner>, ok: bool, result: &str) -> bool {
    // Without a session nothing can be sent: decide nothing, so the turn ends normally (and
    // its reply is still shown).
    let Some(session) = inner.session() else { return false };
    let again = inner.update(|s| {
        let last = s.last_reply.clone().unwrap_or_else(|| result.to_string());
        let over = last.trim_start().starts_with("Finished") || quiet::says_over(&last);
        let Some(left) = s.to_the_end.filter(|n| *n > 0) else { return false };
        if !ok || over || s.is_paused() || s.review.is_some() || matches!(s.phase, Phase::Offline { .. }) {
            return false;
        }
        s.to_the_end = Some(left - 1);
        s.last_reply = None;
        s.narration.clear();
        s.phase = Phase::Thinking;
        true
    });
    if again {
        // In the outbox, behind anything the user said that's still going out.
        let sender = inner.clone();
        inner.queue_send(move || crate::route::current_session(&sender, session).send(prompts::KEEP_GOING));
    }
    again
}

fn builtin_tool_note(name: &str) -> Option<&'static str> {
    match name {
        "WebSearch" => Some("Searching the web"),
        "WebFetch" => Some("Reading a web page"),
        _ => None,
    }
}

fn is_sign_in_problem(e: &str) -> bool {
    let e = e.to_lowercase();
    ["not logged in", "/login", "invalid api key", "authentication", "oauth token"].iter().any(|k| e.contains(k))
}

#[cfg(test)]
mod tests {
    use crate::inner::Inner;
    use std::sync::Arc;

    use crate::testing::NoScreen;

    #[test]
    fn words_said_as_a_turn_ends_are_the_next_turns_start() {
        // Measured (agent e2e): the agent finished typing twelve months, then "actually, only
        // the first three" arrived; its fix, planned after reading that, was refused as stale.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), std::env::temp_dir()));
        inner.update(|s| s.gate.note("actually, only the first three months"));
        super::turn_end(&inner, true, false, String::new());
        assert_eq!(inner.update(|s| s.gate.check_action()), Ok(()), "the fix goes ahead");
    }

    #[test]
    fn the_agents_own_text_is_never_shown() {
        // What the user sees is up to the agent (`tell_user`): its text, however much it looks
        // like an answer, stays out of the panel.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), std::env::temp_dir()));
        super::apply(&inner, glide_provider::AgentEvent::Text("This is a release announcement from Vercel.".into()));
        super::turn_end(&inner, true, false, String::new());
        assert!(inner.read(|s| s.reply.is_none()));
    }

    #[test]
    fn the_ring_goes_once_the_agent_has_answered_about_it() {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), std::env::temp_dir()));
        let pick = glide_core::Pick::Area(glide_core::Rect::new(1.0, 2.0, 30.0, 40.0));
        inner.update(|s| s.stage.picked = Some(pick));
        super::turn_end(&inner, true, false, String::new());
        assert_eq!(inner.read(|s| s.stage.picked), Some(pick), "not sent yet: it waits for the user's question");
        inner.update(|s| s.pick_sent = true);
        super::turn_end(&inner, true, false, String::new());
        assert_eq!(inner.read(|s| s.stage.picked), None);
    }

    #[test]
    fn a_result_that_came_while_the_turn_ended_is_sent_once_it_has() {
        // A watch whose condition already held hit a second in, while the agent was still
        // writing “I'm watching…”: its result went to the inbox, which only rides along with a
        // tool result, and the turn ended without one.
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), std::env::temp_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| {
            s.phase = glide_core::Phase::Thinking;
            s.inbox.push("📬 Background task “Watching” finished: “Continue” on screen.".into());
        });
        super::turn_end(&inner, true, false, String::new());
        let (tx, rx) = std::sync::mpsc::channel();
        inner.queue_send(move || tx.send(()).unwrap());
        rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        let sent = session.0.lock().unwrap().clone();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].contains("“Continue” on screen"));
        assert!(inner.read(|s| s.inbox.is_empty()));
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Thinking, "a turn for it is on");
    }

    #[test]
    fn a_note_alone_waits_for_the_user() {
        let inner = Arc::new(Inner::new(Arc::new(NoScreen), Default::default(), std::env::temp_dir()));
        let session = Arc::new(crate::testing::Recorded::default());
        *inner.foreground.lock().unwrap() = Some(crate::inner::Foreground { session: session.clone(), generation: 1 });
        inner.update(|s| {
            s.phase = glide_core::Phase::Thinking;
            s.inbox.push(crate::prompts::pressed_for_user("down", &["down"]));
        });
        super::turn_end(&inner, true, false, String::new());
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Idle);
        assert_eq!(inner.read(|s| s.inbox.len()), 1);
        assert!(session.0.lock().unwrap().is_empty());
    }

    #[test]
    fn spots_sign_in_errors() {
        assert!(super::is_sign_in_problem("Not logged in · Please run /login"));
        assert!(!super::is_sign_in_problem("Rate limited"));
    }
}
