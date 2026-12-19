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
        // Quiet stage (see glide_core::quiet): no narration on screen. A message is shown only
        // when it answers the user mid-task, or as the turn's result, and only if it says
        // something the screen doesn't.
        AgentEvent::TextDelta(t) => inner.update(|s| s.narration.push_str(&t)),
        AgentEvent::Text(t) => {
            inner.update(|s| {
                s.narration.clear();
                if s.reply_due && quiet::worth_showing(&t, true) {
                    s.reply_due = false;
                    s.show_reply(&t);
                } else {
                    s.last_reply = Some(t.clone());
                }
                s.feed.push(FeedKind::Agent, t);
            });
        }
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

fn turn_end(inner: &Inner, ok: bool, interrupted: bool, text: String) {
    inner.update(|s| {
        s.narration.clear();
        s.reply_due = false;
        // Words the user said mid-task that arrived as the turn ended are what the agent's
        // next turn starts from: whatever it plans then has heard them.
        s.gate.reset();
        s.to_the_end = None;
        let asked = std::mem::take(&mut s.asked);
        // "Finished: game over, best tile 256" (after "keep going") is how it ended: an answer.
        let reply = s.last_reply.take().map(|r| match r.trim_start().strip_prefix("Finished:") {
            Some(rest) => (capitalized(rest.trim_start()), true),
            None => (r, false),
        });
        if let Some((reply, _)) = reply.filter(|(r, finished)| ok && !interrupted && (*finished || quiet::worth_showing(r, asked))) {
            s.show_reply(&reply);
        }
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
    });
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

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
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

    struct NoScreen;

    impl glide_desktop::Desktop for NoScreen {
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
    fn spots_sign_in_errors() {
        assert!(super::is_sign_in_problem("Not logged in · Please run /login"));
        assert!(!super::is_sign_in_problem("Rate limited"));
    }
}
