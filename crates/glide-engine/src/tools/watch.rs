//! `watch`: follow a window over time (a video, a build, a page that's loading) on this Mac,
//! and wake the agent only when it matters: when the condition holds, or with a short
//! timeline at the end. Frames aren't sent; text read on screen and speech heard are, and a
//! picture of a scene only when the agent asks (`watch_frames`). A `then` script runs the
//! moment the condition holds, without a round trip to the model.

use super::{desk, parse};
use crate::inner::Inner;
use base64::Engine as _;
use glide_core::{BgStatus, BgTask, FeedKind};
use glide_desktop::Action;
use glide_mcp::{Content, ToolOutput};
use glide_core::Rect;
use glide_watch::{Ended, Hit, Next, Seen, Spec, Spot, Target, Until};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// The longest a watch may run.
const MAX_S: u64 = 3_600;
/// How long one runs unless told: a condition is worth waiting for longer than a summary.
const DEFAULT_UNTIL_S: u64 = 600;
const DEFAULT_SUMMARY_S: u64 = 120;
/// How long to wait for the capture to start before answering (the speech model loads first).
const READY_MAX: Duration = Duration::from_secs(10);
/// The timeline handed back, at most (~3k tokens); an alert gets the end of it.
const SUMMARY_CHARS: usize = 12_000;
const ALERT_CHARS: usize = 1_500;
/// How the agent waits for a watch: not by waiting or looking (that's what the watch is for).
const WAIT_FOR_IT: &str = "Don't wait, sleep or take screenshots for it: do other work, or end your turn now (tell the user what you're watching for) and the result comes to you as a new message.";
/// How long the watched window's corners show when a watch starts.
const MARK_MS: u64 = 3_000;
/// Watches whose frames are kept on disk (the older ones' are deleted).
const KEEP_WATCHES: usize = 5;

