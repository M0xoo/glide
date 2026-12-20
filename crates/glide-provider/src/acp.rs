//! Agent Client Protocol (JSON-RPC 2.0, one JSON object per line over stdio), shared by the
//! providers that speak it: Gemini CLI (`gemini --acp`) and Antigravity (`agy acp`).
//!
//! Each provider has its own [`Protocol`]: a state machine with no I/O (messages in, lines to
//! write and [`AgentEvent`]s out), since the two CLIs differ in how they name tools, take
//! messages mid-turn and pick a model. This module has what they share: JSON-RPC helpers, user
//! messages as content blocks, [`Watch`] (when a silent agent counts as stuck), and [`spawn`],
//! the child process driving a machine.
//!
//! The process has four threads: one writes stdin (nothing else ever waits for an agent that
//! stopped reading), one reads stdout, one keeps the end of stderr, and one minds the process:
//! it ticks the machine's clock and reports the exit when the process itself ends.

use crate::{AgentEvent, Session, Started};
use serde_json::{json, Value};
use std::any::Any;
use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const STDERR_TAIL_LINES: usize = 20;

/// How often the process and the machine's clock are looked at (an agent that closes its output,
/// as one does when it ends, is seen at once).
const TICK: Duration = Duration::from_millis(500);

/// How long after the process ended its last output may still be read. Longer, and a child of
/// its own that holds the pipes would keep Glide from hearing of the end.
const DRAIN: Duration = Duration::from_millis(200);

/// How long a process that closed its output may take to end before it's killed.
const CLOSING: Duration = Duration::from_secs(2);

/// How long [`Session::kill`] waits for the killed process to be gone (normally a millisecond
/// or two), so what it leaves behind is cleaned up even if Glide quits right after.
const REAP: Duration = Duration::from_millis(500);

/// One step's output: lines for the agent's stdin and events for Glide.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub out: Vec<Value>,
    pub events: Vec<AgentEvent>,
    /// The session can't (or mustn't) go on: stop the process.
    pub fatal: bool,
}

/// A provider's side of the conversation.
pub trait Protocol: Send + 'static {
    /// One line from the agent.
    fn on_message(&mut self, msg: &Value, now: Instant) -> Step;
    /// A user message (its content blocks).
    fn send(&mut self, blocks: Vec<Value>) -> Step;
    /// End the running turn, keeping the conversation.
    fn interrupt(&mut self) -> Step;
    /// Time passed: act on a deadline that did too (see [`Watch`]).
    fn tick(&mut self, now: Instant) -> Step;
}

/// How long an agent may keep Glide waiting before it counts as stuck.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// From launch until the session is ready. Measured: agy 1.0–1.4 s, Gemini CLI a few
    /// seconds; a slow network or a busy Mac takes longer.
    pub start: Duration,
    /// Silence within a turn, no tool running (see [`Limits::standard`]).
    pub quiet: Duration,
    /// From `session/cancel` until the turn has ended. Measured: agy 20 ms.
    pub cancel: Duration,
}

impl Limits {
    /// The limits Glide uses. `GLIDE_ACP_STALL_MS` sets `quiet` (tests).
    ///
    /// Both CLIs stream thoughts and text, mostly seconds apart, but a healthy turn can go silent
    /// for much longer: the model thinks without a summary, or writes a big tool call, which
    /// arrives whole. Longest silences measured (agy 1.6.1, one run each): writing a 3,000-word
    /// note in one call, Opus low 93 s, Opus xhigh 55 s, Neon xhigh 22 s, Helium low 23 s;
    /// thinking for 6 to 8 minutes, Opus xhigh 65 s, Carbon high 41 s, Neon xhigh 32 s. How much
    /// is written at once decides, not the effort, so one limit fits all, and Codex's 45 s would
    /// cut good turns. The user can always stop sooner.
    pub fn standard() -> Self {
        let quiet = std::env::var("GLIDE_ACP_STALL_MS").ok().and_then(|v| v.parse().ok()).map(Duration::from_millis);
        Self { start: Duration::from_secs(30), quiet: quiet.unwrap_or(Duration::from_secs(300)), cancel: Duration::from_secs(5) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Starting,
    Idle,
    Working,
    Cancelling,
}

/// A deadline that passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overdue {
    /// The session never got ready.
    Start,
    /// The turn went silent: it should be cancelled.
    Quiet,
    /// The cancelled turn didn't end: the process is stuck.
    Cancel,
}

/// What a machine waits for, and since when. A running tool is never a silence: an `act` or a
/// question to the user takes as long as it takes.
pub struct Watch {
    limits: Limits,
    phase: Phase,
    /// When the phase began; while working, when the agent was last heard.
    since: Instant,
    /// Tool calls running now (by id).
    tools: HashSet<String>,
    /// Glide cancelled the turn because it went silent, not the user.
    stalled: bool,
}

impl Watch {
    pub fn new(limits: Limits) -> Self {
        Self { limits, phase: Phase::Starting, since: Instant::now(), tools: HashSet::new(), stalled: false }
    }

