//! Confirmations and questions the agent is waiting on.

use super::widgets::{button, card};
use super::Panel;
use crate::theme::{self, font};
use glide_core::{ReviewKind, Risk, Verdict};
use rune::{el, row, text, El};

pub fn view(s: &Panel) -> Option<El> {
    let review = s.snap.review.as_ref()?;
    let mut c = card(&format!("review-{}", review.id)).border(1.0, theme::warn().alpha(0.35)).fill(theme::warn().alpha(0.07));
    let title = match &review.kind {
        ReviewKind::Confirm { .. } => format!("{}?", review.prompt.trim_end_matches(['.', '?'])),
        ReviewKind::Ask { .. } => review.prompt.clone(),
    };
    c = c.child(text(title).font(font::TITLE).color(theme::text()).wrap().w_full());
    if let Some(d) = &review.detail {
        c = c.child(text(d.clone()).font(font::SMALL).color(theme::text_dim()).wrap().w_full());
    }
    let actions = match &review.kind {
        ReviewKind::Confirm { risk, .. } => {
            let hint = match risk {
                Risk::Normal => "Goes ahead in a few seconds unless you cancel",
                Risk::High => "Needs your OK",
            };
            row().w_full().gap(8.0).center_y()
                .child(text(hint).font(font::SMALL).color(theme::text_faint()).grow(1.0).truncate().shrink())
                .child(button("deny", "Cancel", false, |s: &mut Panel| s.with_engine(|e| e.answer(Verdict::Denied))))
                .child(button("approve", if *risk == Risk::High { "Do it" } else { "Go now" }, true, |s: &mut Panel| {
                    s.with_engine(|e| e.answer(Verdict::Approved))
                }))
        }
        ReviewKind::Ask { options } => {
            let opts = options.iter().enumerate().map(|(i, o)| {
                let answer = o.clone();
                button(&format!("opt-{i}"), o, i == 0, move |s: &mut Panel| s.with_engine(|e| e.answer(Verdict::Answer(answer.clone()))))
            });
            row().w_full().gap(8.0).flex_wrap().children(opts)
                .child(el().grow(1.0))
                .child(text("or type an answer").font(font::SMALL).color(theme::text_faint()))
        }
    };
    Some(c.child(actions))
}
