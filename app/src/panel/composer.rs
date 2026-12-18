//! The one input: requests, corrections mid-task, answers, "stop". Return sends; Shift+Return
//! starts a new line, and the field grows with its text up to six lines.

use super::Panel;
use crate::theme::{self, font, size};
use rune::{auto_grow, row, text, text_input, El, Tx};

const MAX_LINES: usize = 6;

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
        "Correct, add, or ask while it works"
    } else {
        "Ask Glide to do something"
    };
    let field = text_input(&s.draft, font::INPUT)
        .key("composer")
        .label("Message Glide")
        .placeholder(hint, theme::text_faint())
        .color(theme::text())
        .w_full()
        .on_edit(|s: &mut Panel| &mut s.draft)
        .on_submit(submit);
    let has_text = !s.draft.text.trim().is_empty();
    let send = row()
        .key("send")
        .role("button")
        .label("Send")
        .size(26.0, 26.0)
        .center()
        .radius(13.0)
        .fill(if has_text { theme::accent() } else { theme::INK.alpha(0.08) })
        .press_scale(0.92)
        .child(text("↑").font(font::LABEL).color(if has_text { theme::BLACK.alpha(0.86) } else { theme::text_faint() }))
        .on_press(submit);
    row()
        .key("composer-box")
        .w_full()
        .gap(8.0)
        .items_end()
        .pl(12.0)
        .pr(6.0)
        .py(6.0)
        .radius(size::ROW_RADIUS + 2.0)
        .continuous_corners()
        .fill(theme::INK.alpha(0.06))
        .border(1.0, theme::INK.alpha(0.08))
        .child(rune::col().grow(1.0).shrink().py(3.0).child(auto_grow(field, 1, MAX_LINES)))
        .child(send)
}
