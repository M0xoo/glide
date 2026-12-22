//! An `act` call's actions run as the model writes them, each once its JSON object closes,
//! instead of after the whole call and its trip through MCP (Skydive's client runs a command
//! as soon as it's `ready`, while the rest is still coming).
//!
//! Only what's safe to run before the call is complete: an action runs early only while the
//! user hasn't taken over, isn't talking and hasn't just said something, never one that deletes
//! (that's asked first) or a long wait, and the first one only if the app and window in front
//! are still the ones the model last saw. Anything else stops the early run, and the `act`
//! call itself runs the rest as it always has. When the call arrives, it runs only what the
//! early run didn't, and reports the whole batch as one.
//!
//! Off with `GLIDE_EARLY_ACT=0`.

use super::action_stream::ActionStream;
use super::desk::{self, BatchReport};
use super::{guard, parse};
use crate::inner::Inner;
use crate::state::State;
use glide_core::Phase;
use glide_desktop::Action;
use serde_json::Value;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;

/// The name the agent's `act` tool has in the CLI's stream.
const ACT: &str = "mcp__glide__act";
/// A wait longer than this isn't run early: it's for something to load, and the call may well
/// come with a watch instead.
const EARLY_WAIT_MAX_MS: u64 = 1_000;

pub fn on() -> bool {
    std::env::var("GLIDE_EARLY_ACT").map_or(true, |v| v != "0")
}

/// An `act` call being written.
pub struct Early {
    index: u64,
    stream: ActionStream,
    tx: Option<Sender<Value>>,
    worker: Option<JoinHandle<Done>>,
}

/// What the early run did.
#[derive(Default)]
pub struct Done {
    /// The actions it ran (or tried: a failed one is reported, not run again).
    pub ran: Vec<Action>,
    pub report: BatchReport,
    /// Why it stopped running early, if it did (the `act` call runs the rest).
    pub held: Option<String>,
}

/// The agent started writing tool call `index`: if it's `act`, get ready to run its actions.
pub fn start(inner: &Arc<Inner>, index: u64, name: &str) {
    if name != ACT || !on() {
        return;
    }
    let (tx, rx) = channel::<Value>();
    let runner = inner.clone();
    let worker = std::thread::Builder::new().name("glide-early-act".into()).spawn(move || run(&runner, rx));
    let Ok(worker) = worker else { return };
    let old = inner.early.lock().unwrap_or_else(|p| p.into_inner()).replace(Early { index, stream: ActionStream::new(), tx: Some(tx), worker: Some(worker) });
    // A call that never came (the turn was cut short): its runner ends once it's dropped.
    drop(old.map(finish));
}

/// More of tool call `index`'s input: run each action it completes.
pub fn more(inner: &Inner, index: u64, json: &str) {
    let mut early = inner.early.lock().unwrap_or_else(|p| p.into_inner());
    let Some(e) = early.as_mut().filter(|e| e.index == index) else {
        return;
    };
    for action in e.stream.push(json) {
        if let Some(tx) = &e.tx {
            let _ = tx.send(action);
        }
    }
}

/// The `act` call arrived: what ran early, once the early run is over (nothing if none ran).
pub fn take(inner: &Inner) -> Option<Done> {
    let early = inner.early.lock().unwrap_or_else(|p| p.into_inner()).take()?;
    Some(finish(early))
}

/// The turn ended: nothing more comes for an early run still waiting.
pub fn clear(inner: &Inner) {
    drop(take(inner));
}

fn finish(mut e: Early) -> Done {
    drop(e.tx.take());
    e.worker.take().and_then(|w| w.join().ok()).unwrap_or_default()
}

fn run(inner: &Inner, rx: std::sync::mpsc::Receiver<Value>) -> Done {
    let pace = inner.settings().pace.preview_ms();
    let mut done = Done::default();
    let mut prev: Option<Action> = None;
    for v in rx {
        super::look::let_finish(inner);
        // Once it stopped, the rest is the call's to run.
        if done.held.is_some() || done.report.failed || parse::looks_at(&v).is_some() {
            continue;
        }
        let action = match parse::action(&v) {
            Ok(a) => a,
            Err(e) => {
                done.held = Some(format!("an action it couldn't read early ({e})"));
                continue;
            }
        };
        if let Some(why) = not_now(inner, &action, prev.is_none()) {
            done.held = Some(why);
            continue;
        }
        // Called off since: the panel isn't on this any more.
        let off = inner.update(|s| {
            if !s.stopping {
                s.phase = Phase::Acting;
                s.stage.driving = true;
            }
            s.stopping
        });
        if off {
            done.held = Some("its turn was called off".into());
            continue;
        }
        desk::run_one(inner, &action, done.ran.len(), prev.as_ref(), true, &State::is_halted, pace, &mut done.report);
        inner.update(|s| {
            if s.phase == Phase::Acting {
                s.phase = Phase::Thinking;
            }
        });
        done.ran.push(action.clone());
        prev = Some(action);
    }
    if let Some(t) = &inner.trace {
        if !done.ran.is_empty() || done.held.is_some() {
            t.early(done.ran.len(), done.held.as_deref());
        }
    }
    done
}

/// Why `action` must wait for the whole call (the checks `act` makes, and the screen still the
/// one the model planned on), or `None` to run it now.
fn not_now(inner: &Inner, action: &Action, first: bool) -> Option<String> {
    let now = inner.now_ms();
    let busy = inner.read(|s| {
        if s.is_halted() {
            Some("the user took over")
        } else if s.stopping {
            Some("its turn was called off")
        } else if s.gate.has_pending() {
            Some("the user said something")
        } else if crate::headstart::held(s) {
            Some("the user may not be done talking")
        } else if crate::voice::user_talking(s, now) && !crate::headstart::under_way(s) {
            Some("the user is talking")
        } else if s.review.is_some() {
            Some("a question is open")
        } else {
            None
        }
    });
    if let Some(why) = busy {
        return Some(why.into());
    }
    if guard::deletion(std::slice::from_ref(action)).is_some() {
        return Some("it deletes something (asked first)".into());
    }
    if matches!(action, Action::Wait { ms } if *ms > EARLY_WAIT_MAX_MS) {
        return Some("a long wait".into());
    }
    // Stale: the model planned on what it last saw. If the app or window in front changed
    // since (a dialog, the user switching apps), its plan may not fit any more.
    if first {
        let seen = inner.seen_front.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let front = inner.desktop.front();
        if seen.is_some() && front != seen {
            return Some(format!("the screen changed since the model last saw it ({} → {})", name(&seen), name(&front)));
        }
    }
    None
}

fn name(front: &Option<(String, Option<String>)>) -> String {
    match front {
        Some((app, Some(w))) => format!("{app} “{w}”"),
        Some((app, None)) => app.clone(),
        None => "nothing".into(),
    }
}
