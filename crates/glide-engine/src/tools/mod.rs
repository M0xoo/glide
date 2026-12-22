//! Glide's MCP tools: the agent's hands, voice and notebook.

mod action_stream;
pub(crate) mod desk;
mod early;
mod eyes;
mod guard;
mod look;
mod parse;
mod plan;
mod schema;
pub(crate) mod talk;
mod watch;
pub(crate) use watch::stop as stop_watch;

pub use desk::{open_app_now, open_app_talking, picture_of, press_keys, screen_now};
pub(crate) use desk::scroll_at;
pub use look::{clear as clear_looks, start as look_for_expert, take as seen_for_expert, Looks, Seen};
pub use early::{clear as clear_early, more as early_more, start as early_start, Early};

use crate::inner::Inner;
use glide_mcp::{ToolDef, ToolHandler, ToolOutput};
use serde_json::Value;
use std::sync::Arc;

/// Tools that only look or take notes: a turn of these alone has shown the user nothing.
const QUIET: [&str; 4] = ["observe", "screenshot", "plan", "remember"];

/// Tools that change nothing and tell the user nothing.
const LOOKS: &[&str] = &["observe", "screenshot", "watch_frames"];

/// Tools that put a question to the user.
const ASKS: &[&str] = &["ask_user", "ask_user_to_point"];

pub struct Tools {
    inner: Arc<Inner>,
}

impl Tools {
    pub fn new(inner: Arc<Inner>) -> Self {
        Self { inner }
    }
}

impl ToolHandler for Tools {
    fn tools(&self) -> Vec<ToolDef> {
        let mut tools = schema::all();
        if self.inner.expert().is_none() {
            tools.retain(|t| t.name != "ask_expert");
        }
        tools
    }

    fn call(&self, name: &str, args: &Value) -> ToolOutput {
        let inner = &self.inner;
        // Thinking ahead of the end of what the user says: only looking goes on before it.
        if !LOOKS.contains(&name) {
            // A question would stand in the way of all they say next, which may well answer it.
            if ASKS.contains(&name) && crate::headstart::not_yet(inner) {
                return ToolOutput::error(crate::prompts::ASK_LATER);
            }
            if let Err(why) = crate::headstart::hold(inner) {
                return ToolOutput::error(why);
            }
        }
        let started = std::time::Instant::now();
        let out = match name {
            "observe" => desk::observe(inner, args),
            "screenshot" => desk::screenshot(inner),
            "act" => {
                let out = desk::act(inner, args);
                look::acted(inner);
                out
            }
            "plan" => plan::plan(inner, args),
            "switch_task" => plan::switch_task(inner, args),
            "finish_task" => plan::finish_task(inner, args),
            "annotate" => talk::annotate(inner, args),
            "tell_user" => talk::tell_user(inner, args),
            "confirm" => talk::confirm(inner, args),
            "ask_user" => talk::ask_user(inner, args),
            "ask_user_to_point" => talk::ask_user_to_point(inner, args),
            "spawn_background" => talk::spawn_background(inner, args),
            "ask_expert" => talk::ask_expert(inner, args),
            "remember" => talk::remember(inner, args),
            "watch" => watch::watch(inner, args),
            "watch_frames" => watch::frames(inner, args),
            other => ToolOutput::error(format!("unknown tool {other}")),
        };
        if let Some(t) = &inner.trace {
            t.tool(name, args, started.elapsed().as_millis() as u64, out.is_error, out.first_text());
        }
        // Anything but looking acts or speaks for itself: the turn's closing words aren't its answer.
        if !QUIET.contains(&name) {
            inner.update(|s| s.quiet_turn = false);
        }
        // Done with what it was on, it says: what waits behind it can start. Anything less, and an
        // app would come up over a folder half made.
        if name == "act" && !out.is_error && args["last"].as_bool() == Some(true) {
            crate::headstart::open_next(inner);
        } else {
            crate::headstart::recheck(inner);
        }
        // Whatever the user said, and finished background work, rides along with any result. Not
        // once the user stopped it: that result goes to a turn cut off, and the notes with it.
        let out = match inner.update(|s| if s.is_halted() { None } else { s.take_notices() }) {
            Some(notices) => out.prepend_text(notices),
            None => out,
        };
        // What the model sees with this result is what its next actions are planned on.
        *inner.seen_front.lock().unwrap_or_else(|p| p.into_inner()) = inner.desktop.front();
        out
    }
}
