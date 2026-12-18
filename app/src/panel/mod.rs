//! The panel: one slim line at the bottom of the screen. A status dot (drag it to move the
//! panel), the input, and at most a couple of buttons for whatever needs the user right now.
//! Everything else happens on the user's screen (the stage).

mod composer;
mod controls;
pub mod widgets;

use crate::theme::{self, size};
use glide_core::{Phase, Rect, ReviewKind, Snapshot};
use glide_engine::Engine;
use rune::{row, Cx, El, Shadow, SystemMaterial, TextEdit};

pub struct Panel {
    /// `None` in headless snapshots and tests.
    pub engine: Option<Engine>,
    pub snap: Snapshot,
    pub draft: TextEdit,
    /// Where the panel is on screen (global points) and whether it has the keyboard; the
    /// engine uses both to tell the user typing to Glide from the user taking over.
    pub frame: Option<Rect>,
    pub focused: bool,
}

impl Panel {
    pub fn new(engine: Option<Engine>) -> Self {
        Self { engine, snap: Snapshot::default(), draft: TextEdit::new(""), frame: None, focused: false }
    }

    /// Run `f` against the engine if there is one.
    pub fn with_engine(&self, f: impl FnOnce(&Engine)) {
        if let Some(e) = &self.engine {
            f(e);
        }
    }

    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.report_frame();
    }

    fn report_frame(&self) {
        self.with_engine(|e| e.set_panel(self.frame, self.focused));
    }

    /// What the line says when the input is empty: a word or two. The details are on screen.
    fn prompt(&self) -> String {
        if let Some(r) = &self.snap.review {
            return match r.kind {
                ReviewKind::Confirm { .. } => "Go ahead?",
                ReviewKind::Ask { .. } => "Pick or type",
            }
            .into();
        }
        let p = self.snap.permissions;
        match &self.snap.phase {
            Phase::Offline { .. } => "Sign in to Claude",
            _ if !p.all_granted() => "Needs permissions",
            Phase::Paused { took_over: true } => "You have control",
            Phase::Paused { .. } => "Paused",
            Phase::Starting => "Starting…",
            ph if ph.is_busy() => "Working…",
            _ => "Ask Glide…",
        }
        .into()
    }
}

pub fn view(s: &Panel, _cx: &mut Cx<Panel>) -> El {
    row()
        .key("panel")
        .w_full()
        .gap(8.0)
        .items_center()
        .pl(14.0)
        .pr(7.0)
        .py(7.0)
        .radius(size::PANEL_RADIUS)
        .continuous_corners()
        .clip_rounded(size::PANEL_RADIUS)
        .fill(theme::frost())
        .border(1.0, theme::hairline())
        .box_shadow(Shadow::core_animation(0.0, 0.5, 1.5, theme::BLACK.alpha(0.35)))
        .box_shadow(Shadow::core_animation(0.0, 10.0, 24.0, theme::BLACK.alpha(0.4)))
        .system_material(SystemMaterial::Glass)
        .window_drag_only()
        .motion(theme::SNAPPY)
        .on_screen_layout(|s: &mut Panel, [x, y, w, h]: [f32; 4]| {
            crate::dock::moved(x, y, w, h);
            let frame = Some(Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h)));
            if s.frame != frame {
                s.frame = frame;
                s.report_frame();
            }
        })
        .child(controls::status_dot(s))
        .child(composer::view(s))
        .children(controls::view(s))
}
