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

/// Show the user a message in the panel: the agent decides what's worth telling them.
pub fn tell_user(inner: &Inner, args: &Value) -> ToolOutput {
    let text = args["text"].as_str().unwrap_or_default().trim();
    if text.is_empty() {
        return ToolOutput::error("Nothing to show: pass `text`.");
    }
    inner.update(|s| {
        s.show_reply(text);
        s.last_told = Some(text.to_string());
    });
    ToolOutput::text("Shown to the user.")
}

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

/// The open confirmation's countdown was held (the user's hands moved meanwhile).
fn held(inner: &Inner) -> bool {
    inner.read(|s| s.review.as_ref().is_some_and(|r| matches!(r.review.kind, ReviewKind::Confirm { auto_approve_at_ms: None, .. })))
}

/// Ask the user before `action` and wait: "normal" risk goes ahead after the countdown unless
/// they cancel or put their hands on the mouse or keys (then it waits for a click); "high" waits for an explicit yes.
pub fn go_ahead(inner: &Inner, action: &str, details: Option<&str>, risk: Risk) -> Verdict {
    let countdown = Duration::from_millis(inner.settings().confirm_countdown_ms);
    let auto_approve_at_ms = (risk == Risk::Normal).then(|| inner.now_ms() + countdown.as_millis() as u64);
    let kind = ReviewKind::Confirm { risk, auto_approve_at_ms };
    wait_for_user(inner, kind, action, details, |rx| match risk {
        Risk::Normal => match rx.recv_timeout(countdown) {
            Ok(v) => v,
            // The user took the mouse or keys meanwhile: it waits for their click.
            Err(RecvTimeoutError::Timeout) if held(inner) => rx.recv_timeout(HIGH_RISK_WAIT).unwrap_or(Verdict::TimedOut),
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

/// Ask the user to point at something; answered by their pick (with its elements and a
/// picture), or in words.
pub fn ask_user_to_point(inner: &Inner, args: &Value) -> ToolOutput {
    let Some(question) = args["question"].as_str() else { return ToolOutput::error("ask_user_to_point needs `question`") };
    let verdict = wait_for_user(inner, ReviewKind::Point, question, None, |rx| rx.recv_timeout(QUESTION_WAIT).unwrap_or(Verdict::TimedOut));
    let Verdict::Picked { pick, .. } = &verdict else {
        return ToolOutput::text(match verdict {
            // Stopped or took over: not a no to pointing.
            Verdict::Denied if inner.read(|s| s.is_halted()) => "Paused by the user. Don't continue; wait for their next message.".into(),
            Verdict::Denied => "The user let go without pointing at anything. Don't ask them to point again; ask in words if you must, or go on without it.".into(),
            other => other.for_agent(),
        });
    };
    let picture = super::picture_of(inner, pick);
    // From after the picture: a slow capture mustn't cost the ids.
    let keep_by = std::time::Instant::now() + Duration::from_millis(1500);
    let mut text = verdict.for_agent();
    if let Some(p) = &picture {
        text = format!("{} The image attached shows it (screen @{:.0},{:.0} {:.0}×{:.0}).", text, p.1.x, p.1.y, p.1.w, p.1.h);
    }
    if let Some(screen) = super::screen_now(inner, keep_by, Some(pick)) {
        text = format!("{text}\n\n[Screen now] Current: its ids are good for your next act.\n{screen}");
    }
    let out = ToolOutput::text(text);
    match picture {
        Some((jpeg, _)) => out.with(glide_mcp::Content::Image { mime: "image/jpeg", data: jpeg }),
        None => out,
    }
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
        ReviewKind::Ask { .. } | ReviewKind::Point => None,
    };
    // Asked by a turn the user has stopped, on its way when they did: it doesn't reopen anything.
    if inner.read(|s| s.is_halted()) {
        return Verdict::Denied;
    }
    let (tx, rx) = channel();
    let point = kind == ReviewKind::Point;
    let id = inner.update(|s| {
        s.close_review(Verdict::Denied);
        // Asked to point, the mouse is the user's until Glide's next action takes it back
        // (moving it there and away again isn't taking over).
        if point {
            s.stage.driving = false;
        }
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
            Verdict::Picked { .. } => "Pointed",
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

/// Put a hard question to a stronger model while the agent goes on.
pub fn ask_expert(inner: &Arc<Inner>, args: &Value) -> ToolOutput {
    let Some(question) = args["question"].as_str().map(str::trim).filter(|q| !q.is_empty()) else {
        return ToolOutput::error("ask_expert needs a `question`");
    };
    match background::ask_expert(inner, question, args["context"].as_str()) {
        Ok(model) => ToolOutput::text(format!("{model} is on it. {}", crate::prompts::EXPERT_ASKED)),
        Err(e) => ToolOutput::error(e),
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

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::{Pick, Point};
    use glide_desktop::{DesktopError, Node, Observation, Screenshot};
    use glide_mcp::Content;

    /// A screen with one button at 100,100 (40×20) whose area pictures are three bytes.
    struct Screen;

    impl glide_desktop::Desktop for Screen {
        fn permissions(&self) -> glide_core::Permissions {
            Default::default()
        }
        fn request_permissions(&self) {}
        fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<Observation, DesktopError> {
            let save = Node { id: 7, role: "Button".into(), label: "Save".into(), value: None, frame: Rect::new(100.0, 100.0, 40.0, 20.0), enabled: true, focused: false };
            Ok(Observation { app: "Notes".into(), nodes: vec![save], ..Default::default() })
        }
        fn screenshot(&self, _: u32) -> Result<Screenshot, DesktopError> {
            Err(DesktopError::Failed("no".into()))
        }
        fn screenshot_area(&self, area: Rect, _: u32) -> Result<Screenshot, DesktopError> {
            Ok(Screenshot { jpeg: vec![1, 2, 3], width: area.w as u32, height: area.h as u32, points_per_pixel: 1.0 })
        }
        fn element_frame(&self, _: glide_desktop::ElementId) -> Option<Rect> {
            None
        }
        fn perform(&self, _: &glide_desktop::Action) -> Result<String, DesktopError> {
            Err(DesktopError::Failed("no".into()))
        }
        fn pointer(&self) -> Point {
            Point::default()
        }
        fn screen(&self) -> Rect {
            Rect::new(0.0, 0.0, 1440.0, 900.0)
        }
        fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), DesktopError> {
            Ok(())
        }
    }

    /// Ask to point, let `user` act once the request is open, and return the tool's output.
    fn ask(user: impl FnOnce(&mut crate::state::State)) -> (ToolOutput, Arc<Inner>) {
        let inner = Arc::new(Inner::new(Arc::new(Screen), Default::default(), crate::testing::own_dir()));
        let asking = inner.clone();
        let call = std::thread::spawn(move || ask_user_to_point(&asking, &serde_json::json!({ "question": "Which button?" })));
        let started = std::time::Instant::now();
        while !inner.read(|s| s.asked_to_point()) {
            assert!(started.elapsed() < Duration::from_secs(3), "the request never opened");
            std::thread::sleep(Duration::from_millis(5));
        }
        inner.update(user);
        (call.join().unwrap(), inner)
    }

    fn text_of(out: &ToolOutput) -> String {
        out.content.iter().filter_map(|c| if let Content::Text(t) = c { Some(t.as_str()) } else { None }).collect()
    }

    #[test]
    fn what_the_agent_tells_the_user_shows_in_the_panel() {
        let inner = Arc::new(Inner::new(Arc::new(Screen), Default::default(), crate::testing::own_dir()));
        let out = tell_user(&inner, &serde_json::json!({ "text": "  It announces **fx v0.0.21**.  " }));
        assert!(!out.is_error);
        assert_eq!(inner.read(|s| s.reply.as_ref().map(|r| r.text.clone())).as_deref(), Some("It announces **fx v0.0.21**."));
        assert!(tell_user(&inner, &serde_json::json!({ "text": " " })).is_error, "nothing to show");
    }

    #[test]
    fn a_pick_answers_with_its_place_elements_and_picture() {
        let (out, inner) = ask(|s| {
            s.picked(Pick::Area(Rect::new(90.0, 90.0, 80.0, 40.0)));
        });
        let text = text_of(&out);
        assert!(text.contains("[Picked] The user selected an area of the screen, @90,90 80×40"), "{text}");
        assert!(text.contains("Picked elements: [7]"), "{text}");
        assert!(out.content.iter().any(|c| matches!(c, Content::Image { data, .. } if data == "AQID")));
        assert_eq!(inner.read(|s| s.stage.picked), Some(Pick::Area(Rect::new(90.0, 90.0, 80.0, 40.0))), "ringed");
        assert!(inner.read(|s| s.pick_sent), "an answer, not kept for the next message");
    }

    #[test]
    fn moving_the_mouse_to_point_when_asked_isnt_taking_over() {
        // Glide clicked something earlier in the turn, then asked the user to point: they move
        // the mouse to the thing (before the picker is up) and away again after picking.
        let inner = Arc::new(Inner::new(Arc::new(Screen), Default::default(), crate::testing::own_dir()));
        inner.update(|s| {
            s.phase = glide_core::Phase::Acting;
            s.stage.driving = true;
            s.stage.cursor = Some(Point { x: 10.0, y: 10.0 });
        });
        let asking = inner.clone();
        let call = std::thread::spawn(move || ask_user_to_point(&asking, &serde_json::json!({ "question": "Which button?" })));
        let started = std::time::Instant::now();
        while !inner.read(|s| s.asked_to_point()) {
            assert!(started.elapsed() < Duration::from_secs(3), "the request never opened");
            std::thread::sleep(Duration::from_millis(5));
        }
        let far = glide_desktop::UserSignal::Pointer(Point { x: 600.0, y: 400.0 });
        crate::takeover::on_signal(&inner, far);
        assert!(inner.read(|s| s.asked_to_point()), "still asking, not paused");
        inner.update(|s| s.picked(Pick::Point(Point { x: 120.0, y: 110.0 })));
        call.join().unwrap();
        crate::takeover::on_signal(&inner, glide_desktop::UserSignal::Pointer(Point { x: 900.0, y: 700.0 }));
        assert_eq!(inner.read(|s| s.phase.clone()), glide_core::Phase::Thinking, "the agent goes on");
    }

    #[test]
    fn letting_go_is_a_no_not_a_retry() {
        let (out, _) = ask(|s| s.pick_cancelled());
        assert!(text_of(&out).contains("Don't ask them to point again"), "{}", text_of(&out));
        assert!(!out.content.iter().any(|c| matches!(c, Content::Image { .. })));
    }

    #[test]
    fn stopping_while_asked_to_point_is_a_pause_not_a_no() {
        let (out, _) = ask(|s| {
            s.phase = Phase::Paused { took_over: false };
            s.close_review(Verdict::Denied);
        });
        let text = text_of(&out);
        assert!(text.starts_with("Paused by the user"), "{text}");
        assert!(!text.contains("Don't ask them to point again"), "{text}");
    }

    #[test]
    fn words_answer_it_too() {
        let (out, _) = ask(|s| s.close_review(Verdict::Answer("the blue one".into())));
        assert_eq!(text_of(&out), "The user answered: the blue one");
    }

    #[test]
    fn a_pick_with_nothing_asked_waits_for_the_next_message() {
        let mut s = crate::state::State::default();
        s.picked(Pick::Point(Point { x: 1.0, y: 2.0 }));
        assert!(!s.pick_sent);
    }
}
