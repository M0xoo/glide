//! The floating panel. Compact by default (status, current step, composer); "Details" opens
//! the plan, activity and model. Drag it anywhere by its top bar.

mod composer;
mod feed;
mod header;
mod plan;
mod review;
mod setup;
pub mod widgets;

use crate::theme::{self, size};
use glide_core::{Rect, Snapshot};
use glide_engine::Engine;
use rune::{col, Cx, El, Shadow, SystemMaterial, TextEdit};

pub struct Panel {
    /// `None` in headless snapshots and tests.
    pub engine: Option<Engine>,
    pub snap: Snapshot,
    pub draft: TextEdit,
    /// Model alias shown in the details (`sonnet`, …).
    pub model: String,
    /// Details open: full plan, activity, model.
    pub expanded: bool,
    /// Where the panel is on screen (global points) and whether it has the keyboard; the
    /// engine uses both to tell the user typing to Glide from the user taking over.
    pub frame: Option<Rect>,
    pub focused: bool,
}

impl Panel {
    pub fn new(engine: Option<Engine>) -> Self {
        let model = engine.as_ref().map_or_else(|| "sonnet".to_string(), |e| e.settings().model);
        Self { engine, snap: Snapshot::default(), draft: TextEdit::new(""), model, expanded: false, frame: None, focused: false }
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
}

pub fn view(s: &Panel, _cx: &mut Cx<Panel>) -> El {
    let body = col()
        .key("body")
        .w_full()
        .gap(10.0)
        .padding(size::PAD)
        .pt(4.0)
        .child(header::grip())
        .children(setup::view(s))
        .child(header::view(s))
        .children(if s.expanded { plan::view(s) } else { plan::current_step(s) })
        .children(review::view(s))
        .children(feed::view(s))
        .child(composer::view(s));
    let glass = col()
        .key("glass")
        .w_full()
        .radius(size::PANEL_RADIUS)
        .continuous_corners()
        .clip_rounded(size::PANEL_RADIUS)
        .fill(theme::frost())
        .border(1.0, theme::hairline())
        .child(body);
    col()
        .key("panel")
        .w_full()
        .radius(size::PANEL_RADIUS)
        .continuous_corners()
        .box_shadow(Shadow::core_animation(0.0, 0.5, 1.5, theme::BLACK.alpha(0.35)))
        .box_shadow(Shadow::core_animation(0.0, 14.0, 30.0, theme::BLACK.alpha(0.4)))
        .system_material(SystemMaterial::Glass)
        .motion(theme::SNAPPY)
        .on_screen_layout(|s: &mut Panel, [x, y, w, h]: [f32; 4]| {
            let frame = Some(Rect::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h)));
            if s.frame != frame {
                s.frame = frame;
                s.report_frame();
            }
        })
        .child(glass)
}
