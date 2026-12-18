//! The floating panel: status, plan, the agent's words, reviews, activity and the composer.

mod composer;
mod feed;
mod header;
mod plan;
mod review;
mod setup;
pub mod widgets;

use crate::theme::{self, size};
use glide_core::Snapshot;
use glide_engine::Engine;
use rune::{col, Cx, El, Shadow, SystemMaterial, TextEdit};

pub struct Panel {
    /// `None` in headless snapshots and tests.
    pub engine: Option<Engine>,
    pub snap: Snapshot,
    pub draft: TextEdit,
    /// Model alias shown in the header (`sonnet`, …).
    pub model: String,
    pub show_activity: bool,
}

impl Panel {
    pub fn new(engine: Option<Engine>) -> Self {
        let model = engine.as_ref().map_or_else(|| "sonnet".to_string(), |e| e.settings().model);
        Self { engine, snap: Snapshot::default(), draft: TextEdit::new(""), model, show_activity: false }
    }

    /// Run `f` against the engine if there is one.
    pub fn with_engine(&self, f: impl FnOnce(&Engine)) {
        if let Some(e) = &self.engine {
            f(e);
        }
    }
}

pub fn view(s: &Panel, _cx: &mut Cx<Panel>) -> El {
    let body = col()
        .key("body")
        .w_full()
        .gap(12.0)
        .padding(size::PAD)
        .children(setup::view(s))
        .child(header::view(s))
        .children(plan::view(s))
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
        .box_shadow(Shadow::core_animation(0.0, 18.0, 36.0, theme::BLACK.alpha(0.4)))
        .system_material(SystemMaterial::Glass)
        .motion(theme::SNAPPY)
        .child(glass)
}