/// What the agent asked for.
#[derive(Debug, PartialEq)]
struct Plan {
    app: Option<String>,
    title: Option<String>,
    until: Until,
    /// Actions to run when the condition holds (the `act` format; clicks may aim `at_text`).
    then: Vec<Value>,
    /// Run `then` each time the condition holds again, until the time runs out.
    repeat: bool,
    max: Duration,
    /// Hand back the whole timeline (`summary`) or only what happened (`alert`).
    summary: bool,
    fps: f64,
    read_every: Duration,
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => vec![s.clone()],
        Value::Array(a) => a.iter().filter_map(|s| s.as_str()).filter(|s| !s.trim().is_empty()).map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

fn plan(args: &Value) -> Result<Plan, String> {
    let u = &args["until"];
    let until = Until {
        text: strings(&u["text"]),
        gone: strings(&u["gone"]),
        said: strings(&u["said"]),
        still_ms: u["still_s"].as_f64().filter(|s| *s > 0.0).map(|s| (s * 1000.0) as u64),
        looks: strings(&u["looks"]),
    };
    let then: Vec<Value> = args["then"].as_array().cloned().unwrap_or_default();
    if !then.is_empty() && until.is_empty() {
        return Err("`then` runs when `until` holds: give `until` too".into());
    }
    // Checked now, so a mistake comes back while the agent is here to fix it.
    resolve(&then, &[Spot { line: String::new(), x: 0.0, y: 0.0, w: 1.0, h: 1.0 }], true)?;
    let summary = match args["mode"].as_str() {
        Some("summary") => true,
        Some("alert") => false,
        Some(other) => return Err(format!("unknown mode “{other}”: summary or alert")),
        None => until.is_empty(),
    };
    let default_s = if until.is_empty() { DEFAULT_SUMMARY_S } else { DEFAULT_UNTIL_S };
    let max_s = args["duration_s"].as_f64().map_or(default_s, |s| s.max(1.0) as u64).min(MAX_S);
    Ok(Plan {
        app: args["app"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string),
        title: args["title"].as_str().filter(|s| !s.trim().is_empty()).map(str::to_string),
        until,
        then,
        repeat: args["repeat"].as_bool() == Some(true),
        max: Duration::from_secs(max_s),
        summary,
        fps: args["fps"].as_f64().unwrap_or(2.0).clamp(0.5, 5.0),
        read_every: Duration::from_millis(args["read_every_ms"].as_u64().unwrap_or(1_000).clamp(200, 10_000)),
    })
}

/// `then` as actions, clicks `at_text` aimed where that text was read at the hit. `checking`:
/// any text will do (only the shape is checked).
fn resolve(then: &[Value], spots: &[Spot], checking: bool) -> Result<Vec<Action>, String> {
    then.iter()
        .enumerate()
        .map(|(i, a)| {
            let mut a = a.clone();
            if let Some(text) = a["at_text"].as_str().map(str::to_string) {
                let (x, y) = if checking {
                    (0.0, 0.0)
                } else {
                    glide_watch::locate(spots, &text).ok_or_else(|| format!("“{text}” wasn't on screen when it fired"))?
                };
                if let Some(o) = a.as_object_mut() {
                    o.remove("at_text");
                    o.insert("x".into(), json!(x));
                    o.insert("y".into(), json!(y));
                }
            }
            if parse::looks_at(&a).is_some() {
                return Err(format!("then {}: a look at the screen can't be part of a script", i + 1));
            }
            parse::action(&a).map_err(|e| format!("then {}: {e}", i + 1))
        })
        .collect()
}

pub fn watch(inner: &Arc<Inner>, args: &Value) -> ToolOutput {
    if let Some(id) = args["stop"].as_u64() {
        return stop(inner, id);
    }
    let mut plan = match plan(args) {
        Ok(p) => p,
        Err(e) => return ToolOutput::error(e),
    };
    let asked = args.to_string();
    if let Some((id, _)) = inner.watches.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(_, w)| w.asked == asked && !w.stop.load(Ordering::Relaxed)) {
        return ToolOutput::text(format!("Already watching that as #{id}: {WAIT_FOR_IT}"));
    }
    if !inner.desktop.can_watch() {
        return ToolOutput::error("Watching isn't available here.");
    }
    let Some(helper) = glide_watch::helper() else {
        return ToolOutput::error("Watching isn't available in this build of Glide (its watch helper is missing).");
    };
    if plan.app.is_none() && plan.title.is_none() {
        plan.app = inner.desktop.front().map(|(app, _)| app);
    }
    let id = inner.update(|s| s.next_id());
    let dir = frames_dir(inner, id);
    forget_old(inner);
    let spec = Spec {
        until: plan.until.clone(),
        max: plan.max,
        fps: plan.fps,
        read_every: plan.read_every,
        judge: (!plan.until.looks.is_empty()).then(|| {
            let (provider, model, _) = inner.choice();
            super::eyes::Eyes::new(provider, inner.support_dir.join("watch").join("eyes"), &model)
        }.judge()),
        ..Spec::new(Target::Window { app: plan.app.clone(), title: plan.title.clone() }, dir)
    };
    let stop_flag = Arc::new(AtomicBool::new(false));
    let start = Arc::new(Mutex::new(Start::Waiting));
    inner.watches.lock().unwrap_or_else(|p| p.into_inner()).insert(id, crate::inner::RunningWatch { stop: stop_flag.clone(), asked });
    let (ready_tx, ready_rx) = mpsc::channel::<Result<String, String>>();
    let summary = plan.summary;
    let thread_inner = inner.clone();
    let thread_start = start.clone();
    let spawned = std::thread::Builder::new().name("glide-watch".into()).spawn(move || {
        let inner = thread_inner;
        let mut run = Run { inner: &inner, id, plan: &plan, start: thread_start, ready: Some(ready_tx), ran: Vec::new(), waiting: false };
        let result = glide_watch::run(&helper, &spec, &stop_flag, &mut run);
        let ran = std::mem::take(&mut run.ran);
        if let Some(ready) = run.ready.take() {
            let _ = ready.send(result.as_ref().map(|_| String::new()).map_err(Clone::clone));
        }
        inner.watches.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
        inner.update(|s| {
            s.watching.retain(|w| w.id != id);
            if s.stage.watched.as_ref().is_some_and(|w| w.id == id) {
                s.stage.watched = None;
            }
        });
        let started = inner.read(|s| s.background.iter().any(|t| t.id == id));
        match result {
            Ok(out) => {
                record(&inner, id, &out);
                if started {
                    crate::background::finish(&inner, id, &format!("Watching {}", name(&out.app, &out.title)), true, report(id, &plan, &out, &ran));
                }
            }
            Err(e) if started => crate::background::finish(&inner, id, "Watching", false, e),
            Err(_) => {}
        }
    });
    if let Err(e) = spawned {
        return ToolOutput::error(format!("Couldn't start watching: {e}"));
    }
    match ready_rx.recv_timeout(READY_MAX) {
        Ok(Ok(what)) if !what.is_empty() => {
            let (how, what_comes) = if summary {
                ("screen text and speech are gathered as they change; nothing is sent until it ends", "the timeline")
            } else {
                ("the condition is checked on every change; nothing is sent until it holds", "what happened")
            };
            let mut others: Vec<u64> = inner.watches.lock().unwrap_or_else(|p| p.into_inner()).keys().copied().filter(|w| *w != id).collect();
            others.sort_unstable();
            let others = match others.as_slice() {
                [] => String::new(),
                ids => format!(" Also still running: {} (stop any you no longer need).", ids.iter().map(|w| format!("#{w}")).collect::<Vec<_>>().join(", ")),
            };
            ToolOutput::text(format!("Watching {what} as #{id}, on this Mac: {how}. You'll get {what_comes}. {WAIT_FOR_IT} Stop it with watch {{\"stop\": {id}}}.{others}"))
        }
        Ok(Ok(_)) => ToolOutput::error("The watch ended before it started."),
        Ok(Err(e)) => ToolOutput::error(format!("Couldn't watch: {e}")),
        Err(_) => {
            // Given up on: it must not start (and report) after the agent heard it failed.
            let mut start = start.lock().unwrap_or_else(|p| p.into_inner());
            if *start == Start::Started {
                return ToolOutput::text(format!("Watching as #{id}. {WAIT_FOR_IT}"));
            }
            *start = Start::Abandoned;
            if let Some(w) = inner.watches.lock().unwrap_or_else(|p| p.into_inner()).remove(&id) {
                w.stop.store(true, Ordering::Relaxed);
            }
            ToolOutput::error("Couldn't watch: the capture didn't start in time.")
        }
    }
}

