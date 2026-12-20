//! The `codex app-server` child process: a stdin writer, and reader threads that feed its
//! output through [`Conn`] into [`AgentEvent`]s on a channel.

use super::home;
use super::proto::{self, Conn};
use crate::cli_env::child_path;
use crate::{AgentEvent, Session, Started};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

const STDERR_TAIL_LINES: usize = 20;

/// Writes the session's first lines (handshake, thread) once the process is up.
pub type Opening = Box<dyn FnOnce(&mut Conn) -> Vec<Value> + Send>;

pub struct Launch {
    pub binary: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    /// The patched model catalog, removed when the session ends.
    pub catalog: Option<PathBuf>,
    /// Glide's Codex home and the user's, to keep the shared login in step (see [`home`]).
    pub home: Option<(PathBuf, PathBuf)>,
    pub conn: Conn,
    pub opening: Opening,
}

pub fn spawn(l: Launch) -> Result<Started, String> {
    let mut cmd = Command::new(&l.binary);
    cmd.args(&l.args).current_dir(&l.cwd).env("PATH", child_path()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in &l.env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().map_err(|e| format!("can't start {}: {e}", l.binary))?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
        let _ = child.kill();
        return Err("codex started without stdio pipes".into());
    };
    let (tx, rx) = channel();
    let mut conn = l.conn;
    let opening = (l.opening)(&mut conn);
    let shared = Arc::new(Shared {
        conn: Mutex::new(conn),
        stdin: Mutex::new(Some(stdin)),
        child: Mutex::new(child),
        alive: AtomicBool::new(true),
        killed: AtomicBool::new(false),
        tail: Mutex::new(VecDeque::new()),
        catalog: l.catalog,
        events: Mutex::new(tx.clone()),
    });
    shared.write_all(&opening);
    read_stderr(stderr, shared.clone());
    if let Some((own, real)) = l.home {
        keep_login_in_step(own, real, shared.clone());
    }
    read_stdout(stdout, tx, shared.clone());
    watch_for_stalls(shared.clone());
    Ok((Box::new(CodexSession { shared }), rx))
}

struct Shared {
    conn: Mutex<Conn>,
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    alive: AtomicBool,
    killed: AtomicBool,
    tail: Mutex<VecDeque<String>>,
    catalog: Option<PathBuf>,
    /// For events that come from Glide's side (a stop before the thread exists).
    events: Mutex<Sender<AgentEvent>>,
}

impl Shared {
    fn write_all(&self, lines: &[Value]) {
        if lines.is_empty() {
            return;
        }
        let mut guard = self.stdin.lock().unwrap_or_else(|p| p.into_inner());
        let Some(stdin) = guard.as_mut() else { return };
        let mut ok = true;
        for line in lines {
            ok = ok && writeln!(stdin, "{line}").is_ok();
        }
        if !ok || stdin.flush().is_err() {
            *guard = None; // The process is gone; the reader reports how it ended.
        }
    }

    /// Run `f` on the connection and write what it says, in order with other writers.
    fn with_conn(&self, f: impl FnOnce(&mut Conn) -> Vec<Value>) {
        let mut conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let lines = f(&mut conn);
        self.write_all(&lines); // Under the conn lock, so lines go out in the order they were made.
    }

    fn kill(&self) {
        self.killed.store(true, Ordering::Release);
        // The process first: a message being written to one that isn't reading holds `stdin`.
        let _ = self.child.lock().unwrap_or_else(|p| p.into_inner()).kill();
        self.stdin.lock().unwrap_or_else(|p| p.into_inner()).take();
        self.alive.store(false, Ordering::Release);
        if let Some(c) = &self.catalog {
            let _ = std::fs::remove_file(c);
        }
    }
}

struct CodexSession {
    shared: Arc<Shared>,
}

impl Session for CodexSession {
    fn send(&self, text: &str) {
        self.shared.with_conn(|c| c.send(vec![proto::text(text)]));
    }

    fn send_with_image(&self, text: &str, jpeg_base64: &str) {
        self.shared.with_conn(|c| c.send(vec![proto::text(text), proto::jpeg(jpeg_base64)]));
    }

    fn interrupt(&self) {
        let mut events = Vec::new();
        self.shared.with_conn(|c| {
            let (ev, out) = c.interrupt();
            events = ev;
            out
        });
        let tx = self.shared.events.lock().unwrap_or_else(|p| p.into_inner());
        for ev in events {
            let _ = tx.send(ev);
        }
    }

    fn kill(&self) {
        self.shared.kill();
    }

    fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }
}

impl Drop for CodexSession {
    fn drop(&mut self) {
        self.shared.kill();
    }
}

fn read_stderr(stderr: std::process::ChildStderr, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut t = shared.tail.lock().unwrap_or_else(|p| p.into_inner());
            t.push_back(line);
            if t.len() > STDERR_TAIL_LINES {
                t.pop_front();
            }
        }
    });
}

fn read_stdout(stdout: std::process::ChildStdout, tx: Sender<AgentEvent>, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            let (mut events, mut fatal) = (Vec::new(), false);
            shared.with_conn(|c| {
                let (ev, out) = c.on_message(&v);
                events = ev;
                fatal = c.fatal;
                out
            });
            for ev in events {
                if tx.send(ev).is_err() {
                    shared.kill(); // Nobody listens any more.
                    return;
                }
            }
            if fatal {
                // Codex wouldn't start the session; its end below reports `Exited`.
                shared.kill();
            }
        }
        shared.alive.store(false, Ordering::Release);
        let code = shared.child.lock().unwrap_or_else(|p| p.into_inner()).wait().ok().and_then(|s| s.code());
        if let Some(c) = &shared.catalog {
            let _ = std::fs::remove_file(c);
        }
        // Codex logs to stderr as it goes; only a crash we didn't cause is worth showing.
        if code != Some(0) && !shared.killed.load(Ordering::Acquire) {
            let tail = shared.tail.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|l| strip_ansi(l)).collect::<Vec<_>>().join("\n");
            if !tail.trim().is_empty() {
                let _ = tx.send(AgentEvent::Error(tail));
            }
        }
        let _ = tx.send(AgentEvent::Exited(code));
    });
}

/// Stop a turn whose response stream went quiet and carry on in a new one (see
/// [`proto::STALL`]). `GLIDE_CODEX_STALL_MS` sets the wait (tests).
fn watch_for_stalls(shared: Arc<Shared>) {
    let after = std::env::var("GLIDE_CODEX_STALL_MS").ok().and_then(|v| v.parse().ok()).map(std::time::Duration::from_millis).unwrap_or(proto::STALL);
    std::thread::spawn(move || {
        while shared.alive.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let mut events = Vec::new();
            shared.with_conn(|c| {
                if !c.stalled(after) {
                    return Vec::new();
                }
                let (ev, out) = c.restart_stalled();
                events = ev;
                out
            });
            let tx = shared.events.lock().unwrap_or_else(|p| p.into_inner());
            for ev in events {
                let _ = tx.send(ev);
            }
        }
    });
}

/// While the session runs (and once more after), make sure the login Codex uses is the user's
/// own; see [`home::reconcile`].
fn keep_login_in_step(own: PathBuf, real: PathBuf, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        let mut ticks = 0u32;
        while shared.alive.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(250));
            ticks += 1;
            if ticks.is_multiple_of(20) {
                home::reconcile(&own, &real);
            }
        }
        home::reconcile(&own, &real);
    });
}

/// Codex colours its log lines.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_colours_are_dropped() {
        assert_eq!(strip_ansi("\u{1b}[31mERROR\u{1b}[0m bad"), "ERROR bad");
    }
}
