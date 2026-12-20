//! An optional record of what Glide did, one JSON object per line, for end-to-end tests and
//! for looking into a run afterwards: `GLIDE_TRACE=/path/to/trace.jsonl`.
//!
//! Lines (all carry `t`, ms since 1970):
//! - `{"kind":"phase","phase":"Acting"}` when the phase changes;
//! - `{"kind":"submit","text":…}` what the user typed or said;
//! - `{"kind":"tool","name":…,"args":…,"ms":…,"error":…,"result":…}` each tool call;
//! - `{"kind":"review","prompt":…,"confirm":true|false}` a confirmation or question opens;
//! - `{"kind":"reply","text":…}` an answer shows in the panel;
//! - `{"kind":"takeover","signal":…}` the user's input that paused Glide.

use glide_core::{Phase, ReviewKind, Snapshot};
use serde_json::{json, Value};
use std::fs::File;
use std::io::Write;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// The longest tool result kept per line.
const RESULT_CHARS: usize = 400;

pub struct Trace {
    file: Mutex<File>,
    seen: Mutex<Seen>,
}

/// What the last snapshot showed, so only changes are written.
#[derive(Default)]
struct Seen {
    phase: Option<String>,
    review: Option<u64>,
    reply: Option<u64>,
}

impl Trace {
    /// The trace asked for in `GLIDE_TRACE`, if any.
    pub fn from_env() -> Option<Trace> {
        let path = std::env::var_os("GLIDE_TRACE")?;
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
        Some(Trace { file: Mutex::new(file), seen: Mutex::new(Seen::default()) })
    }

    fn write(&self, mut line: Value) {
        let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        line["t"] = json!(t);
        let mut f = self.file.lock().unwrap_or_else(|p| p.into_inner());
        let _ = writeln!(f, "{line}");
    }

    pub fn submit(&self, text: &str) {
        self.write(json!({ "kind": "submit", "text": text }));
    }

    /// Hands-free, the turn ended: the words so far and how long the user had been quiet.
    pub fn heard(&self, text: &str, quiet_ms: u64) {
        self.write(json!({ "kind": "heard", "text": text, "quiet_ms": quiet_ms }));
    }

    /// A voice event worth timing (the test's recording ended, the recognizer finalized).
    pub fn voice(&self, event: &str, text: Option<&str>, ms: Option<u64>) {
        self.write(json!({ "kind": "voice", "event": event, "text": text, "ms": ms }));
    }

    /// Glide did something on screen (a key, a click), as it happened.
    pub fn action(&self, what: &str) {
        self.write(json!({ "kind": "action", "what": what }));
    }

    /// Who had the keyboard while Glide took it back from its panel (`stage`: what it just did).
    pub fn keys(&self, stage: &str, panel_has_keys: bool, on_glide: bool, whereabouts: &str) {
        self.write(json!({ "kind": "keys", "stage": stage, "panel_has_keys": panel_has_keys, "on_glide": on_glide, "who": whereabouts }));
    }

    /// An `act` call's actions run as the model wrote them: how many, and why it stopped early.
    pub fn early(&self, ran: usize, held: Option<&str>) {
        self.write(json!({ "kind": "early", "ran": ran, "held": held }));
    }

    pub fn error(&self, message: &str) {
        self.write(json!({ "kind": "error", "message": message }));
    }

    pub fn tool(&self, name: &str, args: &Value, ms: u64, error: bool, result: &str) {
        let result: String = result.chars().take(RESULT_CHARS).collect();
        self.write(json!({ "kind": "tool", "name": name, "args": args, "ms": ms, "error": error, "result": result }));
    }

    /// The user's input that paused Glide (`signal`), and where Glide had left the pointer.
    pub fn takeover(&self, signal: &str, glide_cursor: Option<(f64, f64)>) {
        self.write(json!({ "kind": "takeover", "signal": signal, "glide_cursor": glide_cursor }));
    }

    /// Note what changed since the last snapshot.
    pub fn snapshot(&self, snap: &Snapshot) {
        let mut seen = self.seen.lock().unwrap_or_else(|p| p.into_inner());
        let phase = phase_name(&snap.phase);
        if seen.phase.as_deref() != Some(phase.as_str()) {
            self.write(json!({ "kind": "phase", "phase": phase }));
            seen.phase = Some(phase);
        }
        let review = snap.review.as_ref().map(|r| r.id);
        if review != seen.review {
            if let Some(r) = &snap.review {
                let confirm = matches!(r.kind, ReviewKind::Confirm { .. });
                self.write(json!({ "kind": "review", "prompt": r.prompt, "detail": r.detail, "confirm": confirm }));
            }
            seen.review = review;
        }
        let reply = snap.reply.as_ref().map(|r| r.id);
        if reply != seen.reply {
            if let Some(r) = &snap.reply {
                self.write(json!({ "kind": "reply", "text": r.text }));
            }
            seen.reply = reply;
        }
    }
}

fn phase_name(p: &Phase) -> String {
    match p {
        Phase::Paused { took_over: true } => "TookOver".into(),
        Phase::Paused { .. } => "Paused".into(),
        Phase::Offline { .. } => "Offline".into(),
        other => format!("{other:?}"),
    }
}
