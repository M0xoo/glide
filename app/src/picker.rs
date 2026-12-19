//! Pointing Glide at something on screen: ⌥⇧Space (or the panel's pick button) turns the
//! pointer into a crosshair over every display; a drag picks an area, a click picks a spot,
//! Esc or a right-click lets go. The pick goes with the user's next message, so they then just
//! ask ("what's this?", "translate it").
//!
//! The agent can ask for a pick too (`ask_user_to_point`): picking then starts by itself, its
//! question in the hint, and the pick is the answer.
//!
//! The stages do the picking: they're click-through until now, and take the mouse (and the
//! main one the keys, for Esc) only while picking.

use crate::displays::Stages;
use glide_core::Pick;
use glide_engine::Engine;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

struct Picker {
    engine: Engine,
    stages: Stages,
    /// Told when picking starts and ends, and whether something was picked (the panel lights
    /// its button, and comes up for the question after a pick).
    changed: fn(bool, bool),
}

static PICKER: OnceLock<Picker> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The agent's request to point that picking is answering (its review id; 0: none).
static ASKED: AtomicU64 = AtomicU64::new(0);
/// Glide's panel has the keyboard (the user may be typing to it).
static PANEL_KEYS: AtomicBool = AtomicBool::new(false);

/// The panel took or lost the keyboard.
pub fn panel_keys(has: bool) {
    PANEL_KEYS.store(has, Ordering::Release);
}

pub fn install(engine: Engine, stages: Stages, changed: fn(bool, bool)) {
    let _ = PICKER.set(Picker { engine, stages, changed });
}

/// Picking now?
pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Start picking, or stop if already at it (the shortcut pressed again).
pub fn toggle() {
    if active() {
        finish(None);
    } else {
        start();
    }
}

pub fn start() {
    begin(None);
}

/// From every snapshot: the agent's open request to point, if any (its id and question).
/// A new one starts picking; once it's closed (answered in words, timed out), picking stops.
pub fn asked(request: Option<(u64, String)>) {
    let Some(p) = PICKER.get() else { return };
    match request {
        Some((id, question)) => {
            if ASKED.swap(id, Ordering::AcqRel) == id {
                return;
            }
            if active() {
                p.stages.hint(Some(question));
            } else {
                begin(Some(question));
            }
        }
        None => {
            if ASKED.swap(0, Ordering::AcqRel) != 0 && ACTIVE.swap(false, Ordering::AcqRel) {
                p.stages.picking(false, None, false);
                p.engine.set_picking(false);
                (p.changed)(false, false);
            }
        }
    }
}

fn begin(hint: Option<String>) {
    let Some(p) = PICKER.get() else { return };
    if ACTIVE.swap(true, Ordering::AcqRel) {
        return;
    }
    p.engine.set_picking(true);
    // Asked by the agent while the user types to the panel: the keys stay there, so a typed
    // answer works (right-click lets go instead of Esc).
    let keys = hint.is_none() || !PANEL_KEYS.load(Ordering::Acquire);
    p.stages.picking(true, hint, keys);
    (p.changed)(true, false);
}

/// Stop picking, with what was picked (`None`: let go).
pub fn finish(pick: Option<Pick>) {
    let Some(p) = PICKER.get() else { return };
    if !ACTIVE.swap(false, Ordering::AcqRel) {
        return;
    }
    p.stages.picking(false, None, false);
    // Answering the agent: it goes on by itself, and the keyboard stays where it was. Asked the
    // engine, not `ASKED`: that may lag a request just closed (answered in words, timed out).
    let answered = match pick {
        Some(pick) => p.engine.pick(pick),
        None => {
            p.engine.pick_cancelled();
            false
        }
    };
    (p.changed)(false, pick.is_some() && !answered);
}
