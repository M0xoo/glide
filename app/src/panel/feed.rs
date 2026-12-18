//! The agent's latest words (they also appear on screen as a caption), and, with details
//! open, the activity log and model.

use super::widgets::section;
use super::{header, Panel};
use crate::theme::{self, font};
use glide_core::FeedKind;
use rune::{col, row, text, El};

const ACTIVITY_ROWS: usize = 30;

pub fn view(s: &Panel) -> Vec<El> {
    let mut out = Vec::new();
    let latest_agent = s.snap.feed.iter().rev().find(|i| i.kind == FeedKind::Agent);
    let words = if s.snap.narration.trim().is_empty() { latest_agent.map(|i| i.text.clone()) } else { Some(s.snap.narration.clone()) };
    if let Some(w) = words.filter(|w| !w.trim().is_empty()) {
        let said = text(w).key("said").font(font::BODY).color(theme::text()).wrap().w_full();
        out.push(if s.expanded { said } else { said.max_lines(3) }.transition(super::widgets::appear()));
    }
    if !s.expanded {
        return out;
    }
    let activity: Vec<_> = s.snap.feed.iter().filter(|i| i.kind != FeedKind::Agent).rev().take(ACTIVITY_ROWS).collect();
    let rows = activity.into_iter().rev().map(|i| {
        let (mark, color) = match i.kind {
            FeedKind::User => ("›", theme::text()),
            FeedKind::Action => ("·", theme::text_dim()),
            FeedKind::Route => ("↪", theme::accent()),
            FeedKind::Notice => ("◆", theme::text_dim()),
            FeedKind::Error => ("!", theme::danger()),
            FeedKind::Agent => ("", theme::text()),
        };
        let ink = if i.kind == FeedKind::User { theme::text() } else { theme::text_dim() };
        row().key(format!("feed-{}", i.id)).w_full().gap(8.0)
            .child(text(mark).font(font::SMALL).color(color).w(10.0))
            .child(text(i.text.clone()).font(font::SMALL).color(ink).truncate().shrink().grow(1.0))
            .transition(super::widgets::appear())
    });
    out.push(
        col().key("activity").w_full().gap(4.0).max_h(220.0).scroll(Default::default())
            .child(row().w_full().center_y().child(section("Activity")).child(rune::el().grow(1.0)).child(header::model_chip(s)))
            .children(rows),
    );
    out
}
