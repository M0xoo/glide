//! The full-screen, click-through layer over everything: an edge glow while Glide drives,
//! its ghost cursor, the target of the next action, marks it draws to point things out, and
//! a caption with what it is saying, next to where it is working.

use crate::theme::{self, font};
use glide_core::{Annotation, Caption, Stage};
use rune::{col, el, row, text, Cx, El, Shadow, Transition};

const CAPTION_W: f32 = 340.0;
const EDGE: f32 = 16.0;

pub struct StageView {
    pub stage: Stage,
    pub paused: bool,
    /// The display's size in points, to keep captions on screen.
    pub screen: (f32, f32),
}

impl Default for StageView {
    fn default() -> Self {
        Self { stage: Stage::default(), paused: false, screen: (1440.0, 900.0) }
    }
}

pub fn view(s: &StageView, _cx: &mut Cx<StageView>) -> El {
    let mut root = el().key("stage").w_full().h_full();
    if s.stage.driving || s.paused {
        root = root.child(glow(s.paused));
    }
    for a in &s.stage.annotations {
        root = root.children(mark(a, theme::warn(), "mark"));
    }
    if let Some(t) = &s.stage.target {
        root = root.children(mark(t, theme::accent(), "target"));
    }
    if let (Some(c), true) = (s.stage.cursor, s.stage.driving) {
        root = root.child(cursor(c.x as f32, c.y as f32));
    }
    if let Some(c) = &s.stage.caption {
        root = root.child(caption(c, s.screen));
    }
    root
}

/// The agent's words: beside its cursor or target, flipping left near the right edge, or as a
/// subtitle at the top when it isn't pointing at anything.
fn caption(c: &Caption, (sw, sh): (f32, f32)) -> El {
    let dot = el().size(7.0, 7.0).radius(3.5).fill(theme::accent());
    let dot = if c.live { dot.looping(rune::LoopSpec::opacity(1.0, 0.0, 0.3, 1.0)) } else { dot };
    let bubble = row()
        .key("caption-bubble")
        .max_w(CAPTION_W)
        .gap(9.0)
        .items_start()
        .px(12.0)
        .py(9.0)
        .radius(12.0)
        .continuous_corners()
        .fill(theme::BLACK.alpha(0.8))
        .border(1.0, theme::accent().alpha(0.45))
        .shadow(0.0, 18.0, theme::BLACK.alpha(0.45))
        .child(el().pt(6.0).child(dot))
        .child(text(c.text.clone()).font(font::CAPTION).color(theme::text()).wrap().max_lines(5).shrink());
    let lane = match c.anchor {
        Some(p) => {
            let (x, y) = (p.x as f32, p.y as f32);
            let right = x + 22.0 + CAPTION_W <= sw - EDGE;
            let left = if right { x + 22.0 } else { (x - 22.0 - CAPTION_W).max(EDGE) };
            let top = (y + 34.0).min(sh - 140.0).max(EDGE);
            let lane = col().absolute(left, top).w(CAPTION_W);
            if right { lane.items_start() } else { lane.items_end() }
        }
        None => col().absolute(0.0, 54.0).w(sw).items_center(),
    };
    lane.key("caption").motion(theme::SNAPPY).transition(Transition::opacity().combined(Transition::offset(0.0, 6.0))).child(bubble)
}

/// A soft inner glow around the screen edge: Glide has the controls (accent) or is paused (amber).
fn glow(paused: bool) -> El {
    let c = if paused { theme::warn() } else { theme::accent() };
    let g = el()
        .key("glow")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .radius(12.0)
        .border(2.0, c.alpha(0.55))
        .box_shadow(Shadow { x: 0.0, y: 0.0, blur: 70.0, spread: 6.0, color: c.alpha(0.5), inset: true })
        .transition(Transition::opacity());
    if paused { g } else { g.looping(rune::LoopSpec::opacity(2.6, 0.0, 0.55, 1.0)) }
}

fn cursor(x: f32, y: f32) -> El {
    el().key("cursor")
        .absolute(x - 12.0, y - 12.0)
        .size(24.0, 24.0)
        .radius(12.0)
        .fill(theme::accent().alpha(0.22))
        .border(2.0, theme::accent())
        .shadow(0.0, 14.0, theme::accent().alpha(0.65))
        .motion(theme::SNAPPY)
        .transition(Transition::opacity().combined(Transition::scale(0.6)))
}

fn mark(a: &Annotation, color: rune::Color, kind: &str) -> Vec<El> {
    let pad = 5.0;
    let (x, y, w, h) = (a.rect.x as f32 - pad, a.rect.y as f32 - pad, a.rect.w as f32 + 2.0 * pad, a.rect.h as f32 + 2.0 * pad);
    let ring = el()
        .key(format!("{kind}-{}", a.id))
        .absolute(x, y)
        .size(w, h)
        .radius(9.0)
        .continuous_corners()
        .fill(color.alpha(0.1))
        .border(2.0, color)
        .shadow(0.0, 18.0, color.alpha(0.45))
        .transition(Transition::opacity().combined(Transition::scale(1.12)));
    let mut out = vec![ring];
    if !a.label.is_empty() {
        let above = if y > 34.0 { y - 30.0 } else { y + h + 6.0 };
        out.push(
            row().key(format!("{kind}-label-{}", a.id))
                .absolute(x, above)
                .h(24.0)
                .px(9.0)
                .center()
                .radius(8.0)
                .continuous_corners()
                .fill(theme::BLACK.alpha(0.78))
                .border(1.0, color.alpha(0.6))
                .child(text(a.label.clone()).font(font::LABEL).color(theme::text()))
                .transition(Transition::opacity()),
        );
    }
    out
}
