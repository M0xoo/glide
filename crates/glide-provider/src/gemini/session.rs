//! The `gemini --acp` child process: a stdin writer shared by Glide's calls and the reader
//! thread (which answers the agent's requests), and reader threads that drive the
//! [`acp::Machine`] and pass its events on.

use super::acp::{self, Machine, Step};
use super::config;
use crate::{AgentEvent, Session, SessionSpec, Started};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const STDERR_TAIL_LINES: usize = 20;

/// Start a session; `user_gemini` is the user's own `~/.gemini` (for their sign-in).
pub fn spawn(binary: &str, path: String, spec: &SessionSpec, user_gemini: &Path) -> Result<Started, String> {
    let files = config::write_files(spec, user_gemini)?;
    let (set, remove) = config::env(&files, path);
    let mut cmd = Command::new(binary);
    cmd.args(config::args(spec)).current_dir(&spec.cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in set {
        cmd.env(k, v);
    }
    for k in remove {
        cmd.env_remove(k);
    }
    let mut child = cmd.spawn().map_err(|e| format!("can't start {binary}: {e}"))?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
        let _ = child.kill();
        return Err("gemini started without stdio pipes".into());
    };
    let (machine, init) = Machine::new(&spec.cwd.display().to_string(), spec.mcp.clone());
    let (tx, rx) = channel();
    let shared = Arc::new(Shared {
        machine: Mutex::new(machine),
        stdin: Mutex::new(Some(stdin)),
        child: Mutex::new(child),
        alive: AtomicBool::new(true),
        tx: Mutex::new(Some(tx)),
    });
    shared.write(&[init]);
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    read_stderr(stderr, tail.clone());
    read_stdout(stdout, shared.clone(), tail);
    Ok((Box::new(GeminiSession { shared }), rx))
}

struct Shared {
    machine: Mutex<Machine>,
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    alive: AtomicBool,
    /// Taken once the process has ended, so Glide's receiver sees the channel close.
    tx: Mutex<Option<Sender<AgentEvent>>>,
}

impl Shared {
    fn write(&self, lines: &[Value]) {
        let mut guard = self.stdin.lock().unwrap_or_else(|p| p.into_inner());
        let Some(stdin) = guard.as_mut() else { return };
        for line in lines {
            if writeln!(stdin, "{line}").and_then(|()| stdin.flush()).is_err() {
                *guard = None; // The process is gone; the reader reports how it ended.
                return;
            }
        }
    }

    /// Apply a step: write its lines (in order, before anything a later step writes), pass its
    /// events on, stop the process if the session can't go on.
    fn apply(&self, step: Step) {
        self.write(&step.out);
        if let Some(tx) = self.tx.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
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
    fn step(&self, f: impl FnOnce(&mut Machine) -> Step) {
        let mut m = self.machine.lock().unwrap_or_else(|p| p.into_inner());
        let step = f(&mut m);
        self.apply(step);
    }

    fn kill(&self) {
        // The process first: a message being written to one that isn't reading holds `stdin`.
        let _ = self.child.lock().unwrap_or_else(|p| p.into_inner()).kill();
        self.stdin.lock().unwrap_or_else(|p| p.into_inner()).take();
        self.alive.store(false, Ordering::Release);
    }
}

struct GeminiSession {
    shared: Arc<Shared>,
}

impl Session for GeminiSession {
    fn send(&self, text: &str) {
        self.shared.step(|m| m.send(acp::user_blocks(text, None)));
    }

    fn send_with_image(&self, text: &str, jpeg_base64: &str) {
        self.shared.step(|m| m.send(acp::user_blocks(text, Some(jpeg_base64))));
    }

    fn interrupt(&self) {
        self.shared.step(Machine::interrupt);
    }

    fn kill(&self) {
        self.shared.kill();
    }

    fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }
}

impl Drop for GeminiSession {
    fn drop(&mut self) {
        self.shared.kill();
    }
}

fn read_stderr(stderr: std::process::ChildStderr, tail: Arc<Mutex<VecDeque<String>>>) {
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut t = tail.lock().unwrap_or_else(|p| p.into_inner());
            t.push_back(line);
            if t.len() > STDERR_TAIL_LINES {
                t.pop_front();
            }
        }
    });
}

fn read_stdout(stdout: std::process::ChildStdout, shared: Arc<Shared>, tail: Arc<Mutex<VecDeque<String>>>) {
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            shared.step(|m| m.on_message(&v, Instant::now()));
        }
        shared.alive.store(false, Ordering::Release);
        shared.stdin.lock().unwrap_or_else(|p| p.into_inner()).take();
        let code = shared.child.lock().unwrap_or_else(|p| p.into_inner()).wait().ok().and_then(|s| s.code());
        let tail = tail.lock().unwrap_or_else(|p| p.into_inner()).iter().cloned().collect::<Vec<_>>().join("\n");
        // Killed (no code) or a clean exit says nothing worth showing; a crash shows its stderr.
        let Some(tx) = shared.tx.lock().unwrap_or_else(|p| p.into_inner()).take() else { return };
        if code.is_some_and(|c| c != 0) && !tail.trim().is_empty() {
            let _ = tx.send(AgentEvent::Error(tail));
        }
        let _ = tx.send(AgentEvent::Exited(code));
    });
}
