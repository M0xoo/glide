//! observe, screenshot, act.

use super::{guard, parse, talk};
use crate::inner::Inner;
use crate::state::State;
use base64::Engine as _;
use glide_core::quick::Quick;
use glide_core::{Annotation, FeedKind, Phase, Point, Rect};
use glide_desktop::{format, Action, DesktopError, ObserveOptions, Target};
use glide_mcp::{Content, ToolOutput};
use serde_json::Value;
use std::time::Duration;

/// While a watch runs, a batch of only waits this long or longer is waiting for the watch.
const LONG_WAIT_MS: u64 = 5_000;
/// Screenshots wider than this cost more tokens than they help.
pub(super) const SCREENSHOT_MAX_WIDTH: u32 = 1440;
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
/// A picture of what the user picked (JPEG, base64) and the part of the screen it shows.
pub fn picture_of(inner: &Inner, pick: &glide_core::Pick) -> Option<(String, Rect)> {
    let screen = inner.desktop.display_at(pick.ring().center());
    let crop = pick.crop(screen);
    let shot = inner.desktop.screenshot_area(crop, PICTURE_MAX_WIDTH).ok()?;
    Some((base64::engine::general_purpose::STANDARD.encode(&shot.jpeg), crop))
}

/// A picture of a pick is sharp enough to read small text at this width, and costs ~1.6k tokens
/// at most.
pub const PICTURE_MAX_WIDTH: u32 = 1024;

