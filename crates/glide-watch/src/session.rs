//! One watch: the helper running, its events checked against the condition as they come, and
//! what it saw gathered for the agent.

use crate::digest::Digest;
use crate::event::Event;
use crate::spot::{self, Frame, Spot};
use crate::until::{Checker, Hit, Until};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What to watch.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// The frontmost window of the app named (any app but Glide when `None`) whose title has
    /// `title`.
    Window { app: Option<String>, title: Option<String> },
    /// A video file, read at its own pace (`realtime`) or as fast as it can be.
    File { path: PathBuf, realtime: bool },
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub target: Target,
    pub until: Until,
    /// The longest it runs.
    pub max: Duration,
    /// Frames looked at a second.
    pub fps: f64,
    /// The least time between two reads of a screen that keeps changing (a video playing).
    pub read_every: Duration,
    /// Hear the window's sound.
    pub audio: bool,
    /// Where frames are kept.
    pub dir: PathBuf,
}

impl Spec {
    pub fn new(target: Target, dir: PathBuf) -> Self {
        Self { target, until: Until::default(), max: Duration::from_secs(300), fps: 2.0, read_every: Duration::from_millis(1000), audio: true, dir }
    }
}

/// What was on screen at a hit: the window watched, where it was when the watch started, and
/// the lines read, placed in screen points as of then.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub window: u32,
    pub frame: Frame,
    pub spots: Vec<Spot>,
}

/// Told what a watch sees as it goes.
pub trait Watcher {
    /// The capture started on this window.
    fn ready(&mut self, _app: &str, _title: &str) {}
    /// The condition held: run what the agent asked for then.
    fn hit(&mut self, hit: &Hit, seen: &Seen) -> Next;
}

/// A watcher that only acts on hits.
pub struct OnHit<F>(F);

pub fn on_hit<F: FnMut(&Hit, &Seen) -> Next>(f: F) -> OnHit<F> {
    OnHit(f)
}

impl<F: FnMut(&Hit, &Seen) -> Next> Watcher for OnHit<F> {
    fn hit(&mut self, hit: &Hit, seen: &Seen) -> Next {
        (self.0)(hit, seen)
    }
}

/// What to do after a hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Watch for it again (once it has stopped holding).
    Again,
    /// Couldn't act on it now (Glide busy, the user at the keyboard): offer it again shortly,
    /// as long as it still holds.
    Later,
    Stop,
}

/// How soon a hit that couldn't be acted on is offered again.
const RETRY_EVERY: Duration = Duration::from_millis(500);

/// What a hit came from, which says whether it still holds when it's offered again.
#[derive(Clone, Copy, PartialEq)]
enum Cause {
    /// Text read: offered again only while the latest read still shows it.
    Screen,
    /// The screen holding still: dropped once it moves.
    Still,
    /// Words said: they were said, it holds.
    Said,
}

/// A hit waiting to be offered again.
struct Retry {
    hit: Hit,
    from: Cause,
    at: Instant,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ended {
    /// The condition held (and the `then` script, if any, ran).
    Hit,
    /// The time ran out.
    Time,
    /// Glide stopped it.
    Stopped,
    /// The window closed, or the video ended.
    Closed(String),
}

/// Numbers for measuring a watch: frames looked at, read, kept, and what it cost.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub ms: u64,
    pub frames: u64,
    pub shots: u64,
    pub ocr_ms: u64,
    pub audio: bool,
}

#[derive(Debug)]
pub struct Outcome {
    pub app: String,
    pub title: String,
    pub ended: Ended,
    pub hits: Vec<Hit>,
    pub digest: Digest,
    pub stats: Stats,
    pub dir: PathBuf,
}

/// `GLIDE_WATCH_HELPER`, else `glide-watch` next to the running binary.
pub fn helper() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("GLIDE_WATCH_HELPER") {
        return Some(PathBuf::from(p));
    }
    let p = std::env::current_exe().ok()?.parent()?.join("glide-watch");
    p.exists().then_some(p)
}

/// How long the helper may take to stop and report what it still had.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// Pixels that must change for the screen to count as moving (as in the helper).
const MOVED_PX: u32 = 4;

/// Runs a watch until its condition holds and the watcher says stop, its time runs out,
/// `stop` is set, or the window goes.
pub fn run(helper: &Path, spec: &Spec, stop: &AtomicBool, mut watcher: impl Watcher) -> Result<Outcome, String> {
    std::fs::create_dir_all(&spec.dir).map_err(|e| format!("{}: {e}", spec.dir.display()))?;
    let mut cmd = Command::new(helper);
    match &spec.target {
        Target::Window { app, title } => {
            if let Some(a) = app {
                cmd.args(["--app", a]);
            }
            if let Some(t) = title {
                cmd.args(["--title", t]);
            }
        }
        Target::File { path, realtime } => {
            cmd.arg("--file").arg(path);
            if *realtime {
                cmd.arg("--realtime");
            }
        }
    }
    cmd.arg("--out").arg(&spec.dir);
    cmd.args(["--fps", &spec.fps.to_string(), "--read-every", &spec.read_every.as_millis().to_string()]);
    if !spec.audio {
        cmd.arg("--no-audio");
    }
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("starting the watch helper: {e}"))?;
    let events = read_events(&mut child);
    let result = follow(&events, spec, stop, &mut child, &mut watcher);
    let _ = child.kill();
    let _ = child.wait();
    result
}

