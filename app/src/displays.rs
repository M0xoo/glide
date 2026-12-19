//! One stage per display, kept in step with the display setup. Plugging a monitor in or out,
//! mirroring to a TV, or changing a resolution or scale re-fits every stage (and so the edge
//! glow) to its display, from Rune's display-change hook.
//!
//! Overlays are made before the app runs, so there is a fixed pool of stages; each display
//! gets one, the rest stay hidden.

use crate::stage::{self, StageView};
use glide_core::{Rect, Stage};
use rune::{Display, DisplayTarget, KeyPolicy, OverlayHandle, OverlayInput, OverlayLevel, OverlayOptions, OverlayPlacement, OverlaySpec};

/// Displays Glide covers at once.
pub const MAX: usize = 4;
const NAMES: [&str; MAX] = ["stage-0", "stage-1", "stage-2", "stage-3"];

#[derive(Clone)]
pub struct Stages(Vec<OverlayHandle<StageView>>);

impl Stages {
    pub fn create<S: 'static>(app: &mut rune::App<S>) -> Self {
        Self(NAMES.iter().map(|name| app.overlay(spec(name), StageView::default())).collect())
    }

    /// Give each display a stage (the main display first) and hide the spare ones.
    pub fn fit(&self, displays: &[Display]) {
        let mut ds: Vec<&Display> = displays.iter().collect();
        ds.sort_by_key(|d| !d.primary);
        for (i, h) in self.0.iter().enumerate() {
            let Some(d) = ds.get(i) else {
                h.hide();
                continue;
            };
            let [x, y, w, hh] = d.native_bounds();
            let (display, primary) = (Rect::new(x, y, w, hh), d.primary);
            h.set_display(d.id.clone().map_or(DisplayTarget::Primary, DisplayTarget::Id));
            h.set_placement(Some(OverlayPlacement::FullScreen));
            h.update(move |s, _| {
                s.display = display;
                s.primary = primary;
            });
            h.show();
        }
        if ds.is_empty() {
            // No display list (shouldn't happen on a desktop): cover the main display.
            if let Some(h) = self.0.first() {
                h.set_display(DisplayTarget::Primary);
                h.show();
            }
        }
    }

    /// Picking (see `crate::picker`): every stage takes the mouse, the main one the keys too
    /// (Esc); else they're click-through again.
    /// `hint`: the agent's question, when it asked for the pick. `keys`: the main stage asks
    /// for the keyboard (for Esc). Ending, it always gives it back: a click on it takes it too.
    pub fn picking(&self, on: bool, hint: Option<String>, keys: bool) {
        for (i, h) in self.0.iter().enumerate() {
            h.set_input(if on { OverlayInput::All } else { OverlayInput::None });
            let hint = hint.clone();
            h.update(move |s, _| {
                s.picking = on;
                s.drag = None;
                s.pick_hint = hint;
                s.pick_keys = on && keys && i == 0;
            });
            if i == 0 {
                if on && keys {
                    h.request_keys();
                    h.after_presented(|_, _, tx| tx.focus("pick", false));
                } else if !on {
                    // On macOS releasing alone leaves the (invisible) stage the key window, eating
                    // the user's typing; only a hide resigns it. Shown again once hidden.
                    h.release_keys();
                    h.hide();
                    let again = h.clone();
                    h.after_hidden(move |_, _| again.show());
                }
            }
        }
    }

    /// The line shown while picking: the agent's question, or the default.
    pub fn hint(&self, hint: Option<String>) {
        for h in &self.0 {
            let hint = hint.clone();
            h.update(move |s, _| s.pick_hint = hint);
        }
    }

    /// The engine's latest stage, to every display's layer.
    pub fn show(&self, stage: &Stage, paused: bool, avoid: Option<Rect>) {
        for h in &self.0 {
            let stage = stage.clone();
            h.update(move |s, _| {
                s.stage = stage;
                s.paused = paused;
                s.avoid = avoid;
            });
        }
    }
}

fn spec(name: &'static str) -> OverlaySpec<StageView> {
    OverlaySpec::new(name, (1.0, 1.0), stage::view)
        .options(OverlayOptions {
            placement: Some(OverlayPlacement::FullScreen),
            display: DisplayTarget::Primary,
            // Below the panel's level: the stage never covers Glide's own panel.
            level: OverlayLevel::AboveStatus,
            exclude_from_capture: true,
            // Keys only while picking (Esc lets go); never otherwise.
            keys: KeyPolicy::OnDemand,
            input: OverlayInput::None,
            prewarm: false,
            ..Default::default()
        })
        .srgb_blend(true)
}
