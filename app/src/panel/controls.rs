//! The status dot and the few buttons the line ever shows: Stop while working, Continue when
//! paused, the answers to an open question, Grant during setup, else Send.

use super::widgets::{button, dot};
use super::{composer, Panel};
use crate::theme::{self, font};
use glide_core::{Phase, ReviewKind, Risk, Verdict};
use rune::{el, row, text, Color, El};

/// The dot left of the input; it is also where you grab the panel to move it.
pub fn status_dot(s: &Panel) -> El {
    let (color, pulse) = match &s.snap.phase {
        _ if s.snap.review.is_some() => (theme::warn(), true),
        Phase::Starting => (theme::text_faint(), true),
        Phase::Idle if !s.snap.permissions.all_granted() => (theme::warn(), false),
        Phase::Idle => (theme::success(), false),
        Phase::Thinking | Phase::Acting => (theme::accent(), true),
        Phase::Waiting | Phase::Paused { .. } => (theme::warn(), false),
        Phase::Offline { .. } => (theme::danger(), false),
    };
    el().key("status").h(30.0).center().child(dot(color, pulse))
}

pub fn view(s: &Panel) -> Vec<El> {
    if let Some(r) = &s.snap.review {
        return match &r.kind {
            ReviewKind::Confirm { risk, .. } => vec![
                button("deny", "Cancel", false, |s: &mut Panel| s.with_engine(|e| e.answer(Verdict::Denied))),
                button("approve", if *risk == Risk::High { "Do it" } else { "Go now" }, true, |s: &mut Panel| {
                    s.with_engine(|e| e.answer(Verdict::Approved))
                }),
            ],
            ReviewKind::Ask { options } => options
                .iter()
                .take(3)
                .enumerate()
                .map(|(i, o)| {
                    let answer = o.clone();
                    button(&format!("opt-{i}"), o, i == 0, move |s: &mut Panel| s.with_engine(|e| e.answer(Verdict::Answer(answer.clone()))))
                })
                .collect(),
        };
    }
    if !s.snap.permissions.all_granted() {
        return vec![button("grant", "Grant", true, |s: &mut Panel| s.with_engine(|e| e.request_permissions()))];
    }
    match &s.snap.phase {
        Phase::Paused { .. } => vec![button("continue", "Continue", true, |s: &mut Panel| s.with_engine(|e| e.resume()))],
        p if p.is_busy() && s.draft.text.trim().is_empty() => vec![button("stop", "Stop", false, |s: &mut Panel| s.with_engine(|e| e.stop()))],
        _ => vec![send(s)],
    }
}

fn send(s: &Panel) -> El {
    let ready = !s.draft.text.trim().is_empty();
    let (fill, ink): (Color, Color) = if ready { (theme::accent(), theme::BLACK.alpha(0.86)) } else { (theme::INK.alpha(0.08), theme::text_faint()) };
    row()
        .key("send")
        .role("button")
        .label("Send")
        .size(30.0, 30.0)
        .center()
        .radius(15.0)
        .fill(fill)
        .press_scale(0.92)
        .no_window_drag()
        .child(text("↑").font(font::LABEL).color(ink))
        .on_press(composer::submit)
}