/// `GLIDE_WATCH_LOG`: every line the helper reports is also appended there (diagnosis).
fn read_events(child: &mut Child) -> mpsc::Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take().expect("piped stdout");
    let mut log = std::env::var_os("GLIDE_WATCH_LOG").and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok());
    std::thread::Builder::new()
        .name("glide-watch-events".into())
        .spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(f) = log.as_mut() {
                    let _ = writeln!(f, "{line}");
                }
                if let Some(e) = Event::parse(&line) {
                    if tx.send(e).is_err() {
                        break;
                    }
                }
            }
        })
        .expect("spawning a thread");
    rx
}

fn follow(events: &mpsc::Receiver<Event>, spec: &Spec, stop: &AtomicBool, child: &mut Child, watcher: &mut impl Watcher) -> Result<Outcome, String> {
    let started = Instant::now();
    let mut checker = Checker::new(spec.until.clone());
    let mut out = Outcome {
        app: String::new(),
        title: String::new(),
        ended: Ended::Time,
        hits: Vec::new(),
        digest: Digest::default(),
        stats: Stats::default(),
        dir: spec.dir.clone(),
    };
    let mut seen = Seen::default();
    let mut lines: Vec<String> = Vec::new();
    let mut retry: Option<Retry> = None;
    // Set once Glide asked the helper to stop: what it still sends is kept, then it ends.
    let mut stopping: Option<Instant> = None;
    loop {
        if stopping.is_none() {
            let why = if stop.load(Ordering::Relaxed) {
                Some(Ended::Stopped)
            } else if started.elapsed() >= spec.max {
                Some(Ended::Time)
            } else {
                None
            };
            if let Some(why) = why {
                out.ended = why;
                stopping = Some(Instant::now());
                if let Some(stdin) = child.stdin.as_mut() {
                    let _ = writeln!(stdin, "stop");
                }
            }
        }
        if stopping.is_some_and(|s| s.elapsed() > STOP_GRACE) {
            break;
        }
        let event = match events.recv_timeout(Duration::from_millis(100)) {
            Ok(e) => Some(e),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if stopping.is_none() && out.stats.frames == 0 {
                    return Err("The watch helper stopped before it saw anything.".into());
                }
                if stopping.is_none() {
                    out.ended = Ended::Closed("the helper stopped".into());
                }
                break;
            }
        };
        let (hit, from) = match event {
            None => (None, Cause::Said),
            Some(event) => match event {
            Event::Ready { app, title, window, x, y, w, h, audio } => {
                watcher.ready(&app, &title);
                (out.app, out.title, out.stats.audio) = (app, title, audio);
                (seen.window, seen.frame) = (window, Frame { x, y, w, h });
                (None, Cause::Said)
            }
            Event::Frame { t, wall, px, .. } => {
                out.stats.frames += 1;
                if px >= MOVED_PX {
                    retry.take_if(|r| r.from == Cause::Still);
                }
                (checker.on_frame(t, wall, px, MOVED_PX), Cause::Still)
            }
            Event::Shot { t, wall, lines: read, boxes, ocr_ms, why, .. } => {
                out.stats.shots += 1;
                out.stats.ocr_ms += ocr_ms;
                out.digest.shot(t, why, &read);
                seen.spots = spot::spots(seen.frame, &read, &boxes);
                let hit = checker.on_shot(t, wall, &read);
                lines = read;
                (hit, Cause::Screen)
            }
            Event::Speech { start, end, text, wall } => {
                out.digest.said(start, end, &text);
                (checker.on_speech((end * 1000.0) as u64, wall, &text), Cause::Said)
            }
            Event::Status { .. } => (None, Cause::Said),
            Event::Error { message, permission } => {
                return Err(if permission { format!("{message} Turn on Screen Recording for Glide in System Settings → Privacy & Security.") } else { message });
            }
            Event::Ended { reason } => {
                if stopping.is_none() {
                    out.ended = Ended::Closed(reason);
                }
                break;
            }
            },
        };
        // A new hit, else one that waits to be offered again (while the screen still shows it).
        let fresh = hit.is_some() && retry.is_none();
        let hit = hit.map(|h| (h, from)).or_else(|| {
            let r = retry.take_if(|r| r.at.elapsed() >= RETRY_EVERY)?;
            if r.from == Cause::Screen && checker.screen_holds(r.hit.t, r.hit.wall, &lines).is_none() {
                return None;
            }
            Some((r.hit, r.from))
        });
        if let (Some((hit, from)), None) = (hit, stopping) {
            let next = watcher.hit(&hit, &seen);
            retry = None;
            if fresh {
                out.hits.push(hit.clone());
            }
            match next {
                Next::Again => checker.rearm(),
                Next::Later => retry = Some(Retry { hit, from, at: Instant::now() }),
                Next::Stop => {
                    out.ended = Ended::Hit;
                    stopping = Some(Instant::now());
                    if let Some(stdin) = child.stdin.as_mut() {
                        let _ = writeln!(stdin, "stop");
                    }
                }
            }
        }
    }
    out.stats.ms = started.elapsed().as_millis() as u64;
    forget_unkept(&out);
    Ok(out)
}

/// Frames that brought nothing (a video's every second with the same caption) are deleted.
fn forget_unkept(out: &Outcome) {
    let Ok(dir) = std::fs::read_dir(&out.dir) else { return };
    for f in dir.flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        let n = name.strip_prefix("shot-").and_then(|r| r.strip_suffix(".jpg")).and_then(|n| n.parse::<usize>().ok());
        if n.is_some_and(|n| !out.digest.kept().contains(&n)) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Where frame `n` of a watch was kept, if it still is.
pub fn frame_path(dir: &Path, n: usize) -> Option<PathBuf> {
    let p = dir.join(format!("shot-{n:05}.jpg"));
    p.exists().then_some(p)
}
