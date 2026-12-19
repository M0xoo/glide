//! Background tasks: separate web-only sessions that never touch the screen. Results go to
//! the foreground agent with its next tool result, or as a message if it is idle.

use crate::inner::Inner;
use crate::prompts;
use glide_core::{BgStatus, BgTask, FeedKind, Phase};
use glide_provider::{AgentEvent, SessionSpec, ToolProfile};
use std::sync::Arc;

pub fn spawn(inner: &Arc<Inner>, title: &str, instructions: &str) -> Result<u64, String> {
    let settings = inner.settings();
    let spec = SessionSpec {
        system_prompt: format!("{}{}", prompts::BACKGROUND, crate::profile::for_prompt(&inner.support_dir)),
        model: settings.model,
        effort: settings.effort,
        profile: ToolProfile::WebOnly,
        mcp: None,
        cwd: inner.support_dir.join("background"),
    };
    let (session, events) = inner.provider().start(spec)?;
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
            let mut last_text = String::new();
            let (ok, result) = loop {
                match events.recv() {
                    Ok(AgentEvent::Text(t)) => last_text = t,
                    Ok(AgentEvent::TurnEnd { ok, text, .. }) => break (ok, if text.is_empty() { last_text } else { text }),
                    Ok(AgentEvent::Error(e)) => break (false, e),
                    Ok(AgentEvent::Exited(_)) | Err(_) => break (false, "The background session stopped.".into()),
                    Ok(_) => {}
                }
            };
            session.kill();
            finish(&inner, id, &title, ok, result);
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

fn finish(inner: &Arc<Inner>, id: u64, title: &str, ok: bool, result: String) {
    let send_now = inner.update(|s| {
        if let Some(t) = s.background.iter_mut().find(|t| t.id == id) {
            t.status = if ok { BgStatus::Done } else { BgStatus::Failed };
            t.result = Some(result.clone());
            t.delivered = true;
        }
        s.feed.push(FeedKind::Notice, format!("Background task finished: {title}"));
        if s.phase == Phase::Idle {
            s.phase = Phase::Thinking;
            // The user asked for this earlier: the agent's summary is an answer worth showing.
            s.asked = true;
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
