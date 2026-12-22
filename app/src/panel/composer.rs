//! The input: always one line, so the panel never grows. Long text scrolls sideways under the
//! caret; pasted line breaks become spaces. Return sends. While a question is open and nothing is
//! typed, the arrows, numbers and Return answer it (`super::question`).

use super::Panel;
use crate::theme::{self, font};
use rune::{col, text_input, El, Tx};

pub fn submit(s: &mut Panel, _tx: &mut Tx) {
    let t = one_line(&s.draft.text);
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
        .placeholder(s.prompt(), if s.snap.voice.text.is_empty() { theme::text_dim() } else { theme::text() })
        .color(theme::text())
        .w_full()
        .single_line()
        .on_edit(|s: &mut Panel| &mut s.draft)
        .on_submit(submit);
    col().key("composer-box").on_key_preview(super::question::on_key).grow(1.0).shrink().py(4.0).no_window_drag().on_layout(|_: &mut Panel, r: [f32; 4]| crate::drag::set_input_rect(r)).child(field)
}

/// Line breaks (from a paste) as spaces, runs of whitespace as one.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn pasted_lines_collapse_to_one() {
        assert_eq!(super::one_line("open Safari\n  and search\tPorto \n"), "open Safari and search Porto");
    }
}