/// Where a watch's start stands, between the tool (which waits so long) and the watch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    Waiting,
    Started,
    /// The tool gave up waiting and told the agent so.
    Abandoned,
}

/// Follows one watch for the engine: says when it started, runs `then` on a hit.
struct Run<'a> {
    inner: &'a Arc<Inner>,
    id: u64,
    plan: &'a Plan,
    start: Arc<Mutex<Start>>,
    ready: Option<mpsc::Sender<Result<String, String>>>,
    /// What each hit's script did, for the report.
    ran: Vec<String>,
    /// A hit's script is waiting for Glide or the user to be free (said once, not each try).
    waiting: bool,
}

impl glide_watch::Watcher for &mut Run<'_> {
    fn ready(&mut self, app: &str, title: &str, frame: glide_watch::Frame) {
        let what = name(app, title);
        let mut start = self.start.lock().unwrap_or_else(|p| p.into_inner());
        if *start == Start::Abandoned {
            return;
        }
        *start = Start::Started;
        // Listed before the agent hears back, so a watch that ends at once still reports.
        let id = self.id;
        let now = self.inner.now_ms();
        let watching = glide_core::Watching { id, app: app.to_string(), what: waits_for(self.plan), started_ms: now, elapsed_s: 0 };
        self.inner.update(|s| {
            s.background.push(BgTask { id, title: format!("Watching {what}"), status: BgStatus::Running, result: None, delivered: false });
            s.feed.push(FeedKind::Notice, format!("Watching {what}"));
            s.watching.push(watching);
            // Its corners, for a moment: which window it is.
            if frame.w > 0.0 && frame.h > 0.0 {
                let rect = Rect::new(frame.x, frame.y, frame.w, frame.h);
                s.stage.watched = Some(glide_core::Annotation { id, rect, label: String::new(), until_ms: now + MARK_MS });
            }
        });
        if let Some(r) = self.ready.take() {
            let _ = r.send(Ok(what));
        }
    }

    fn hit(&mut self, hit: &Hit, seen: &Seen) -> Next {
        if let Some(t) = &self.inner.trace {
            t.tool("watch_hit", &json!({"t": hit.t, "wall": hit.wall, "what": hit.what}), 0, false, "");
        }
        if !self.plan.then.is_empty() {
            let placed = placed_now(seen, self.inner.desktop.window_frame(seen.window));
            let done = match placed.and_then(|spots| resolve(&self.plan.then, &spots, false)) {
                Ok(actions) => match desk::run_script(self.inner, &actions) {
                    Ok(report) => format!("{}{}", report.lines.join("; "), if report.failed { " (stopped)" } else { "" }),
                    Err(desk::Refused::Now(why)) => {
                        // Offered again shortly, while it still holds.
                        if !std::mem::replace(&mut self.waiting, true) {
                            let note = format!("waiting to run: {why}");
                            self.inner.update(|s| s.feed.push(FeedKind::Action, format!("When {}: {note}", hit.what)));
                            self.ran.push(format!("[{}] {} → {note}", glide_watch::digest::clock(hit.t), hit.what));
                        }
                        return Next::Later;
                    }
                    Err(desk::Refused::Never(e)) => e,
                },
                Err(e) => format!("Not run: {e}"),
            };
            self.waiting = false;
            let late = wall_ms().saturating_sub(hit.wall);
            if let Some(t) = &self.inner.trace {
                t.tool("watch_then", &json!({"t": hit.t, "after_hit_ms": late}), late, false, &done);
            }
            self.inner.update(|s| s.feed.push(FeedKind::Action, format!("When {}: {done}", hit.what)));
            self.ran.push(format!("[{}] {} → {done}", glide_watch::digest::clock(hit.t), hit.what));
        }
        if self.plan.repeat && !self.plan.then.is_empty() {
            Next::Again
        } else {
            Next::Stop
        }
    }
}

