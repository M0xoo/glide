//! The input: always one line, so the panel never grows. Long text scrolls sideways under the
//! caret; pasted line breaks become spaces. Return sends.

use super::{wave, Panel};
use crate::theme::{self, font};
use rune::{col, row, text_input, El, Tx};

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
        .placeholder(s.prompt(), theme::text_dim())
        .color(theme::text())
        .w_full()
        .single_line()
        .on_edit(|s: &mut Panel| &mut s.draft)
        .on_submit(submit);
    col().key("composer-box").grow(1.0).shrink().py(4.0).no_window_drag().on_layout(|_: &mut Panel, r: [f32; 4]| crate::drag::set_input_rect(r))
    .child(field)
    // Over the field, which keeps the caret: typing goes on as ever.
    .children(s.shows_wave().then(|| row().key("wave-box").absolute(0.0, 0.0).w_full().h_full().center().child(wave::view(&s.wave))))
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
