//! The top bar: a grab handle, status, details toggle and stop / continue. Pressing anywhere
//! on it that isn't a button moves the panel.

use super::widgets::{button, chip, dot};
use super::Panel;
use crate::theme::{self, font};
use glide_core::Phase;
use rune::{el, row, text, Color, El};

const MODELS: [&str; 3] = ["haiku", "sonnet", "opus"];

/// The small bar at the top that says "drag me".
pub fn grip() -> El {
    row().key("grip").w_full().h(10.0).center().window_drag_only().child(el().size(34.0, 4.0).radius(2.0).fill(theme::INK.alpha(0.18)))
}

pub fn view(s: &Panel) -> El {
    let (label, color, pulse) = status(s);
    let details = chip("details", if s.expanded { "Less" } else { "Details" })
        .role("button")
        .label(if s.expanded { "Hide details" } else { "Show details" })
        .hover_fill(theme::well_hover())
        .no_window_drag()
        .on_press(|s: &mut Panel| s.expanded = !s.expanded);
    let r = row()
        .key("header")
        .w_full()
        .gap(8.0)
        .center_y()
        .window_drag_only()
        .child(dot(color, pulse))
        .child(text(label).font(font::LABEL).color(theme::text()).truncate().shrink())
        .child(el().grow(1.0))
        .child(details);
    match &s.snap.phase {
        p if p.is_busy() => r.child(button("stop", "Stop", false, |s: &mut Panel| s.with_engine(|e| e.stop())).no_window_drag()),
        Phase::Paused { .. } => r.child(button("continue", "Continue", true, |s: &mut Panel| s.with_engine(|e| e.resume())).no_window_drag()),
        _ => r,
    }
}

fn status(s: &Panel) -> (String, Color, bool) {
    let step = s.snap.task.as_ref().and_then(|t| t.active_step().map(|(i, _)| format!(" · {} of {}", i + 1, t.steps.len())));
    match &s.snap.phase {
        Phase::Starting => ("Starting…".into(), theme::text_faint(), true),
        Phase::Idle => ("Ready".into(), theme::success(), false),
        Phase::Thinking => (format!("Thinking{}", step.unwrap_or_default()), theme::accent(), true),
        Phase::Acting => (format!("Working{}", step.unwrap_or_default()), theme::accent(), true),
        Phase::Waiting => ("Waiting for you".into(), theme::warn(), true),
        Phase::Paused { took_over: true } => ("Paused · you have control".into(), theme::warn(), false),
        Phase::Paused { took_over: false } => ("Paused".into(), theme::warn(), false),
        Phase::Offline { .. } => ("Offline".into(), theme::danger(), false),
    }
}

/// Shows the model; a press moves to the next one (restarts the agent session).
pub fn model_chip(s: &Panel) -> El {
    let label = format!("{} · {}", s.snap.provider.label.as_str().max("Claude"), capitalize(&s.model));
    chip("model", &label).role("button").label("Change model").hover_fill(theme::well_hover()).on_press(|s: &mut Panel| {
        let next = MODELS.iter().position(|m| *m == s.model).map_or(1, |i| (i + 1) % MODELS.len());
        s.model = MODELS[next].to_string();
        let model = s.model.clone();
        s.with_engine(|e| e.set_settings(glide_engine::Settings { model, ..e.settings() }));
    })
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}
