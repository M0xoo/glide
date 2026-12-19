//! annotate, confirm, ask_user, spawn_background: talking to the user and delegating.

use crate::background;
use crate::inner::Inner;
use crate::state::PendingReview;
use glide_core::{Annotation, FeedKind, Phase, Rect, Review, ReviewKind, Risk, Verdict};
use glide_mcp::ToolOutput;
use serde_json::Value;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

const HIGH_RISK_WAIT: Duration = Duration::from_secs(180);
const QUESTION_WAIT: Duration = Duration::from_secs(300);

pub fn annotate(inner: &Inner, args: &Value) -> ToolOutput {
    let seconds = args["seconds"].as_f64().unwrap_or(5.0).clamp(1.0, 30.0);
    let until_ms = inner.now_ms() + (seconds * 1000.0) as u64;
    let marks: Vec<(Rect, String)> = args["marks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            let rect = match m["id"].as_u64() {
                Some(id) => inner.desktop.element_frame(id as u32)?,
                None => {
                    let (x, y) = (m["x"].as_f64()?, m["y"].as_f64()?);
                    let (w, h) = (m["w"].as_f64().unwrap_or(0.0), m["h"].as_f64().unwrap_or(0.0));
                    if w > 0.0 && h > 0.0 { Rect::new(x, y, w, h) } else { Rect::around(glide_core::Point { x, y }, 36.0) }
                }
            };
            Some((rect, m["label"].as_str().unwrap_or_default().to_string()))
        })
        .collect();
    if marks.is_empty() {
        return ToolOutput::error("No marks drawn: give element ids from the latest observation, or x/y points.");
    }
    let n = marks.len();
    inner.update(|s| {
        // One set of marks at a time: new ones replace the old.
        s.stage.annotations.clear();
        for (rect, label) in marks {
            let id = s.next_id();
            s.stage.annotations.push(Annotation { id, rect, label, until_ms });
        }
    });
    ToolOutput::text(format!("Showing {n} mark(s) for {seconds:.0}s."))
}

pub fn confirm(inner: &Inner, args: &Value) -> ToolOutput {
    let Some(action) = args["action"].as_str() else { return ToolOutput::error("confirm needs `action`") };
    let risk = Risk::parse(args["risk"].as_str().unwrap_or("high"));
    ToolOutput::text(go_ahead(inner, action, args["details"].as_str(), risk).for_agent())
}

/// Ask the user before `action` and wait: "normal" risk goes ahead after the countdown unless
/// they cancel; "high" waits for an explicit yes.
pub fn go_ahead(inner: &Inner, action: &str, details: Option<&str>, risk: Risk) -> Verdict {
    let countdown = Duration::from_millis(inner.settings().confirm_countdown_ms);
    let auto_approve_at_ms = (risk == Risk::Normal).then(|| inner.now_ms() + countdown.as_millis() as u64);
    let kind = ReviewKind::Confirm { risk, auto_approve_at_ms };
    wait_for_user(inner, kind, action, details, |rx| match risk {
        Risk::Normal => match rx.recv_timeout(countdown) {
            Ok(v) => v,
            Err(RecvTimeoutError::Timeout) => Verdict::Approved,
            Err(RecvTimeoutError::Disconnected) => Verdict::Denied,
        },
        Risk::High => rx.recv_timeout(HIGH_RISK_WAIT).unwrap_or(Verdict::TimedOut),
    })
}

pub fn ask_user(inner: &Inner, args: &Value) -> ToolOutput {
    let Some(question) = args["question"].as_str() else { return ToolOutput::error("ask_user needs `question`") };
    let options = args["options"].as_array().map(|o| o.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    ToolOutput::text(wait_for_user(inner, ReviewKind::Ask { options }, question, None, |rx| rx.recv_timeout(QUESTION_WAIT).unwrap_or(Verdict::TimedOut)).for_agent())
}

/// Open a review, block this tool call until `wait` returns, then close it.
fn wait_for_user(
    inner: &Inner,
    kind: ReviewKind,
    prompt: &str,
    detail: Option<&str>,
    wait: impl FnOnce(&std::sync::mpsc::Receiver<Verdict>) -> Verdict,
) -> Verdict {
    let confirmed = match &kind {
        ReviewKind::Confirm { risk, .. } => Some(*risk),
        ReviewKind::Ask { .. } => None,
    };
    let (tx, rx) = channel();
    let id = inner.update(|s| {
        s.close_review(Verdict::Denied);
        // The question opens in the panel, in full, until it's answered (a caption would time
        // out while the question is still open).
        let id = s.next_id();
        s.review = Some(PendingReview { review: Review { id, kind, prompt: prompt.into(), detail: detail.map(Into::into) }, reply: tx });
        s.phase = Phase::Waiting;
        id
    });
    let verdict = wait(&rx);
    let now = inner.now_ms();
    inner.update(|s| {
        if s.review.as_ref().is_some_and(|r| r.review.id == id) {
            s.review = None;
        }
        if s.phase == Phase::Waiting {
            s.phase = Phase::Thinking;
        }
        let note = match &verdict {
            Verdict::Approved => "Approved",
            Verdict::Denied => "Declined",
            Verdict::Answer(_) => "Answered",
            Verdict::TimedOut => "No answer",
        };
        s.feed.push(FeedKind::Route, format!("{note}: {prompt}"));
        if let (Some(risk), Verdict::Approved) = (confirmed, &verdict) {
            s.approved = Some((now, risk));
        }
    });
    verdict
}

pub fn spawn_background(inner: &Arc<Inner>, args: &Value) -> ToolOutput {
    let (Some(title), Some(instructions)) = (args["title"].as_str(), args["instructions"].as_str()) else {
        return ToolOutput::error("spawn_background needs `title` and `instructions`");
    };
    match background::spawn(inner, title, instructions) {
        Ok(id) => ToolOutput::text(format!("Started background task #{id} “{title}”. Its result will reach you; keep working.")),
        Err(e) => ToolOutput::error(format!("Couldn't start it: {e}")),
    }
}

/// Keep a fact about the user for the sessions after this one (`profile.md`).
pub fn remember(inner: &Inner, args: &Value) -> ToolOutput {
    use glide_core::profile::Remembered;
    let fact = args["fact"].as_str();
    let replaces = args["replaces"].as_str();
    if fact.is_none_or(|f| f.trim().is_empty()) && replaces.is_none_or(|r| r.trim().is_empty()) {
        return ToolOutput::error("remember needs a fact (or replaces, to forget one)");
    }
    let done = crate::profile::remember(&inner.support_dir, fact, replaces);
    if let Some(t) = &inner.trace {
        t.voice("remember", Some(&format!("{done:?}")), None);
    }
    match done {
        Remembered::Added => ToolOutput::text("Kept for next time."),
        Remembered::Replaced(old) => ToolOutput::text(format!("Kept, in place of “{old}”.")),
        Remembered::Known => ToolOutput::text("Already known."),
        Remembered::Forgotten(old) => ToolOutput::text(format!("Forgotten: “{old}”.")),
        Remembered::NoMatch if fact.is_some() => ToolOutput::text("Kept. Nothing matched `replaces`: pass the old fact's exact text to drop it."),
        Remembered::NoMatch => ToolOutput::error("Nothing kept matches `replaces`: pass the fact's exact text."),
        Remembered::Rejected(why) => ToolOutput::error(format!("Not kept: {why}.")),
    }
}