    /// The session is ready, or the turn ended.
    pub fn idle(&mut self) {
        self.phase = Phase::Idle;
        self.tools.clear();
        self.stalled = false;
    }

    /// A prompt went out.
    pub fn working(&mut self, now: Instant) {
        if self.phase != Phase::Working {
            self.tools.clear(); // Whatever a turn that's over left open.
        }
        self.phase = Phase::Working;
        self.since = now;
    }

    /// The agent said something.
    pub fn heard(&mut self, now: Instant) {
        if self.phase == Phase::Working {
            self.since = now;
        }
    }

    /// A tool call's status, from a `tool_call` or `tool_call_update`.
    pub fn tool(&mut self, update: &Value) {
        let id = str_of(&update["toolCallId"]);
        match update["status"].as_str() {
            Some("completed" | "failed" | "cancelled") => {
                self.tools.remove(&id);
            }
            _ if update["sessionUpdate"] == "tool_call" => {
                self.tools.insert(id);
            }
            _ => {}
        }
    }

    /// `session/cancel` went out: for a silence (`stalled`), or because the user said stop,
    /// which wins over an earlier one for a silence. Asking twice doesn't buy more time.
    pub fn cancelling(&mut self, now: Instant, stalled: bool) {
        if self.phase != Phase::Cancelling {
            self.phase = Phase::Cancelling;
            self.since = now;
        }
        self.stalled = stalled;
    }

    pub fn is_cancelling(&self) -> bool {
        self.phase == Phase::Cancelling
    }

    pub fn is_stalled(&self) -> bool {
        self.stalled
    }

    pub fn overdue(&self, now: Instant) -> Option<Overdue> {
        let (limit, what) = match self.phase {
            Phase::Starting => (self.limits.start, Overdue::Start),
            Phase::Working if self.tools.is_empty() => (self.limits.quiet, Overdue::Quiet),
            Phase::Cancelling => (self.limits.cancel, Overdue::Cancel),
            Phase::Idle | Phase::Working => return None,
        };
        (now.saturating_duration_since(self.since) > limit).then_some(what)
    }
}

impl Step {
    /// The session can't go on, and why.
    pub fn fatal(e: &str) -> Self {
        Self { events: vec![AgentEvent::Error(e.into())], fatal: true, ..Self::default() }
    }
}

pub fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

pub fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

pub fn response(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// The refusal for anything the agent asks of the client that Glide doesn't offer (files,
/// terminals).
pub fn not_offered(id: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Glide doesn't offer this" } })
}

/// The error a response carries, if it is one; `fallback` when it has no message.
pub fn error_message(msg: &Value, fallback: &str) -> Option<String> {
    let e = msg.get("error")?;
    Some(e["message"].as_str().unwrap_or(fallback).trim().to_string())
}

/// The `initialize` request: no file system and no terminal offered, so the agent has no way
/// to reach either through Glide.
pub fn initialize(id: u64) -> Value {
    request(id, "initialize", json!({
        "protocolVersion": 1,
        "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
    }))
}

/// A text message as content blocks, with an optional JPEG after the words.
pub fn user_blocks(text: &str, jpeg_base64: Option<&str>) -> Vec<Value> {
    // Both CLIs run a message starting with "/" (Gemini also "$") as one of their commands
    // (some write files); a zero-width space keeps it a message.
    let text = if text.trim_start().starts_with(['/', '$']) { format!("\u{200B}{text}") } else { text.to_string() };
    let mut blocks = vec![json!({ "type": "text", "text": text })];
    if let Some(data) = jpeg_base64 {
        blocks.push(json!({ "type": "image", "mimeType": "image/jpeg", "data": data }));
    }
    blocks
}

/// Start `cmd` (its arguments, environment and folder already set) as an ACP agent driven by
/// `machine`, which `init` (its first request) starts. `keep` is dropped once the process is
/// gone: whatever must be cleaned up then.
pub fn spawn<P: Protocol>(mut cmd: Command, machine: P, init: Value, keep: impl Any + Send) -> Result<Started, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("can't start {name}: {e}"))?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{name} started without stdio pipes"));
    };
    let (tx, rx) = channel();
    let (lines, to_write) = channel();
    let shared = Arc::new(Shared {
        machine: Mutex::new(Box::new(machine)),
        lines: Mutex::new(Some(lines)),
        child: Mutex::new(child),
        alive: AtomicBool::new(true),
        tx: Mutex::new(Some(tx)),
        keep: Mutex::new(Some(Box::new(keep))),
        open: Mutex::new(2),
        closed: Condvar::new(),
    });
    shared.write(&[init]);
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    write_stdin(stdin, to_write);
    read_stderr(stderr, shared.clone(), tail.clone());
    read_stdout(stdout, shared.clone());
    mind(shared.clone(), tail);
    Ok((Box::new(AcpSession { shared }), rx))
}

fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

struct Shared {
    machine: Mutex<Box<dyn Protocol>>,
    /// Lines for the thread that writes stdin; dropping it closes stdin.
    lines: Mutex<Option<Sender<Value>>>,
    child: Mutex<Child>,
    alive: AtomicBool,
    /// Taken once the process has ended, so Glide's receiver sees the channel close.
    tx: Mutex<Option<Sender<AgentEvent>>>,
    /// Dropped once the process has ended.
    keep: Mutex<Option<Box<dyn Any + Send>>>,
    /// How many of stdout and stderr are still open.
    open: Mutex<u8>,
    closed: Condvar,
}

impl Shared {
    fn write(&self, out: &[Value]) {
        if let Some(lines) = lock(&self.lines).as_ref() {
            for line in out {
                let _ = lines.send(line.clone()); // Fails when the process is gone.
            }
        }
    }

    /// Apply a step: queue its lines (in order, before anything a later step writes), pass its
    /// events on, stop the process if the session can't go on.
    fn apply(&self, step: Step) {
        self.write(&step.out);
        if step.fatal {
            // Before Glide hears why: its next message must start a new session.
            self.alive.store(false, Ordering::Release);
        }
        if let Some(tx) = lock(&self.tx).as_ref() {
            for ev in step.events {
                let _ = tx.send(ev);
            }
        }
        if step.fatal {
            self.kill();
        }
    }

    /// Run `f` on the machine and apply what it returns, holding the machine's lock so steps
    /// reach stdin in the order the machine made them.
    fn step(&self, f: impl FnOnce(&mut dyn Protocol) -> Step) {
        let mut m = lock(&self.machine);
        let step = f(m.as_mut());
        self.apply(step);
    }

