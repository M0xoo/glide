//! The `claude` child process: a stdin writer, and reader threads that turn its output
//! into [`AgentEvent`]s on a channel.

use super::parse;
use crate::cli_env::child_path;
use crate::{AgentEvent, Session, Started};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

const STDERR_TAIL_LINES: usize = 20;

pub fn spawn(binary: &str, args: &[String], cwd: &Path) -> Result<Started, String> {
    std::fs::create_dir_all(cwd).map_err(|e| format!("can't create {}: {e}", cwd.display()))?;
    let mut child = Command::new(binary)
        .args(args)
        .current_dir(cwd)
        .env("PATH", child_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't start {binary}: {e}"))?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
        let _ = child.kill();
        return Err("claude started without stdio pipes".into());
    };
    let (tx, rx) = channel();
    let child = Arc::new(Mutex::new(child));
    let alive = Arc::new(AtomicBool::new(true));
    let tail = Arc::new(Mutex::new(VecDeque::new()));
    read_stderr(stderr, tail.clone());
    read_stdout(stdout, tx, Exit { child: child.clone(), alive: alive.clone(), tail });
    Ok((Box::new(ClaudeSession { stdin: Mutex::new(Some(stdin)), child, alive, next_request: AtomicU64::new(1) }), rx))
}

struct ClaudeSession {
    stdin: Mutex<Option<ChildStdin>>,
    child: Arc<Mutex<Child>>,
    alive: Arc<AtomicBool>,
    next_request: AtomicU64,
}

impl ClaudeSession {
    fn write(&self, line: Value) {
        let mut guard = self.stdin.lock().unwrap_or_else(|p| p.into_inner());
        let Some(stdin) = guard.as_mut() else { return };
        if writeln!(stdin, "{line}").and_then(|()| stdin.flush()).is_err() {
            *guard = None; // The process is gone; the reader reports how it ended.
        }
    }
}

impl Session for ClaudeSession {
    fn send(&self, text: &str) {
        self.write(json!({
            "type": "user",
            "message": { "role": "user", "content": [{ "type": "text", "text": text }] },
        }));
    }

    fn send_with_image(&self, text: &str, jpeg_base64: &str) {
        self.write(user_with_image(text, jpeg_base64));
    }

    fn interrupt(&self) {
        let id = self.next_request.fetch_add(1, Ordering::Relaxed);
        self.write(json!({
            "type": "control_request",
            "request_id": format!("glide-{id}"),
            "request": { "subtype": "interrupt" },
        }));
    }

    fn kill(&self) {
        // The process first: a message being written to one that isn't reading holds `stdin`.
        let _ = self.child.lock().unwrap_or_else(|p| p.into_inner()).kill();
        self.stdin.lock().unwrap_or_else(|p| p.into_inner()).take();
        self.alive.store(false, Ordering::Release);
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
}

impl Drop for ClaudeSession {
    fn drop(&mut self) {
        self.kill();
    }
}

fn user_with_image(text: &str, jpeg_base64: &str) -> Value {
    json!({
        "type": "user",
        "message": { "role": "user", "content": [
            { "type": "text", "text": text },
            { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": jpeg_base64 } },
        ] },
    })
}

/// What the stdout reader needs to report the process's end.
struct Exit {
    child: Arc<Mutex<Child>>,
    alive: Arc<AtomicBool>,
    tail: Arc<Mutex<VecDeque<String>>>,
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

fn read_stdout(stdout: std::process::ChildStdout, tx: Sender<AgentEvent>, exit: Exit) {
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            for ev in parse::event(&v) {
                if tx.send(ev).is_err() {
                    return; // Nobody listens any more.
                }
            }
        }
        exit.alive.store(false, Ordering::Release);
        let code = exit.child.lock().unwrap_or_else(|p| p.into_inner()).wait().ok().and_then(|s| s.code());
        let tail = exit.tail.lock().unwrap_or_else(|p| p.into_inner()).iter().cloned().collect::<Vec<_>>().join("\n");
        if code != Some(0) && !tail.trim().is_empty() {
            let _ = tx.send(AgentEvent::Error(tail));
        }
        let _ = tx.send(AgentEvent::Exited(code));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn killing_it_doesnt_wait_for_a_message_going_in() {
        // Stop is pressed on the UI thread while a screenshot is being written to a CLI that
        // is still starting.
        let (s, _rx) = spawn("/bin/sleep", &["3".into()], &std::env::temp_dir()).unwrap();
        let s: Arc<dyn Session> = Arc::from(s);
        let writer = s.clone();
        std::thread::spawn(move || writer.send_with_image("q", &"A".repeat(400_000)));
        std::thread::sleep(std::time::Duration::from_millis(200));
        let since = std::time::Instant::now();
        s.kill();
        assert!(since.elapsed().as_millis() < 500, "{:?}", since.elapsed());
    }

    #[test]
    fn a_picture_goes_after_the_words_as_an_image_block() {
        let v = user_with_image("what's this?", "AAAA");
        let content = &v["message"]["content"];
        assert_eq!(content[0]["text"], "what's this?");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["media_type"], "image/jpeg");
        assert_eq!(content[1]["source"]["data"], "AAAA");
    }
}
