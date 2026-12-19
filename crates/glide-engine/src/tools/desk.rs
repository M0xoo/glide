//! observe, screenshot, act.

use super::parse;
use crate::inner::Inner;
use base64::Engine as _;
use glide_core::{Annotation, FeedKind, Phase, Rect};
use glide_desktop::{format, Action, DesktopError, ObserveOptions, Target};
use glide_mcp::{Content, ToolOutput};
use serde_json::Value;
use std::time::Duration;

/// Screenshots wider than this cost more tokens than they help.
const SCREENSHOT_MAX_WIDTH: u32 = 1440;
/// Let the app react before reading the screen back.
const SETTLE: Duration = Duration::from_millis(180);

pub fn observe(inner: &Inner, args: &Value) -> ToolOutput {
    inner.update(|s| s.stage.driving = true);
    let opts = ObserveOptions {
        query: args["query"].as_str().map(str::to_string),
        max_nodes: args["max"].as_u64().map_or(ObserveOptions::default().max_nodes, |m| m.clamp(10, 600) as usize),
        ..Default::default()
    };
    let mut out = match observation(inner, &opts) {
        Ok(text) => ToolOutput::text(text),
        Err(e) => return failure(inner, &e),
    };
    if args["screenshot"].as_bool() == Some(true) {
        out = match screenshot(inner) {
            s if s.is_error => out.with(Content::Text(s.first_text().to_string())),
            s => s.content.into_iter().fold(out, ToolOutput::with),
        };
    }
    out
}

fn observation(inner: &Inner, opts: &ObserveOptions) -> Result<String, DesktopError> {
    inner.desktop.observe(opts).map(|o| format::observation(&o))
}

pub fn screenshot(inner: &Inner) -> ToolOutput {
    match inner.desktop.screenshot(SCREENSHOT_MAX_WIDTH) {
        Ok(shot) => {
            let scale = if (shot.points_per_pixel - 1.0).abs() < 0.01 {
                "1 image pixel = 1 screen point.".to_string()
            } else {
                format!("Multiply image coordinates by {:.3} to get screen points.", shot.points_per_pixel)
            };
            ToolOutput::text(format!("Screenshot {}×{}. {scale}", shot.width, shot.height))
                .with(Content::Image { mime: "image/jpeg", data: base64::engine::general_purpose::STANDARD.encode(&shot.jpeg) })
        }
        Err(e) => failure(inner, &e),
    }
}

pub fn act(inner: &Inner, args: &Value) -> ToolOutput {
    let actions = match parse::actions(args) {
        Ok(a) => a,
        Err(e) => return ToolOutput::error(e),
    };
    if inner.read(|s| s.is_paused()) {
        return ToolOutput::error("Paused by the user. Don't continue; wait for their next message.");
    }
    if actions.iter().any(Action::is_mutating) {
        // The user is talking: let them finish, so what they say lands before Glide acts.
        crate::voice::wait_until_quiet(inner);
        if let Err(words) = inner.update(|s| s.gate.check_action()) {
            return ToolOutput::error(format!(
                "Not done: the user said “{words}” after you planned these actions. Apply it (correction, addition, new task, …), observe if needed, then act."
            ));
        }
    }
    inner.update(|s| {
        s.phase = Phase::Acting;
        s.stage.driving = true;
    });
    let report = run_batch(inner, &actions);
    inner.update(|s| {
        s.stage.target = None;
        if s.phase == Phase::Acting {
            s.phase = Phase::Thinking;
        }
    });
    let mut text = report.lines.join("\n");
    if args["observe_after"].as_bool() != Some(false) && report.ran_any {
        std::thread::sleep(SETTLE);
        match observation(inner, &ObserveOptions::default()) {
            Ok(o) => text = format!("{text}\n\nNow:\n{o}"),
            Err(e) => text = format!("{text}\n\n(Couldn't observe: {e})"),
        }
    }
    ToolOutput { is_error: report.failed, ..ToolOutput::text(text) }
}

struct BatchReport {
    lines: Vec<String>,
    failed: bool,
    ran_any: bool,
}

fn run_batch(inner: &Inner, actions: &[Action]) -> BatchReport {
    let pace = inner.settings().pace.preview_ms();
    let mut report = BatchReport { lines: Vec::new(), failed: false, ran_any: false };
    for (i, action) in actions.iter().enumerate() {
        let (paused, spoke) = inner.read(|s| (s.is_paused(), s.gate.has_pending()));
        if paused {
            report.lines.push(format!("Stopped by the user after {i} of {} actions.", actions.len()));
            report.failed = true;
            break;
        }
        if spoke && action.is_mutating() {
            report.lines.push(format!("Held the remaining {} actions: the user just said something (see above). Re-plan before going on.", actions.len() - i));
            break;
        }
        preview(inner, action, pace);
        match inner.desktop.perform(action) {
            Ok(note) => {
                report.ran_any = true;
                report.lines.push(format!("{}. {} — {note}", i + 1, action.describe()));
                let pointer = inner.desktop.pointer();
                inner.update(|s| {
                    s.feed.push(FeedKind::Action, action.describe());
                    s.stage.cursor = Some(pointer);
                });
            }
            Err(e) => {
                report.lines.push(format!("{}. {} — FAILED: {e}. Stopped here.", i + 1, action.describe()));
                report.failed = true;
                note_permission(inner, &e);
                break;
            }
        }
    }
    report
}

/// Show where the action lands before it happens (the user sees intent, not just effect).
fn preview(inner: &Inner, action: &Action, pace_ms: u64) {
    let Some(target) = action.target() else { return };
    let rect = match target {
        Target::Element(id) => inner.desktop.element_frame(id),
        Target::Point(p) => Some(Rect::around(p, 28.0)),
    };
    let Some(rect) = rect else { return };
    let until_ms = inner.now_ms() + pace_ms + 900;
    inner.update(|s| {
        let id = s.next_id();
        // Ring only: the action itself is about to be visible, a label would just repeat it.
        s.stage.target = Some(Annotation { id, rect, label: String::new(), until_ms });
        s.stage.cursor = Some(rect.center());
    });
    if pace_ms > 0 {
        std::thread::sleep(Duration::from_millis(pace_ms));
    }
}

fn failure(inner: &Inner, e: &DesktopError) -> ToolOutput {
    note_permission(inner, e);
    ToolOutput::error(e.to_string())
}

fn note_permission(inner: &Inner, e: &DesktopError) {
    if let DesktopError::Permission(what) = e {
        let p = inner.desktop.permissions();
        inner.update(|s| {
            s.permissions = p;
            s.feed.push(FeedKind::Error, format!("Glide needs {what}. Open the panel's setup card to grant it."));
        });
    }
}
