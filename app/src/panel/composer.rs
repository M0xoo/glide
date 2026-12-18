//! The input. Return sends; Shift+Return starts a new line and the line grows (up to four).

use super::Panel;
use crate::theme::{self, font};
use rune::{auto_grow, col, text_input, El, Tx};

const MAX_LINES: usize = 4;

pub fn submit(s: &mut Panel, _tx: &mut Tx) {
    let t = s.draft.text.trim().to_string();
    if t.is_empty() {
        return;
    }
    s.draft.clear();
    s.with_engine(|e| e.submit(&t));
}

pub fn view(s: &Panel) -> El {
    let field = text_input(&s.draft, font::INPUT)
        .key("composer")
        .label("Message Glide")
        .placeholder(s.prompt(), theme::text_dim())
        .color(theme::text())
        .w_full()
        .on_edit(|s: &mut Panel| &mut s.draft)
        .on_submit(submit);
    col().key("composer-box").grow(1.0).shrink().py(4.0).no_window_drag().child(auto_grow(field, 1, MAX_LINES))
}