    /// End the process. Never waits for anything the agent holds up: no lock taken here is held
    /// across a write to it.
    fn kill(&self) {
        self.alive.store(false, Ordering::Release);
        let _ = lock(&self.child).kill();
        lock(&self.lines).take();
        let killed = Instant::now();
        while self.ended().is_none() {
            if killed.elapsed() > REAP {
                return; // `mind` sees to the rest.
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        lock(&self.keep).take();
    }

    /// The exit code, once the process has ended (`Some(None)`: a signal ended it).
    fn ended(&self) -> Option<Option<i32>> {
        match lock(&self.child).try_wait() {
            Ok(status) => status.map(|s| s.code()),
            Err(_) => Some(None),
        }
    }

    /// One of the output pipes closed.
    fn pipe_closed(&self) {
        *lock(&self.open) -= 1;
        self.closed.notify_all();
    }

    /// Wait for a pipe to close, or for `max`; not at all if stdout (and the session) is over.
    fn wait_while_alive(&self, max: Duration) {
        let open = lock(&self.open);
        if self.alive.load(Ordering::Acquire) {
            let _ = self.closed.wait_timeout(open, max);
        }
    }
}

struct AcpSession {
    shared: Arc<Shared>,
}

impl Session for AcpSession {
    fn send(&self, text: &str) {
        self.shared.step(|m| m.send(user_blocks(text, None)));
    }

    fn send_with_image(&self, text: &str, jpeg_base64: &str) {
        self.shared.step(|m| m.send(user_blocks(text, Some(jpeg_base64))));
    }

    fn interrupt(&self) {
        self.shared.step(|m| m.interrupt());
    }

    fn kill(&self) {
        self.shared.kill();
    }

    fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }
}

impl Drop for AcpSession {
    fn drop(&mut self) {
        self.shared.kill();
    }
}

fn write_stdin(mut stdin: ChildStdin, lines: Receiver<Value>) {
    std::thread::spawn(move || {
        for line in lines {
            let mut line = line.to_string();
            log(">>", &line);
            line.push('\n');
            if stdin.write_all(line.as_bytes()).and_then(|()| stdin.flush()).is_err() {
                return; // The process is gone; `mind` reports how it ended.
            }
        }
    });
}

fn read_stderr(stderr: std::process::ChildStderr, shared: Arc<Shared>, tail: Arc<Mutex<VecDeque<String>>>) {
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut t = lock(&tail);
            t.push_back(line);
            if t.len() > STDERR_TAIL_LINES {
                t.pop_front();
            }
        }
        shared.pipe_closed();
    });
}

fn read_stdout(stdout: std::process::ChildStdout, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            log("<<", &line);
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            shared.step(|m| m.on_message(&v, Instant::now()));
        }
        // Nothing more to hear: the session is over, whether or not the process is.
        shared.alive.store(false, Ordering::Release);
        lock(&shared.lines).take();
        shared.pipe_closed();
    });
}

