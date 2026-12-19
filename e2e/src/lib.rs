//! End-to-end tests for Glide on a real Mac: the real microphone, the real speakers, the real app.
//!
//! They need what a user's Mac has and CI doesn't (a mic, speakers, Glide's Microphone grant), so
//! every test is `#[ignore]`d; run them with `scripts/e2e.sh` (or
//! `cargo test -p glide-e2e -- --ignored --test-threads=1`). Each case writes its measurements to
//! `target/e2e/report.jsonl`, so changes can be compared run to run.
//!
//! How the mic is reached: macOS only lets an app the user allowed use the microphone. The rig
//! wraps the speech helper in a bundle with Glide's identifier, signed with the same certificate
//! as the user's Glide, and launches it through LaunchServices, so Glide's grant applies.

pub mod agent;
pub mod app;
pub mod copy;
pub mod fixtures;
pub mod helper;
pub mod metrics;
pub mod report;
pub mod speakers;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

/// The workspace root.
pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// `GLIDE_E2E_QUIET=1`: run the app cases without this Mac's screen, mic or speakers (the
/// engine on a simulated desktop, a virtual mic carrying the test recordings). Cases that need
/// the speakers (echo cancellation) are skipped.
pub fn quiet() -> bool {
    std::env::var("GLIDE_E2E_QUIET").is_ok_and(|v| v == "1")
}

/// `target/e2e`: fixtures, probe bundles, logs and the report.
pub fn out_dir() -> PathBuf {
    let d = root().join("target/e2e");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The code-signing identity Glide's permissions belong to: `GLIDE_SIGN_IDENTITY`, else the
/// "Glide Local Signing" certificate that local builds use.
pub fn sign_identity() -> String {
    if let Ok(id) = std::env::var("GLIDE_SIGN_IDENTITY") {
        if !id.is_empty() {
            return id;
        }
    }
    let out = run("security", &["find-identity", "-p", "codesigning"]);
    out.lines()
        .find(|l| l.contains("\"Glide Local Signing\""))
        .and_then(|l| l.split_whitespace().nth(1))
        .map(str::to_string)
        .expect("no signing identity: set GLIDE_SIGN_IDENTITY to the one Glide.app is signed with")
}

/// Runs a command, panics with its output if it fails, returns stdout.
pub fn run(cmd: &str, args: &[&str]) -> String {
    let out = Command::new(cmd).args(args).output().unwrap_or_else(|e| panic!("{cmd}: {e}"));
    assert!(out.status.success(), "{cmd} {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Polls `f` every 50 ms until it returns `Some` or `timeout` passes.
pub fn wait_for<T>(timeout: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + timeout;
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() > end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
