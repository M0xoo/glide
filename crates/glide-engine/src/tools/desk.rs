//! observe, screenshot, act.

use super::{guard, parse, talk};
use crate::inner::Inner;
use base64::Engine as _;
use glide_core::{Annotation, FeedKind, Phase, Rect};
use glide_desktop::{format, Action, DesktopError, ObserveOptions, Target};
use glide_mcp::{Content, ToolOutput};
use serde_json::Value;
use std::time::Duration;

/// Screenshots wider than this cost more tokens than they help.
const SCREENSHOT_MAX_WIDTH: u32 = 1440;
/// Let the app react before reading the screen back: until it holds still this long…
const SETTLE_QUIET: Duration = Duration::from_millis(100);
/// After typing, before the next action: until the field holds still this long…
const TYPED_QUIET: Duration = Duration::from_millis(150);
/// …or this long at most.
const TYPED_MAX: Duration = Duration::from_millis(800);
/// …but no longer than this (a page still loading is observed as it is).
const SETTLE_MAX: Duration = Duration::from_millis(600);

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

/// The screen as `observe` would report it, to hand the model with a message instead of
/// leaving it to ask (a round trip, ~1.3 s). Its element ids are good for the next act.
pub fn screen_now(inner: &Inner) -> Option<String> {
    inner.desktop.observe_users_app(&ObserveOptions::default()).ok().map(|o| format::observation(&o))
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
    if let Some((what, risk)) = guard::deletion(&actions) {
        let now = inner.now_ms();
        if !guard::covered(inner.read(|s| s.approved), now, risk) {
            let verdict = talk::go_ahead(inner, what, None, risk);
            if verdict != glide_core::Verdict::Approved {
                return ToolOutput::error(format!("Not done: Glide asked the user “{what}?” first. {}", verdict.for_agent()));
            }
        }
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
    // A look asked for in the batch (`{"do": "observe"}`) is taken even when nothing else ran.
    // Not once the user stopped it: they're about to change the screen, and the look Glide
    // hands over with their "continue" must be the last one (its ids are the ones that hold).
    let stopped = inner.read(|s| s.is_paused());
    if !stopped && ((args["observe_after"].as_bool() != Some(false) && report.ran_any) || parse::wants_observation(args)) {
        inner.desktop.settle(SETTLE_QUIET, SETTLE_MAX);
        match observation(inner, &ObserveOptions::default()) {
            Ok(o) => text = format!("{text}\n\nNow:\n{o}"),
            Err(e) => text = format!("{text}\n\n(Couldn't observe: {e})"),
        }
    }
    let mut out = ToolOutput { is_error: report.failed, ..ToolOutput::text(text) };
    if parse::wants_screenshot(args) {
        out = match screenshot(inner) {
            s if s.is_error => out.with(Content::Text(s.first_text().to_string())),
            s => s.content.into_iter().fold(out, ToolOutput::with),
        };
    }
    out
}

/// Between repeated keys, so the app (a game's slide animation) takes each one.
const KEY_GAP: Duration = Duration::from_millis(110);

/// Press keys the user asked for by voice ("down", "left left up") straight away, without the
/// agent: they go to the app in front, like the user's own keys would.
pub fn press_keys(inner: &Inner, keys: &[&str]) -> Result<(), DesktopError> {
    keys_off_panel(inner);
    let started = std::time::Instant::now();
    let was_paused = inner.read(|s| s.is_paused());
    for (i, key) in keys.iter().enumerate() {
        // The user took over the mouse or keyboard meanwhile: the rest would land under their hands.
        if !was_paused && inner.read(|s| s.is_paused()) {
            break;
        }
        if i > 0 {
            std::thread::sleep(KEY_GAP);
        }
        let action = Action::Key { combo: (*key).to_string() };
        inner.desktop.perform(&action)?;
        if let Some(t) = &inner.trace {
            t.action(&action.describe());
        }
        let now = inner.now_ms();
        inner.update(|s| {
            s.feed.push(FeedKind::Action, action.describe());
            s.arrow_ms = Some(now);
        });
    }
    if let Some(t) = &inner.trace {
        t.tool("keys", &serde_json::json!({ "keys": keys }), started.elapsed().as_millis() as u64, false, "");
    }
    Ok(())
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
        // The user may take over while the preview shows.
        if inner.read(|s| s.is_paused()) {
            report.lines.push(format!("Stopped by the user after {i} of {} actions.", actions.len()));
            report.failed = true;
            break;
        }
        // An app opened while Glide has the keyboard can't come forward either.
        if matches!(action, Action::Type { .. } | Action::Key { .. } | Action::OpenApp { .. }) {
            keys_off_panel(inner);
        }
        let done = match action {
            Action::Type { text } => type_until_paused(inner, text),
            _ => inner.desktop.perform(action),
        };
        match done {
            Ok(note) => {
                if let Some(t) = &inner.trace {
                    t.action(&action.describe());
                }
                report.ran_any = true;
                report.lines.push(format!("{}. {} — {note}", i + 1, action.describe()));
                let pointer = inner.desktop.pointer();
                let arrow = matches!(action, Action::Key { combo } if is_arrow(combo));
                let now = inner.now_ms();
                inner.update(|s| {
                    if arrow {
                        s.arrow_ms = Some(now);
                    }
                    s.feed.push(FeedKind::Action, action.describe());
                    s.stage.cursor = Some(pointer);
                });
                // Typed text lands as the app takes it (a path field completing as it goes): a
                // Return pressed before it has does nothing, and costs the model a round trip.
                if matches!(action, Action::Type { .. }) && i + 1 < actions.len() {
                    inner.desktop.settle(TYPED_QUIET, TYPED_MAX);
                }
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

fn is_arrow(combo: &str) -> bool {
    matches!(combo.trim().to_lowercase().as_str(), "up" | "down" | "left" | "right" | "arrowup" | "arrowdown" | "arrowleft" | "arrowright")
}

/// The user typed their request into Glide's panel, so it may still have the keyboard: make it
/// let go before Glide's own keys go out, or they'd land in Glide's field (and Return would
/// send them as if the user had said them).
fn keys_off_panel(inner: &Inner) {
    let on_glide = || inner.read(|s| s.panel_has_keys) || inner.desktop.keyboard_on_glide();
    let note = |stage: &str| {
        if let Some(t) = &inner.trace {
            t.keys(stage, inner.read(|s| s.panel_has_keys), inner.desktop.keyboard_on_glide());
        }
    };
    if !on_glide() {
        return;
    }
    note("on Glide");
    wait_for_panel_typing(inner);
    if let Some(release) = inner.release_keys.get() {
        release();
        let off = wait_off_glide(&on_glide, 10);
        note("panel hidden and shown");
        if off {
            return;
        }
    }
    // Hiding the panel let go of the key window, but Glide is still the active app (it's in the
    // Dock): hand activation to the app the user was in.
    let handed = inner.desktop.hand_keys_back();
    if handed {
        wait_off_glide(&on_glide, 30);
    }
    note(if handed { "handed to the user's app" } else { "couldn't hand them back" });
}

/// Polls (every 15 ms, `tries` times) until the keyboard is off Glide. Whether it is.
fn wait_off_glide(on_glide: &impl Fn() -> bool, tries: u32) -> bool {
    for _ in 0..tries {
        std::thread::sleep(Duration::from_millis(15));
        if !on_glide() {
            return true;
        }
    }
    !on_glide()
}

/// How long the panel must have been quiet before Glide takes its keyboard away.
const PANEL_TYPING_QUIET_MS: u64 = 1_500;
/// The longest Glide waits for someone typing into the panel.
const PANEL_TYPING_MAX_WAIT: Duration = Duration::from_secs(8);

/// The user is typing into the panel (a correction while Glide works): let them finish first,
/// or the rest of their words would land in the app Glide is driving.
fn wait_for_panel_typing(inner: &Inner) {
    let started = std::time::Instant::now();
    let typing = || inner.read(|s| s.panel_typed_ms.is_some_and(|t| inner.now_ms().saturating_sub(t) < PANEL_TYPING_QUIET_MS));
    while typing() && started.elapsed() < PANEL_TYPING_MAX_WAIT {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Characters typed between checks for the user taking over.
const TYPE_PIECE: usize = 12;

/// Type `text` a piece at a time, stopping as soon as the user takes over (a long text would
/// otherwise keep typing under their hands).
fn type_until_paused(inner: &Inner, text: &str) -> Result<String, DesktopError> {
    let total = text.chars().count();
    let mut typed = 0;
    for piece in pieces(text, TYPE_PIECE) {
        if typed > 0 && inner.read(|s| s.is_paused()) {
            return Err(DesktopError::Failed(format!("the user took over after {typed} of {total} characters")));
        }
        typed += piece.chars().count();
        inner.desktop.perform(&Action::Type { text: piece })?;
    }
    Ok(format!("typed {total} characters"))
}

/// `text` in pieces of about `size` characters, cut only where a new character starts on
/// screen: never inside an emoji sequence (👩‍💻, 🇵🇹, 👍🏽) or between a letter and its accent.
fn pieces(text: &str, size: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let (mut prev, mut flags_in_a_row, mut len) = (None, 0, 0);
    for c in text.chars() {
        flags_in_a_row = if is_flag_half(c) { flags_in_a_row + 1 } else { 0 };
        // The second half of a flag joins the first.
        let joins = joins_previous(c) || prev == Some('\u{200D}') || (flags_in_a_row > 0 && flags_in_a_row % 2 == 0);
        match out.last_mut() {
            Some(last) if joins || len < size => {
                last.push(c);
                len += 1;
            }
            _ => {
                out.push(c.to_string());
                len = 1;
            }
        }
        prev = Some(c);
    }
    out
}

/// Marks that belong to the character before them: joiners, accents, emoji variation and
/// skin-tone modifiers, keycaps, tag characters.
fn joins_previous(c: char) -> bool {
    matches!(c as u32,
        0x200D | 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F | 0xE0100..=0xE01EF)
}

/// Regional indicators: two in a row make one flag.
fn is_flag_half(c: char) -> bool {
    matches!(c as u32, 0x1F1E6..=0x1F1FF)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_pieces_keep_each_character_whole() {
        let text = "Coder 👩‍💻 from 🇵🇹 says 👍🏽 to café";
        let got = pieces(text, 3);
        assert_eq!(got.concat(), text);
        for p in &got {
            let first = p.chars().next().unwrap();
            assert!(!joins_previous(first), "a piece starts with a joining mark: {got:?}");
        }
        assert!(got.iter().any(|p| p.contains("👩\u{200D}💻")), "{got:?}");
        assert!(got.iter().any(|p| p.contains("🇵🇹")), "{got:?}");
        assert!(got.iter().any(|p| p.contains("👍🏽")), "{got:?}");
        assert_eq!(pieces("abcdefghij", 4), ["abcd", "efgh", "ij"]);
    }
}
