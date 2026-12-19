//! `target/e2e/report.jsonl`: one line per case run, with its measurements, so runs before and
//! after a change can be compared (`scripts/e2e.sh` prints the latest as a table).

use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::out_dir;

/// Appends a case's result.
pub fn record(case: &str, passed: bool, measurements: Value) {
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(crate::root())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let model = std::env::var("GLIDE_VOICE_MODEL").unwrap_or_else(|_| "speech".into());
    let case = if crate::quiet() { format!("{case} (quiet)") } else { case.to_string() };
    let line = json!({ "case": case, "passed": passed, "at": at, "commit": commit, "model": model, "m": measurements });
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out_dir().join("report.jsonl"))
        .unwrap();
    writeln!(f, "{line}").unwrap();
}
