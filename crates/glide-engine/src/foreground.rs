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
        system_prompt: prompts::FOREGROUND.into(),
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

fn apply(inner: &Inner, ev: AgentEvent) {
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
            let now = inner.now_ms();
            inner.update(|s| {
                s.narration.clear();
                if s.reply_due && quiet::worth_showing(&t, true) {
                    s.reply_due = false;
                    s.stage.say(&t, true, now);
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
        AgentEvent::TurnEnd { ok, interrupted, text, .. } => inner.update(|s| {
            s.narration.clear();
            s.reply_due = false;
            let asked = std::mem::take(&mut s.asked);
            if let Some(reply) = s.last_reply.take().filter(|r| ok && !interrupted && quiet::worth_showing(r, asked)) {
                let now = inner.now_ms();
                s.stage.say(&reply, true, now);
            }
            s.stage.driving = false;
            s.stage.target = None;
            if !ok && !interrupted && !text.is_empty() {
                s.feed.push(FeedKind::Error, text);
            }
            if !s.is_paused() && !matches!(s.phase, Phase::Offline { .. }) {
                s.phase = Phase::Idle;
            }
        }),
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
    #[test]
    fn spots_sign_in_errors() {
        assert!(super::is_sign_in_problem("Not logged in · Please run /login"));
        assert!(!super::is_sign_in_problem("Rate limited"));
    }
}
