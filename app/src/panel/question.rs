//! A question or confirmation from Glide: the one time the panel grows. It opens above the line
//! with the question in full and its answers as chips that wrap, so nothing is cut, and closes
//! as soon as it's answered. The line below stays live: typing or saying an answer works too.

use super::Panel;
use super::widgets::{button, chip};
use crate::theme::{self, font};
use glide_core::{Review, ReviewKind, Risk, Verdict};
use rune::{col, row, text, El};

/// The most answer chips shown; the line below takes anything else.
const MAX_OPTIONS: usize = 4;

pub fn view(r: &Review) -> El {
    let mut card = col().key("question").w_full().gap(8.0).px(14.0).pt(12.0).pb(2.0).no_window_drag();
    card = card.child(text(r.prompt.clone()).font(font::QUESTION).color(theme::text()).wrap().max_lines(5));
    if let Some(d) = r.detail.as_deref().filter(|d| !d.trim().is_empty()) {
        card = card.child(text(d.to_string()).font(font::DETAIL).color(theme::text_dim()).wrap().max_lines(2));
    }
    card.child(answers(r))
}

fn answers(r: &Review) -> El {
    let chips: Vec<El> = match &r.kind {
        ReviewKind::Confirm { risk, .. } => vec![
            button("deny", "Cancel", false, |s: &mut Panel| s.with_engine(|e| e.answer(Verdict::Denied))),
            button("approve", if *risk == Risk::High { "Do it" } else { "Go now" }, true, |s: &mut Panel| s.with_engine(|e| e.answer(Verdict::Approved))),
        ],
        ReviewKind::Ask { options } => options
            .iter()
            .take(MAX_OPTIONS)
            .enumerate()
            .map(|(i, o)| {
                let answer = o.clone();
                chip(&format!("opt-{i}"), o, i == 0, move |s: &mut Panel| s.with_engine(|e| e.answer(Verdict::Answer(answer.clone()))))
            })
            .collect(),
    };
    row().key("answers").w_full().flex_wrap().gap(6.0).children(chips)
}
