//! Pointing Glide at something on screen: ⌥⇧Space (or the panel's pick button) turns the
//! pointer into a crosshair over every display; a drag picks an area, a click picks a spot,
//! Esc or a right-click lets go. The pick goes with the user's next message, so they then just
//! ask ("what's this?", "translate it").
//!
//! The stages do the picking: they're click-through until now, and take the mouse (and the
//! main one the keys, for Esc) only while picking.

use crate::displays::Stages;
use glide_core::Pick;
use glide_engine::Engine;
use std::sync::atomic::{AtomicBool, Ordering};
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
    let Some(p) = PICKER.get() else { return };
    if ACTIVE.swap(true, Ordering::AcqRel) {
        return;
    }
    p.engine.set_picking(true);
    p.stages.picking(true);
    (p.changed)(true, false);
}

/// Stop picking, with what was picked (`None`: let go).
pub fn finish(pick: Option<Pick>) {
    let Some(p) = PICKER.get() else { return };
    if !ACTIVE.swap(false, Ordering::AcqRel) {
        return;
    }
    p.stages.picking(false);
    p.engine.set_picking(false);
    if let Some(pick) = pick {
        p.engine.pick(pick);
    }
    (p.changed)(false, pick.is_some());
}