/// Mind the process: tick the machine's clock while the session lives, and report the end when
/// the process itself ends, whoever still holds its pipes.
fn mind(shared: Arc<Shared>, tail: Arc<Mutex<VecDeque<String>>>) {
    std::thread::spawn(move || {
        let mut closing: Option<Instant> = None;
        let code = loop {
            if let Some(code) = shared.ended() {
                break code;
            }
            if shared.alive.load(Ordering::Acquire) {
                shared.step(|m| m.tick(Instant::now()));
                shared.wait_while_alive(TICK);
            } else {
                if closing.get_or_insert_with(Instant::now).elapsed() > CLOSING {
                    let _ = lock(&shared.child).kill();
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        shared.alive.store(false, Ordering::Release);
        lock(&shared.lines).take();
        lock(&shared.keep).take();
        let ended = Instant::now();
        while *lock(&shared.open) > 0 && ended.elapsed() < DRAIN {
            std::thread::sleep(Duration::from_millis(5));
        }
        let tail = lock(&tail).iter().cloned().collect::<Vec<_>>().join("\n");
        // Killed (no code) or a clean exit says nothing worth showing; a crash shows its stderr.
        let Some(tx) = lock(&shared.tx).take() else { return };
        if code.is_some_and(|c| c != 0) && !tail.trim().is_empty() {
            let _ = tx.send(AgentEvent::Error(tail));
        }
        let _ = tx.send(AgentEvent::Exited(code));
    });
}

/// `GLIDE_ACP_LOG=<file>`: append every line to and from the agent, to see exactly what it
/// offered and did. Bearer tokens are blanked; the rest (what's on screen) is for the user's eyes
/// only, so the file is theirs alone.
fn log(dir: &str, line: &str) {
    let Some(path) = std::env::var_os("GLIDE_ACP_LOG") else { return };
    use std::os::unix::fs::OpenOptionsExt;
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path) {
        // In one write: the threads that read and write log at the same time.
        let _ = f.write_all(format!("{ms} {dir} {}\n", redact(line)).as_bytes());
    }
}

/// `line` with each `Bearer <token>` blanked.
fn redact(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find("Bearer ") {
        out.push_str(&rest[..i + 7]);
        rest = &rest[i + 7..];
        let end = rest.find(|c: char| c == '"' || c == '\\' || c.is_whitespace()).unwrap_or(rest.len());
        out.push('…');
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logged_lines_never_hold_a_token() {
        assert_eq!(redact(r#"{"headers":[{"name":"Authorization","value":"Bearer t0k-1"}]} Bearer x y"#), r#"{"headers":[{"name":"Authorization","value":"Bearer …"}]} Bearer … y"#);
        assert_eq!(redact("no secrets"), "no secrets");
    }

    #[test]
    fn commands_are_never_run_from_a_message() {
        assert_eq!(user_blocks("/memory add x", None)[0]["text"], "\u{200B}/memory add x");
        assert_eq!(user_blocks("  /plan", None)[0]["text"], "\u{200B}  /plan");
        assert_eq!(user_blocks("$skill", None)[0]["text"], "\u{200B}$skill");
        assert_eq!(user_blocks("open /Applications", None)[0]["text"], "open /Applications");
        assert_eq!(user_blocks("look", Some("AAAA"))[1], json!({"type":"image","mimeType":"image/jpeg","data":"AAAA"}));
    }

    #[test]
    fn initialize_offers_no_files_and_no_terminal() {
        let i = initialize(1);
        assert_eq!(i["params"]["clientCapabilities"], json!({ "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false }));
        assert_eq!(not_offered(&json!(5))["error"]["code"], -32601);
        assert_eq!(error_message(&json!({"error":{}}), "x").as_deref(), Some("x"));
        assert_eq!(error_message(&json!({"result":{}}), "x"), None);
    }

    fn limits(ms: u64) -> Limits {
        Limits { start: Duration::from_millis(ms), quiet: Duration::from_millis(ms), cancel: Duration::from_millis(ms) }
    }

    #[test]
    fn a_silent_turn_is_overdue_but_a_running_tool_is_not() {
        let mut w = Watch::new(limits(1000));
        let (t0, s) = (Instant::now(), Duration::from_secs);
        assert_eq!(w.overdue(t0), None);
        assert_eq!(w.overdue(t0 + s(2)), Some(Overdue::Start));
        w.idle();
        assert_eq!(w.overdue(t0 + s(9999)), None, "nothing asked, nothing owed");
        w.working(t0);
        assert_eq!(w.overdue(t0 + s(2)), Some(Overdue::Quiet));
        w.heard(t0 + s(2));
        assert_eq!(w.overdue(t0 + s(3)), None, "heard a second ago");
        w.tool(&json!({"sessionUpdate":"tool_call","toolCallId":"a","status":"in_progress"}));
        w.tool(&json!({"sessionUpdate":"tool_call","toolCallId":"b"}));
        w.tool(&json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed"}));
        assert_eq!(w.overdue(t0 + s(9999)), None, "b still runs");
        w.tool(&json!({"sessionUpdate":"tool_call_update","toolCallId":"b","status":"failed"}));
        assert_eq!(w.overdue(t0 + s(9999)), Some(Overdue::Quiet));
    }

    #[test]
    fn a_cancel_has_its_own_deadline_whatever_the_agent_says_meanwhile() {
        let mut w = Watch::new(limits(1000));
        let (t0, ms) = (Instant::now(), Duration::from_millis);
        w.working(t0);
        w.tool(&json!({"sessionUpdate":"tool_call","toolCallId":"a"}));
        w.cancelling(t0, true);
        w.heard(t0 + ms(900));
        w.cancelling(t0 + ms(900), false); // The user stops it too: theirs, but no more time.
        assert!(!w.is_stalled());
        assert_eq!(w.overdue(t0 + ms(1100)), Some(Overdue::Cancel), "a tool left running doesn't hold it up");
    }

    #[test]
    fn the_standard_limits_leave_room_for_healthy_turns() {
        let l = Limits::standard();
        assert!(l.quiet >= Duration::from_secs(3 * 93), "93 s of silence was measured in a good turn");
        assert!(l.start >= Duration::from_secs(15) && l.cancel <= Duration::from_secs(10));
    }

    /// A machine that does nothing but pass on what it's told and stop when its time is up.
    struct Echo {
        watch: Watch,
    }

    impl Protocol for Echo {
        fn on_message(&mut self, msg: &Value, _: Instant) -> Step {
            Step { events: vec![AgentEvent::Text(str_of(&msg["say"]))], ..Step::default() }
        }
        fn send(&mut self, blocks: Vec<Value>) -> Step {
            Step { out: blocks, ..Step::default() }
        }
        fn interrupt(&mut self) -> Step {
            Step::default()
        }
        fn tick(&mut self, now: Instant) -> Step {
            self.watch.overdue(now).map_or_else(Step::default, |_| Step::fatal("stuck"))
        }
    }

    fn sh(script: &str, start_ms: u64, keep: impl Any + Send) -> Started {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]);
        spawn(cmd, Echo { watch: Watch::new(limits(start_ms)) }, json!({}), keep).unwrap()
    }

    /// Events until the channel closes, and how long that took.
    fn all(rx: &Receiver<AgentEvent>) -> (Vec<AgentEvent>, Duration) {
        let t0 = Instant::now();
        let mut out = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(10)) {
                Ok(e) => out.push(e),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return (out, t0.elapsed()),
                Err(_) => panic!("no end: {out:?}"),
            }
        }
    }

    struct Flag(Arc<AtomicBool>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn killing_an_agent_that_stopped_reading_never_waits_for_it() {
        let gone = Arc::new(AtomicBool::new(false));
        // Reads nothing: the picture fills the pipe and the write blocks.
        let (s, rx) = sh("exec sleep 30", 60_000, Flag(gone.clone()));
        let t0 = Instant::now();
        s.send_with_image("look", &"A".repeat(4_000_000));
        s.send("and this");
        s.interrupt();
        assert!(t0.elapsed() < Duration::from_secs(1), "sending never waits for the agent: {:?}", t0.elapsed());
        std::thread::sleep(Duration::from_millis(100)); // The write is under way.
        let t0 = Instant::now();
        s.kill();
        assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
        assert!(!s.is_alive());
        assert!(gone.load(Ordering::Acquire), "cleaned up before kill returns");
        assert_eq!(all(&rx).0, vec![AgentEvent::Exited(None)]);
    }

    #[test]
    fn the_exit_is_reported_when_the_agent_ends_though_its_child_holds_the_pipes() {
        let (s, rx) = sh(r#"sleep 8 & echo '{"say":"last words"}'; exit 3"#, 60_000, ());
        let (events, took) = all(&rx);
        assert_eq!(events, vec![AgentEvent::Text("last words".into()), AgentEvent::Exited(Some(3))]);
        assert!(took < Duration::from_secs(4), "{took:?}");
        assert!(!s.is_alive());
    }

    #[test]
    fn a_crash_shows_what_it_said_on_stderr() {
        let (_s, rx) = sh("echo 'boom: no config' >&2; exit 2", 60_000, ());
        assert_eq!(all(&rx).0, vec![AgentEvent::Error("boom: no config".into()), AgentEvent::Exited(Some(2))]);
    }

    #[test]
    fn an_agent_that_never_gets_ready_is_stopped_with_an_error() {
        let gone = Arc::new(AtomicBool::new(false));
        let (s, rx) = sh("exec sleep 30", 300, Flag(gone.clone()));
        let (events, took) = all(&rx);
        assert_eq!(events, vec![AgentEvent::Error("stuck".into()), AgentEvent::Exited(None)]);
        assert!(took < Duration::from_secs(4), "{took:?}");
        assert!(!s.is_alive() && gone.load(Ordering::Acquire));
    }

    #[test]
    fn an_agent_that_closes_its_output_but_stays_is_ended() {
        let (_s, rx) = sh("exec 1>&- 2>&-; exec sleep 30", 60_000, ());
        let (events, took) = all(&rx);
        assert_eq!(events, vec![AgentEvent::Exited(None)]);
        assert!(took < Duration::from_secs(6), "{took:?}");
    }
}