/// The lines read at a hit, placed where the window is now: moved since the watch started,
/// they move with it. Resized, the frame's layout changed, and so did where things are.
fn placed_now(seen: &Seen, now: Option<Rect>) -> Result<Vec<Spot>, String> {
    let Some(now) = now else { return Err("the window is no longer open".into()) };
    let was = seen.frame;
    if (now.w - was.w).abs() > 2.0 || (now.h - was.h).abs() > 2.0 {
        return Err("the window was resized since the watch started, so where things are is unknown".into());
    }
    let (dx, dy) = (now.x - was.x, now.y - was.y);
    Ok(seen.spots.iter().map(|s| Spot { x: s.x + dx, y: s.y + dy, ..s.clone() }).collect())
}

fn wall_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn name(app: &str, title: &str) -> String {
    match (app.trim(), title.trim()) {
        (a, "") => a.to_string(),
        ("", t) => format!("“{t}”"),
        (a, t) => format!("“{t}” ({a})"),
    }
}

/// What a watch waits for, as the rest of “Watching Chrome …” (the panel's tooltip).
fn waits_for(plan: &Plan) -> String {
    let u = &plan.until;
    let first = |v: &[String]| v.first().map(|s| s.trim().trim_end_matches('.').to_string());
    let more = |n: usize| if n > 1 { format!(" (or {} more)", n - 1) } else { String::new() };
    let n = u.looks.len() + u.text.len() + u.gone.len() + u.said.len() + usize::from(u.still_ms.is_some());
    let what = if let Some(l) = first(&u.looks) {
        format!("for {l}")
    } else if let Some(t) = first(&u.text) {
        format!("for “{t}” to show")
    } else if let Some(g) = first(&u.gone) {
        format!("for “{g}” to go")
    } else if let Some(w) = first(&u.said) {
        format!("for someone to say “{w}”")
    } else if let Some(ms) = u.still_ms {
        format!("for it to hold still {} s", ms / 1000)
    } else {
        return "to sum it up".into();
    };
    format!("{what}{}", more(n))
}

/// What the agent is told when a watch ends.
fn report(id: u64, plan: &Plan, out: &glide_watch::Outcome, ran: &[String]) -> String {
    let long = glide_watch::digest::clock(out.stats.ms);
    let mut text = match (&out.ended, out.hits.last()) {
        (Ended::Hit, Some(h)) => format!("At {}: {}.", glide_watch::digest::clock(h.t), h.what),
        (Ended::Time, _) if !plan.until.is_empty() && out.hits.is_empty() => format!("Not seen in {long}: the time you gave ran out."),
        (Ended::Time, _) => format!("Watched for {long}."),
        (Ended::Stopped, _) => format!("Stopped after {long}."),
        (Ended::Closed(why), _) => format!("Ended after {long}: {why}."),
        (Ended::Hit, None) => format!("Watched for {long}."),
    };
    if let Some(e) = &out.look_error {
        text.push_str(&format!("\nLooking at the picture stopped after {} look(s): {e}.", out.looks));
    } else if !plan.until.looks.is_empty() && !matches!(out.ended, Ended::Hit) {
        text.push_str(&format!("\nLooked at the picture {} time(s).", out.looks));
    }
    if !ran.is_empty() {
        text.push_str(&format!("\nThe script ran {} time(s):\n{}", ran.len(), ran.join("\n")));
    }
    let timeline = out.digest.text(if plan.summary { SUMMARY_CHARS } else { ALERT_CHARS });
    if !timeline.trim().is_empty() {
        let what = if out.stats.audio { "screen text when it first showed, and speech" } else { "screen text when it first showed" };
        text.push_str(&format!("\n\nTimeline ({what}):\n{timeline}"));
    }
    if !out.digest.pictures().is_empty() {
        let frames: Vec<String> = out.digest.pictures().iter().map(usize::to_string).collect();
        text.push_str(&format!("\nPictures of scenes with little text: frames {}. Look with watch_frames {{\"watch\": {id}, \"frames\": [n]}}.", frames.join(", ")));
    }
    text
}

