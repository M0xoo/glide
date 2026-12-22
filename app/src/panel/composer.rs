//! The input: always one line, so the panel never grows. Long text scrolls sideways under the
//! caret; pasted line breaks become spaces. Return sends. While a question is open and nothing is
//! typed, the arrows, numbers and Return answer it (`super::question`).

use super::{controls, wave, Panel};
use crate::theme::{self, font};
use rune::{col, row, text, text_input, El, Transition, Tx};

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
    col().key("composer-box").on_key_preview(super::question::on_key).grow(1.0).shrink().py(4.0).no_window_drag().on_layout(|_: &mut Panel, r: [f32; 4]| crate::drag::set_input_rect(r))
    .child(field)
    // Over the field, which keeps the caret: typing goes on as ever.
    .children(s.shows_wave().then(|| {
        row().key("wave-box").absolute(0.0, 0.0).w_full().h_full().center().gap(8.0).child(col().key("wave-room").motion(theme::SNAPPY).grow(1.0).shrink().min_w(44.0).child(wave::view(&s.wave))).children(going_to(s))
    }))
}

/// Where Glide is already going while they talk ("Wisp"), beside the wave: a name it knows, never
/// their words.
fn going_to(s: &Panel) -> Option<El> {
    let place = &s.snap.voice.going_to;
    // Beside a chip (or Done and Continue) there's no room for both, and the wave stays.
    (!place.is_empty() && !has_chip(s) && !s.is_paused()).then(|| text(place.clone()).key("going-to").font(font::LABEL).color(theme::text()).max_lines(1).shrink().min_w(0.0).max_w(110.0).transition(Transition::opacity()))
}

fn has_chip(s: &Panel) -> bool {
    controls::picked_chip(s).is_some() || s.shows_side_chip() && (controls::expert_chip(s).is_some() || controls::watch_chip(s).is_some())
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
