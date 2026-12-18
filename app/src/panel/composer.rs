//! The one input: requests, corrections mid-task, answers, “stop”.

use super::Panel;
use crate::theme::{self, font, size};
use rune::{row, text, text_input, Align, El, Tx};

fn submit(s: &mut Panel, _tx: &mut Tx) {
    let t = s.draft.text.trim().to_string();
    if t.is_empty() {
        return;
    }
    s.draft.clear();
    s.with_engine(|e| e.submit(&t));
}

pub fn view(s: &Panel) -> El {
    let busy = s.snap.phase.is_busy();
    let hint = if s.snap.review.is_some() {
        "Answer, or say what to do instead"
    } else if busy {
        "Correct, add, or ask while it works…"
    } else {
        "Ask Glide to do something on your Mac…"
    };
    let field = text_input(&s.draft, font::INPUT)
        .key("composer")
        .label("Message Glide")
        .placeholder(hint, theme::text_faint())
        .color(theme::text())
        .align_y(Align::Center)
        .grow(1.0)
        .shrink()
        .h(44.0)
        .px(14.0)
        .radius(size::ROW_RADIUS + 2.0)
        .continuous_corners()
        .fill(theme::INK.alpha(0.06))
        .border(1.0, theme::INK.alpha(0.07))
        .on_edit(|s: &mut Panel| &mut s.draft)
        .on_submit(submit);
    let keys = text(if busy { "esc esc stops" } else { "⌥ space" }).font(font::SMALL).color(theme::text_faint());
    row().key("composer-row").w_full().gap(10.0).center_y().child(field).child(keys)
}
