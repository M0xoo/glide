//! Training Glide to the user's voice: the phrase to read aloud, how far along they are, what
//! the last phrase taught Glide, and Skip / Done. It opens beside the line like an answer; the
//! line below shows what Glide hears as they read.

use super::widgets::button;
use super::Panel;
use crate::theme::{self, font};
use glide_core::training::{Heard, Training};
use rune::{col, el, row, text, El};

/// `below`: it opens under the line (the panel is near the top), so its room is on the other side.
pub fn view(t: &Training, below: bool) -> El {
    let (top, bottom) = if below { (4.0, 12.0) } else { (12.0, 4.0) };
    let Some(phrase) = t.current() else { return el() };
    let progress = format!("{} of {}", t.at + 1, t.phrases.len());
    col()
        .key("training")
        .w_full()
        .gap(8.0)
        .px(14.0)
        .pt(top)
        .pb(bottom)
        .no_window_drag()
        .child(
            row()
                .w_full()
                .items_center()
                .child(text("Say it aloud").font(font::DETAIL).color(theme::text_dim()))
                .child(el().grow(1.0))
                .child(text(progress).font(font::DETAIL).color(theme::text_faint())),
        )
        .child(text(format!("“{phrase}”")).key(format!("phrase-{}", t.at)).font(font::HEADING).color(theme::text()).wrap().max_lines(3))
        .child(outcome(t))
        .child(
            row()
                .key("training-actions")
                .w_full()
                .gap(6.0)
                .child(el().grow(1.0))
                .child(button("training-skip", "Skip", false, |s: &mut Panel| s.with_engine(|e| e.skip_training_phrase())))
                .child(button("training-done", "Done", false, |s: &mut Panel| s.with_engine(|e| e.stop_training()))),
        )
}

/// What the last phrase read gave, in a line.
fn outcome(t: &Training) -> El {
    let (line, color) = match &t.last {
        None if t.at == 0 => ("Read it as you'd normally talk to Glide. Stop whenever you like.".to_string(), theme::text_dim()),
        None => (learned_so_far(t), theme::text_dim()),
        Some(Heard::Right) => ("Heard it right.".to_string(), theme::success()),
        Some(Heard::Misheard(pairs)) => {
            let what: Vec<String> = pairs.iter().map(|(h, m)| format!("“{h}” is {m}")).collect();
            (format!("Learned: {}", what.join(", ")), theme::accent())
        }
        Some(Heard::AsOtherWords(pairs)) => match pairs.first() {
            Some((heard, meant)) => (format!("Heard “{heard}” for “{meant}”. A real word, so not learned."), theme::text_dim()),
            None => ("Heard it right.".to_string(), theme::success()),
        },
        Some(Heard::Other) if t.tries > 0 => ("That didn't sound like it. Say it again, or skip.".to_string(), theme::warn()),
        Some(Heard::Other) => ("That didn't sound like it either. On to the next one.".to_string(), theme::text_dim()),
    };
    text(line).key("training-outcome").font(font::DETAIL).color(color).wrap().max_lines(3)
}

fn learned_so_far(t: &Training) -> String {
    match t.learned.len() {
        0 => "Nothing to learn so far: Glide hears you well.".into(),
        1 => "1 word learned so far.".into(),
        n => format!("{n} words learned so far."),
    }
}