/// The user's app as it is now, for a message; with the elements they picked, if they did.
pub fn screen_now(inner: &Inner, keep_by: std::time::Instant, pick: Option<&glide_core::Pick>) -> Option<String> {
    let o = inner.desktop.observe_users_app(&ObserveOptions::default(), keep_by).ok()?;
    let mut text = format::observation(&o);
    if let Some(line) = pick.and_then(|p| format::picked(&o, p)) {
        text.push_str(&line);
        text.push('\n');
    }
    Some(text)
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
    super::look::let_finish(inner);
    // Actions run as the model wrote them (see `early`): this call runs only the rest.
    let early = super::early::take(inner).filter(|d| !d.ran.is_empty());
    let actions = match parse::actions(args) {
        Ok(a) => a,
        Err(e) => {
            return match early {
                Some(d) => ToolOutput::error(format!("{}\n{e}", d.report.lines.join("\n"))),
                None => ToolOutput::error(e),
            }
        }
    };
    // Waiting on a watch by waiting is what the watch is there to spare (and keeps the turn
    // open for nothing): its result comes as a message.
    let watching: Vec<u64> = inner.watches.lock().unwrap_or_else(|p| p.into_inner()).keys().copied().collect();
    let waits: Option<u64> = actions.iter().map(|a| if let Action::Wait { ms } = a { Some(*ms) } else { None }).sum();
    // A page load's wait (a second or two) in other work is fine; minutes of waiting are for the watch.
    if !watching.is_empty() && waits.is_some_and(|ms| ms >= LONG_WAIT_MS) {
        return ToolOutput::error(format!(
            "Not waited: watch #{} is running, and its result comes to you as a message. End your turn now (or do other work).",
            watching.iter().map(u64::to_string).collect::<Vec<_>>().join(", #")
        ));
    }
    let report = match early {
        None => match run_checked(inner, &actions) {
            Ok(r) => r,
            Err(e) => return ToolOutput::error(e),
        },
        Some(d) => with_early(inner, &actions, d),
    };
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

/// The batch's report when its first actions ran as the model wrote them: theirs, then the
/// rest's (run now, with the usual checks).
fn with_early(inner: &Inner, actions: &[Action], d: super::early::Done) -> BatchReport {
    let mut report = d.report;
    if !actions.starts_with(&d.ran) {
        // Can't happen with one call written once; if it does, nothing more is run on a guess.
        report.lines.push("The call as sent differs from what was run while you wrote it: nothing more was run. Observe, then go on.".into());
        report.failed = true;
        return report;
    }
    let rest = &actions[d.ran.len()..];
    if report.failed || rest.is_empty() {
        return report;
    }
    match run_checked_from(inner, rest, d.ran.len()) {
        Ok(r) => {
            report.lines.extend(r.lines);
            report.failed = r.failed;
            report.ran_any |= r.ran_any;
        }
        Err(e) => {
            report.lines.push(e);
            report.failed = true;
        }
    }
    report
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

/// Open `app` for the user straight away, without the agent ("open Chrome"), the way `act`
/// would. `Ok`: what happened; `Err`: why it didn't.
pub fn open_app_now(inner: &Inner, app: &str) -> Result<String, String> {
    // They may have gone elsewhere while Glide held still for them to finish talking, and ⌘W is
    // the window in most apps: looked at once more, right before.
    let still = |i: &Inner| glide_core::quick::quick(app).is_none_or(|q| crate::route::can_do(i, q));
    let report = run_checked_if(inner, &[to_open(inner, app)], 0, &still)?;
    let text = report.lines.join("\n");
    if report.failed || !report.ran_any { Err(text) } else { Ok(text) }
}

/// How far "scroll down" goes (points): most of a laptop's window, some lines still in view.
const SCROLL: f64 = 600.0;

/// The top of a window that isn't its page: tabs, address, toolbar.
const TOOLBAR: f64 = 100.0;

/// Where the pointer has to go to scroll the window in front: its middle. `None`: it's on the
/// page already (or there's no telling), and what's under it scrolls.
pub(crate) fn scroll_at(inner: &Inner) -> Option<Point> {
    let w = inner.desktop.front_frame()?;
    let p = inner.desktop.pointer();
    let on_page = p.x >= w.x && p.x < w.x + w.w && p.y >= w.y + TOOLBAR.min(w.h / 2.0) && p.y < w.y + w.h;
    (!on_page).then(|| Point { x: w.x + w.w / 2.0, y: w.y + w.h / 2.0 })
}

/// Opens an app, or a web address (`glide_core::open_app::site`), or does something quick
/// (`glide_core::quick`).
fn to_open(inner: &Inner, name: &str) -> Action {
    match glide_core::quick::quick(name) {
        Some(Quick::ScrollDown) => return Action::Scroll { at: scroll_at(inner).map(Target::Point), dx: 0.0, dy: SCROLL },
        Some(Quick::ScrollUp) => return Action::Scroll { at: scroll_at(inner).map(Target::Point), dx: 0.0, dy: -SCROLL },
        Some(Quick::CloseTab) => return Action::Key { combo: "cmd+w".into() },
        None => {}
    }
    if glide_core::open_app::is_site(name) && !inner.desktop.app_names().iter().any(|a| a == name) { Action::OpenUrl { url: name.to_string() } } else { Action::OpenApp { name: name.to_string() } }
}

/// [`open_app_now`] while the user goes on talking: it's what they just asked for, so it doesn't
/// wait for them to finish.
pub fn open_app_talking(inner: &Inner, app: &str) -> Result<String, String> {
    if inner.read(|s| s.is_paused()) {
        return Err("Paused by the user.".into());
    }
    // Closing is never done on words that may go on.
    if glide_core::quick::quick(app).is_some_and(|q| q == Quick::CloseTab || !crate::route::can_do(inner, q)) {
        return Err("Not done while they talk.".into());
    }
    inner.update(|s| s.stage.driving = true);
    let report = run_batch(inner, &[to_open(inner, app)], 0, State::is_paused);
    let text = report.lines.join("\n");
    if report.failed || !report.ran_any { Err(text) } else { Ok(text) }
}

/// Runs actions the way `act` does: not while the user has taken over, deletions asked about
/// first, held while the user is talking or just said something. Puts the phase back as it
/// was, so a watch's script run while the agent is idle leaves it idle.
pub(crate) fn run_checked(inner: &Inner, actions: &[Action]) -> Result<BatchReport, String> {
    run_checked_from(inner, actions, 0)
}

/// [`run_checked`], for the rest of a batch whose first `first` actions already ran.
pub(crate) fn run_checked_from(inner: &Inner, actions: &[Action], first: usize) -> Result<BatchReport, String> {
    run_checked_if(inner, actions, first, &|_| true)
}

/// [`run_checked_from`], if `still` says so once nothing else has to be waited for.
fn run_checked_if(inner: &Inner, actions: &[Action], first: usize, still: &dyn Fn(&Inner) -> bool) -> Result<BatchReport, String> {
    if inner.read(|s| s.is_halted()) {
        return Err("Paused by the user. Don't continue; wait for their next message.".into());
    }
    if let Some((what, risk)) = guard::deletion(actions) {
        let now = inner.now_ms();
        if !guard::covered(inner.read(|s| s.approved), now, risk) {
            let verdict = talk::go_ahead(inner, &what, None, risk);
            if verdict != glide_core::Verdict::Approved {
                return Err(format!("Not done: Glide asked the user “{what}?” first. {}", verdict.for_agent()));
            }
        }
    }
    if actions.iter().any(Action::is_mutating) {
        // The user is talking: let them finish, so what they say lands before Glide acts.
        crate::voice::wait_until_quiet(inner);
        if let Err(words) = inner.update(|s| s.gate.check_action()) {
            return Err(format!(
                "Not done: the user said “{words}” after you planned these actions. Apply it (correction, addition, new task, …), observe if needed, then act."
            ));
        }
    }
    if !still(inner) {
        return Err("Not done: something else is in front now.".into());
    }
    inner.update(|s| {
        s.phase = Phase::Acting;
        s.stage.driving = true;
    });
    let report = run_batch(inner, actions, first, State::is_halted);
    inner.update(|s| {
        s.stage.target = None;
        if s.phase == Phase::Acting {
            s.phase = Phase::Thinking;
        }
    });
    Ok(report)
}

/// The user must have left the mouse and keys alone this long before a script runs.
const SCRIPT_USER_QUIET_MS: u64 = 1_500;

/// Runs a watch's `then` script. Only while Glide is idle: the agent's own work and the user's
/// hands come first, so a script never runs mid-task, right after the user moved or typed, or
/// with words the user said still unread. Never anything that deletes (that's asked first, and
/// no one is there to ask). It stops the moment the user moves, types or asks Glide
/// something, and leaves the phase and the user's words alone.
pub(crate) fn run_script(inner: &Inner, actions: &[Action]) -> Result<BatchReport, Refused> {
    if let Some((what, _)) = guard::deletion(actions) {
        return Err(Refused::Never(format!("Not run: a script can't delete (“{what}”) without the user's OK.")));
    }
    let now = inner.now_ms();
    inner
        .update(|s| {
            if s.phase != Phase::Idle || s.scripting {
                return Err("Glide was busy with a task");
            }
            if s.gate.has_pending() {
                return Err("the user had just said something");
            }
            if crate::voice::user_talking(s, now) {
                return Err("the user was talking");
            }
            if s.user_input_ms.is_some_and(|t| now.saturating_sub(t) < SCRIPT_USER_QUIET_MS) {
                return Err("the user was using the mouse or keyboard");
            }
            s.scripting = true;
            s.script_interrupted = false;
            Ok(())
        })
        .map_err(|why| Refused::Now(why.to_string()))?;
    let report = run_batch(inner, actions, 0, |s| s.is_paused() || s.script_interrupted || s.phase != Phase::Idle);
    inner.update(|s| {
        s.scripting = false;
        s.stage.target = None;
    });
    Ok(report)
}

/// Why a script didn't run.
#[derive(Debug)]
pub(crate) enum Refused {
    /// Not now (Glide busy, the user active): it may run in a moment.
    Now(String),
    /// Never, as written.
    Never(String),
}

#[derive(Default)]
pub(crate) struct BatchReport {
    pub lines: Vec<String>,
    pub failed: bool,
    pub ran_any: bool,
}

/// Runs actions in order until one fails or `stopped` says the user took over. `first`: the
/// number of the batch's actions already run (early, as the model wrote them), for the report.
fn run_batch(inner: &Inner, actions: &[Action], first: usize, stopped: impl Fn(&State) -> bool) -> BatchReport {
    let pace = inner.settings().pace.preview_ms();
    let mut report = BatchReport::default();
    let total = first + actions.len();
    for (i, action) in actions.iter().enumerate() {
        let (paused, spoke) = inner.read(|s| (stopped(s), s.gate.has_pending()));
        if paused {
            report.lines.push(format!("Stopped by the user after {} of {total} actions.", first + i));
            report.failed = true;
            break;
        }
        if spoke && action.is_mutating() {
            report.lines.push(format!("Held the remaining {} actions: the user just said something (see above). Re-plan before going on.", actions.len() - i));
            break;
        }
        let prev = if i > 0 { actions.get(i - 1) } else { None };
        if !run_one(inner, action, first + i, prev, i + 1 < actions.len(), &stopped, pace, &mut report) {
            break;
        }
    }
    report
}

/// One action, the way a batch runs it: shown first, the keyboard off Glide's panel, typing
/// stopped by a takeover. `n`: its place in the batch (from 0); `prev`: the action before it;
/// `more`: others follow. Whether to go on.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_one(
    inner: &Inner,
    action: &Action,
    n: usize,
    prev: Option<&Action>,
    more: bool,
    stopped: &impl Fn(&State) -> bool,
    pace: u64,
    report: &mut BatchReport,
) -> bool {
    preview(inner, action, pace);
    // The user may take over while the preview shows.
    if inner.read(stopped) {
        report.lines.push(format!("Stopped by the user after {n} actions."));
        report.failed = true;
        return false;
    }
    // Keys must land in the user's app, not Glide's panel. An app being opened takes the
    // keyboard itself once the panel lets go: handing it to the app in front first only
    // costs time (~0.6 s), so the panel just lets go.
    match action {
        Action::Type { .. } | Action::Key { .. } => keys_off_panel(inner),
        Action::OpenApp { .. } => panel_lets_go(inner),
        _ => {}
    }
    // A click on another app's window brings it forward only once that app has taken the
    // mouse-down: keys sent right behind it would land in the app that was in front.
    if matches!(action, Action::Type { .. } | Action::Key { .. }) && matches!(prev, Some(Action::Click { .. })) {
        std::thread::sleep(KEYS_AFTER_CLICK);
    }
    let done = match action {
        Action::Type { text } => type_until_stopped(inner, text, stopped),
        _ => inner.desktop.perform(action).inspect(|_| crate::places::went(inner, action)),
    };
    match done {
        Ok(note) => {
            if let Some(t) = &inner.trace {
                t.action(&action.describe());
            }
            report.ran_any = true;
            report.lines.push(format!("{}. {} — {note}", n + 1, action.describe()));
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
            if matches!(action, Action::Type { .. }) && more {
                inner.desktop.settle(TYPED_QUIET, TYPED_MAX);
            }
            true
        }
        Err(e) => {
            report.lines.push(format!("{}. {} — FAILED: {e}. Stopped here.", n + 1, action.describe()));
            report.failed = true;
            note_permission(inner, &e);
            false
        }
    }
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
            t.keys(stage, inner.read(|s| s.panel_has_keys), inner.desktop.keyboard_on_glide(), &inner.desktop.keys_whereabouts());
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

/// The panel lets go of the keyboard (hidden and shown again), without handing it to the app
/// in front: for an app about to be opened, which comes forward with it.
fn panel_lets_go(inner: &Inner) {
    if !inner.read(|s| s.panel_has_keys) {
        return;
    }
    wait_for_panel_typing(inner);
    if let Some(release) = inner.release_keys.get() {
        release();
        wait_off_glide(&|| inner.read(|s| s.panel_has_keys), 10);
    }
    if let Some(t) = &inner.trace {
        t.keys("panel let go (opening an app)", inner.read(|s| s.panel_has_keys), inner.desktop.keyboard_on_glide(), &inner.desktop.keys_whereabouts());
    }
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

/// The wait between a click and keys right behind it.
const KEYS_AFTER_CLICK: Duration = Duration::from_millis(30);

/// Characters typed between checks for the user taking over.
const TYPE_PIECE: usize = 12;

/// Type `text` a piece at a time, stopping as soon as the user takes over (a long text would
/// otherwise keep typing under their hands) or `stopped` says so.
fn type_until_stopped(inner: &Inner, text: &str, stopped: &impl Fn(&State) -> bool) -> Result<String, DesktopError> {
    let total = text.chars().count();
    let mut typed = 0;
    for piece in glide_core::text::pieces(text, TYPE_PIECE) {
        if typed > 0 && inner.read(stopped) {
            return Err(DesktopError::Failed(format!("the user took over after {typed} of {total} characters")));
        }
        typed += piece.chars().count();
        inner.desktop.perform(&Action::Type { text: piece })?;
    }
    Ok(format!("typed {total} characters"))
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
mod quick_tests {
    use super::*;
    use glide_core::Point;
    use std::sync::{Arc, Mutex};

    /// A Mac with one window in front, whose app and pointer the test moves.
    struct Front {
        app: Mutex<&'static str>,
        pointer: Mutex<Point>,
        did: Mutex<Vec<Action>>,
    }

    impl glide_desktop::Desktop for Front {
        fn permissions(&self) -> glide_core::Permissions {
            glide_core::Permissions { accessibility: true, screen_recording: true }
        }
        fn request_permissions(&self) {}
        fn observe(&self, _: &ObserveOptions) -> Result<glide_desktop::Observation, DesktopError> {
            Err(DesktopError::Failed("no".into()))
        }
        fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, DesktopError> {
            Err(DesktopError::Failed("no".into()))
        }
        fn element_frame(&self, _: glide_desktop::ElementId) -> Option<Rect> {
            None
        }
        fn perform(&self, a: &Action) -> Result<String, DesktopError> {
            self.did.lock().unwrap().push(a.clone());
            Ok("done".into())
        }
        fn pointer(&self) -> Point {
            *self.pointer.lock().unwrap()
        }
        fn screen(&self) -> Rect {
            Rect { x: 0.0, y: 0.0, w: 1000.0, h: 800.0 }
        }
        fn front(&self) -> Option<(String, Option<String>)> {
            Some((self.app.lock().unwrap().to_string(), None))
        }
        fn front_frame(&self) -> Option<Rect> {
            Some(Rect { x: 100.0, y: 0.0, w: 600.0, h: 800.0 })
        }
        fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), DesktopError> {
            Ok(())
        }
    }

    fn at(app: &'static str, x: f64, y: f64) -> (Arc<Front>, Inner) {
        let desk = Arc::new(Front { app: Mutex::new(app), pointer: Mutex::new(Point { x, y }), did: Default::default() });
        (desk.clone(), Inner::new(desk, Default::default(), crate::testing::own_dir()))
    }

    fn keys(d: &Front) -> usize {
        d.did.lock().unwrap().iter().filter(|a| matches!(a, Action::Key { .. })).count()
    }

    #[test]
    fn a_tab_is_closed_only_in_the_browser_still_in_front() {
        let (desk, inner) = at("Google Chrome", 300.0, 400.0);
        let what = crate::route::app_to_open(&inner, "Close this tab.").expect("a browser is in front");
        open_app_now(&inner, &what).unwrap();
        assert_eq!(keys(&desk), 1);
        // They went to the terminal while Glide waited: ⌘W would be its window.
        *desk.app.lock().unwrap() = "Terminal";
        assert!(open_app_now(&inner, &what).is_err());
        assert_eq!(crate::route::app_to_open(&inner, "Close this tab."), None);
        assert_eq!(keys(&desk), 1);
    }

    #[test]
    fn nothing_is_closed_while_they_talk() {
        let (desk, inner) = at("Google Chrome", 300.0, 400.0);
        assert!(open_app_talking(&inner, "close this tab").is_err());
        assert_eq!(keys(&desk), 0);
    }

    #[test]
    fn scrolling_goes_to_the_page_not_the_toolbar() {
        for (x, y, moved) in [(300.0, 400.0, false), (300.0, 40.0, true), (900.0, 400.0, true)] {
            let (desk, inner) = at("Safari", x, y);
            open_app_now(&inner, "scroll down").unwrap();
            let did = desk.did.lock().unwrap();
            let Some(Action::Scroll { at, dy, .. }) = did.last() else { panic!("{did:?}") };
            assert!(*dy > 0.0 && at.is_some() == moved, "pointer {x},{y}: {at:?}");
        }
    }
}