/// The numbers of a watch, for measuring it (trace only).
fn record(inner: &Inner, id: u64, out: &glide_watch::Outcome) {
    let Some(t) = &inner.trace else { return };
    let timeline = out.digest.text(SUMMARY_CHARS);
    t.tool(
        "watch_done",
        &json!({
            "id": id, "ms": out.stats.ms, "frames": out.stats.frames, "shots": out.stats.shots, "ocr_ms": out.stats.ocr_ms,
            "scenes": out.digest.scenes(), "pictures": out.digest.pictures().len(), "kept": out.digest.kept().len(),
            "phrases": out.digest.phrases(), "timeline_chars": timeline.chars().count(), "audio": out.stats.audio,
            "hits": out.hits.iter().map(|h| json!({"t": h.t, "wall": h.wall, "what": h.what})).collect::<Vec<_>>(),
        }),
        out.stats.ms,
        false,
        &timeline,
    );
}

pub(crate) fn stop(inner: &Inner, id: u64) -> ToolOutput {
    match inner.watches.lock().unwrap_or_else(|p| p.into_inner()).get(&id) {
        Some(w) => {
            w.stop.store(true, Ordering::Relaxed);
            ToolOutput::text(format!("Stopping watch #{id}: what it saw comes to you shortly."))
        }
        None => ToolOutput::error(format!("No watch #{id} is running.")),
    }
}

/// Pictures a watch kept, by frame number.
pub fn frames(inner: &Inner, args: &Value) -> ToolOutput {
    let Some(id) = args["watch"].as_u64() else { return ToolOutput::error("watch_frames needs `watch` (the watch's number)") };
    let wanted: Vec<usize> = args["frames"].as_array().map(|a| a.iter().filter_map(|n| n.as_u64()).map(|n| n as usize).collect()).unwrap_or_default();
    if wanted.is_empty() {
        return ToolOutput::error("watch_frames needs `frames`: the frame numbers from the watch's result");
    }
    let dir = frames_dir(inner, id);
    let mut out = ToolOutput::text(format!("Watch #{id}:"));
    for n in wanted.into_iter().take(6) {
        match glide_watch::frame_path(&dir, n).and_then(|p| std::fs::read(p).ok()) {
            Some(jpeg) => {
                out = out.with(Content::Text(format!("Frame {n}:")));
                out = out.with(Content::Image { mime: "image/jpeg", data: base64::engine::general_purpose::STANDARD.encode(jpeg) });
            }
            None => out = out.with(Content::Text(format!("Frame {n}: not kept."))),
        }
    }
    out
}

/// This launch of Glide, by when it started: ids start over each launch, so each keeps its
/// frames apart.
fn launch() -> u64 {
    static LAUNCH: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *LAUNCH.get_or_init(wall_ms)
}

fn frames_dir(inner: &Inner, id: u64) -> PathBuf {
    inner.support_dir.join("watch").join(launch().to_string()).join(id.to_string())
}

