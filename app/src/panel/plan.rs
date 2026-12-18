//! The live plan, parked tasks and background work; or, compact, just the step in hand.

use super::widgets::{card, section};
use super::Panel;
use crate::theme::{self, font};
use glide_core::{BgStatus, StepStatus};
use rune::{col, el, row, text, El};

/// Compact: the task and the step under way, on one line.
pub fn current_step(s: &Panel) -> Option<El> {
    let task = s.snap.task.as_ref()?;
    let now = task.active_step().map_or_else(|| task.title.clone(), |(_, st)| st.text.clone());
    let extra = s.snap.paused_tasks.len() + s.snap.background.iter().filter(|b| b.status == BgStatus::Running).count();
    Some(
        row().key("now").w_full().gap(8.0).center_y()
            .child(text(now).font(font::BODY).color(theme::text_dim()).truncate().shrink().grow(1.0))
            .children((extra > 0).then(|| text(format!("+{extra} more")).font(font::SMALL).color(theme::text_faint())))
            .transition(super::widgets::appear()),
    )
}

pub fn view(s: &Panel) -> Option<El> {
    let snap = &s.snap;
    if snap.task.is_none() && snap.paused_tasks.is_empty() && snap.background.is_empty() {
        return None;
    }
    let mut c = card("plan");
    if let Some(task) = &snap.task {
        let (done, total) = task.progress();
        c = c.child(
            row().w_full().center_y().gap(8.0)
                .child(text(task.title.clone()).font(font::TITLE).color(theme::text()).truncate().shrink().grow(1.0))
                .children((total > 0).then(|| text(format!("{done}/{total}")).font(font::SMALL).color(theme::text_faint()))),
        );
        let steps = task.steps.iter().enumerate().map(|(i, st)| step_row(i, &st.text, st.status));
        c = c.child(col().key("steps").w_full().gap(5.0).children(steps));
        if !task.facts.is_empty() {
            let facts = task.facts.iter().map(|(k, v)| {
                row().key(format!("fact-{k}")).h(22.0).px(8.0).gap(5.0).center().radius(7.0).fill(theme::well())
                    .child(text(k.clone()).font(font::SMALL).color(theme::text_faint()))
                    .child(text(v.clone()).font(font::SMALL).color(theme::text()))
            });
            c = c.child(row().key("facts").w_full().gap(6.0).flex_wrap().children(facts));
        }
    }
    if !snap.paused_tasks.is_empty() {
        let parked = snap.paused_tasks.iter().rev().map(|t| {
            row().key(format!("parked-{}", t.id)).w_full().gap(8.0).center_y()
                .child(text("↩").font(font::SMALL).color(theme::warn()))
                .child(text(t.resume_line()).font(font::SMALL).color(theme::text_dim()).truncate().shrink())
        });
        c = c.child(col().key("parked").w_full().gap(4.0).child(section("Parked")).children(parked));
    }
    if !snap.background.is_empty() {
        let jobs = snap.background.iter().rev().take(3).map(|b| {
            let (mark, color) = match b.status {
                BgStatus::Running => ("◌", theme::accent()),
                BgStatus::Done => ("✓", theme::success()),
                BgStatus::Failed => ("✕", theme::danger()),
            };
            let mark = text(mark).font(font::SMALL).color(color);
            let mark = if b.status == BgStatus::Running { mark.looping(rune::LoopSpec::opacity(1.2, 0.0, 0.3, 1.0)) } else { mark };
            row().key(format!("bg-{}", b.id)).w_full().gap(8.0).center_y()
                .child(mark)
                .child(text(b.title.clone()).font(font::SMALL).color(theme::text_dim()).truncate().shrink())
        });
        c = c.child(col().key("background").w_full().gap(4.0).child(section("In the background")).children(jobs));
    }
    Some(c)
}

fn step_row(i: usize, label: &str, status: StepStatus) -> El {
    let (mark, mark_color, ink) = match status {
        StepStatus::Pending => ("○", theme::text_faint(), theme::text_dim()),
        StepStatus::Active => ("●", theme::accent(), theme::text()),
        StepStatus::Done => ("✓", theme::success(), theme::text_faint()),
        StepStatus::Failed => ("✕", theme::danger(), theme::text_dim()),
        StepStatus::Skipped => ("–", theme::text_faint(), theme::text_faint()),
    };
    let mark = text(mark).font(font::SMALL).color(mark_color).w(14.0);
    let mark = if status == StepStatus::Active { mark.looping(rune::LoopSpec::opacity(1.4, 0.0, 0.45, 1.0)) } else { mark };
    let words = text(label.to_string()).font(font::BODY).color(ink).wrap().shrink().grow(1.0);
    let words = if status == StepStatus::Skipped { words.strike(0, label.len(), None) } else { words };
    row().key(format!("step-{i}")).w_full().gap(8.0).child(el().pt(1.0).child(mark)).child(words)
}
