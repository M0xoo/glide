//! Glide's answer, in full: it opens above the line (below it near the top of the screen), renders Markdown, scrolls when long, and
//! stays until the user closes it or moves on (a timed caption would vanish mid-read).

use super::Panel;
use crate::markdown;
use crate::theme::{self, font};
use glide_core::Reply;
use rune::{col, el, row, text, El, ScrollSpec};

/// Taller answers scroll inside the card.
const MAX_H: f32 = 340.0;

/// `below`: it opens under the line (the panel is near the top), so its room is on the other side.
pub fn view(r: &Reply, below: bool) -> El {
    let (top, bottom) = if below { (2.0, 8.0) } else { (8.0, 2.0) };
    let body = col()
        .key(format!("reply-body-{}", r.id))
        .w_full()
        .max_h(MAX_H)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(24.0)
        .pr(4.0)
        .pb(2.0)
        .on_layout(|_: &mut Panel, r: [f32; 4]| crate::drag::set_reply_rect(Some(r)))
        .child(markdown::view::<Panel>(&format!("md-{}", r.id), &r.text));
    col()
        .key("reply")
        .w_full()
        .pl(14.0)
        .pr(8.0)
        .pt(top)
        .pb(bottom)
        .gap(2.0)
        .no_window_drag()
        .child(row().w_full().items_center().child(el().grow(1.0)).child(close()))
        .child(body)
}

fn close() -> El {
    row()
        .key("reply-close")
        .role("button")
        .label("Close answer")
        .size(22.0, 22.0)
        .center()
        .radius(11.0)
        .hover_fill(theme::well_hover())
        .press_scale(0.9)
        .no_window_drag()
        .child(text("×").font(font::LABEL).color(theme::text_dim()))
        .on_press(|s: &mut Panel| s.with_engine(|e| e.dismiss_reply()))
}