/// Deletes earlier launches' frames, and this launch's but for the latest watches and any
/// still running.
fn forget_old(inner: &Inner) {
    let root = inner.support_dir.join("watch");
    let this = launch().to_string();
    if let Ok(dir) = std::fs::read_dir(&root) {
        for e in dir.flatten().filter(|e| e.file_name().to_string_lossy() != this) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let running: Vec<u64> = inner.watches.lock().unwrap_or_else(|p| p.into_inner()).keys().copied().collect();
    let Ok(dir) = std::fs::read_dir(root.join(&this)) else { return };
    let mut ids: Vec<(u64, PathBuf)> = dir.flatten().filter_map(|e| Some((e.file_name().to_str()?.parse().ok()?, e.path()))).collect();
    ids.sort_unstable_by_key(|(id, _)| std::cmp::Reverse(*id));
    for (_, path) in ids.into_iter().skip(KEEP_WATCHES).filter(|(id, _)| !running.contains(id)) {
        let _ = std::fs::remove_dir_all(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_condition_makes_it_an_alert_and_a_bare_watch_a_summary() {
        let p = plan(&json!({"app": "Chrome", "until": {"text": "Final"}})).unwrap();
        assert_eq!(p.until.text, vec!["Final".to_string()]);
        assert!(!p.summary);
        assert_eq!(p.max, Duration::from_secs(DEFAULT_UNTIL_S));
        let p = plan(&json!({"duration_s": 90})).unwrap();
        assert!(p.summary && p.until.is_empty());
        assert_eq!(p.max, Duration::from_secs(90));
        assert_eq!(plan(&json!({"duration_s": 99_999})).unwrap().max, Duration::from_secs(MAX_S));
        assert_eq!(plan(&json!({"until": {"text": ["a", "", "b"], "still_s": 5}})).unwrap().until.still_ms, Some(5_000));
        let says = |v: Value| waits_for(&plan(&v).unwrap());
        assert_eq!(says(json!({"until": {"looks": "the champion to die."}})), "for the champion to die");
        assert_eq!(says(json!({"until": {"text": ["Final", "Full time"]}})), "for “Final” to show (or 1 more)");
        assert_eq!(says(json!({"until": {"said": "goal"}})), "for someone to say “goal”");
        assert_eq!(says(json!({"duration_s": 60})), "to sum it up");
        let looks = plan(&json!({"until": {"looks": "a kill in the kill feed"}})).unwrap();
        assert_eq!(looks.until.looks, vec!["a kill in the kill feed".to_string()]);
        assert!(!looks.summary && looks.max == Duration::from_secs(DEFAULT_UNTIL_S), "a look is a condition: an alert");
    }

    #[test]
    fn a_script_is_checked_when_the_watch_starts() {
        let ok = json!({"until": {"text": "Skip Ad"}, "then": [{"do": "click", "at_text": "Skip Ad"}], "repeat": true});
        let p = plan(&ok).unwrap();
        assert!(p.repeat && p.then.len() == 1);
        let e = plan(&json!({"until": {"text": "x"}, "then": [{"do": "fly"}]})).unwrap_err();
        assert!(e.starts_with("then 1:"), "{e}");
        assert!(plan(&json!({"then": [{"do": "key", "keys": "space"}]})).unwrap_err().contains("until"));
        assert!(plan(&json!({"until": {"text": "x"}, "then": [{"do": "screenshot"}]})).is_err());
        assert!(plan(&json!({"mode": "loud"})).is_err());
    }

    #[test]
    fn a_moved_window_moves_the_clicks_and_a_resized_one_stops_them() {
        let seen = Seen {
            window: 7,
            frame: glide_watch::Frame { x: 0.0, y: 30.0, w: 1200.0, h: 800.0 },
            spots: vec![Spot { line: "Continue".into(), x: 100.0, y: 300.0, w: 80.0, h: 20.0 }],
        };
        let moved = placed_now(&seen, Some(Rect::new(200.0, 130.0, 1200.0, 800.0))).unwrap();
        assert_eq!((moved[0].x, moved[0].y), (300.0, 400.0));
        assert!(placed_now(&seen, Some(Rect::new(0.0, 30.0, 900.0, 800.0))).unwrap_err().contains("resized"));
        assert!(placed_now(&seen, None).unwrap_err().contains("no longer open"));
    }

    #[test]
    fn clicks_at_text_land_where_it_was_read() {
        let spots = [Spot { line: "Skip Ad".into(), x: 900.0, y: 500.0, w: 100.0, h: 20.0 }];
        let then = vec![json!({"do": "click", "at_text": "skip ad"}), json!({"do": "key", "keys": "space"})];
        let actions = resolve(&then, &spots, false).unwrap();
        assert_eq!(
            actions[0],
            Action::Click { target: glide_desktop::Target::Point(glide_core::Point { x: 950.0, y: 510.0 }), button: glide_desktop::Button::Left, count: 1 }
        );
        assert_eq!(actions[1], Action::Key { combo: "space".into() });
        assert!(resolve(&[json!({"do": "click", "at_text": "Cancel"})], &spots, false).unwrap_err().contains("wasn't on screen"));
    }

    /// A desktop with one window (number 7) whose typing can hand the turn to the agent.
    struct OneWindow {
        typed: std::sync::Mutex<Vec<String>>,
        on_type: std::sync::OnceLock<std::sync::Weak<Inner>>,
    }

    impl glide_desktop::Desktop for OneWindow {
        fn permissions(&self) -> glide_core::Permissions {
            Default::default()
        }
        fn request_permissions(&self) {}
        fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<glide_desktop::Observation, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn element_frame(&self, _: glide_desktop::ElementId) -> Option<glide_core::Rect> {
            None
        }
        fn perform(&self, a: &Action) -> Result<String, glide_desktop::DesktopError> {
            if let Action::Type { text } = a {
                self.typed.lock().unwrap().push(text.clone());
                // The user asks Glide something as the first piece goes out: a turn starts.
                if let Some(inner) = self.on_type.get().and_then(std::sync::Weak::upgrade) {
                    inner.update(|s| s.phase = glide_core::Phase::Thinking);
                }
            }
            Ok("ok".into())
        }
        fn pointer(&self) -> glide_core::Point {
            Default::default()
        }
        fn screen(&self) -> glide_core::Rect {
            Default::default()
        }
        fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), glide_desktop::DesktopError> {
            Ok(())
        }
        fn window_frame(&self, id: u32) -> Option<glide_core::Rect> {
            (id == 7).then(|| glide_core::Rect::new(0.0, 0.0, 1000.0, 500.0))
        }
    }

    fn one_window() -> (Arc<OneWindow>, Arc<Inner>) {
        let desk = Arc::new(OneWindow { typed: Default::default(), on_type: Default::default() });
        let inner = Arc::new(Inner::new(desk.clone(), Default::default(), crate::testing::own_dir()));
        (desk, inner)
    }

    #[test]
    fn a_script_refused_while_glide_was_busy_doesnt_use_up_the_hit() {
        // The agent starts the watch and is still writing “I'm watching…” when the button,
        // already on screen, is read: the script is refused (Glide is busy), and the watch must
        // keep waiting for a moment it can run, not end with the click never made.
        use glide_watch::Watcher as _;
        let (_desk, inner) = one_window();
        inner.update(|s| s.phase = glide_core::Phase::Thinking);
        let plan = plan(&json!({"until": {"text": "Skip Ad"}, "then": [{"do": "click", "at_text": "Skip Ad"}]})).unwrap();
        let mut run = Run { inner: &inner, id: 1, plan: &plan, start: Arc::new(Mutex::new(Start::Started)), ready: None, ran: Vec::new(), waiting: false };
        let seen = glide_watch::Seen {
            window: 7,
            frame: glide_watch::spot::Frame { x: 0.0, y: 0.0, w: 1000.0, h: 500.0 },
            spots: vec![Spot { line: "Skip Ad".into(), x: 900.0, y: 400.0, w: 80.0, h: 20.0 }],
        };
        let hit = Hit { t: 1_000, wall: 0, what: "“Skip Ad” on screen".into() };
        let mut r = &mut run;
        let next = r.hit(&hit, &seen);
        assert!(run.ran[0].contains("busy"), "{:?}", run.ran);
        assert_ne!(next, Next::Stop, "the script never ran, yet the watch ends as if it had");
    }

    #[test]
    fn a_scripts_typing_stops_when_a_turn_starts() {
        // run_batch stops a script between actions once the phase leaves Idle, but `type` goes
        // out in 12-character pieces that only check `is_paused`: the rest keeps typing into
        // whatever the agent (or the user) is now working in.
        let (desk, inner) = one_window();
        desk.on_type.set(Arc::downgrade(&inner)).unwrap();
        inner.update(|s| s.phase = glide_core::Phase::Idle);
        let text = "a".repeat(36);
        let report = desk::run_script(&inner, &[Action::Type { text }]).unwrap();
        let pieces = desk.typed.lock().unwrap().len();
        assert_eq!(pieces, 1, "typed {pieces} pieces after the turn started: {:?}", report.lines);
    }
}
