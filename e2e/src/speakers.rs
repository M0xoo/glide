//! The Mac's speakers: a fixed volume for comparable runs, and playback.

use std::path::Path;
use std::process::{Child, Command};

use crate::run;

/// Sets the output volume for the test and puts the user's back when dropped.
pub struct Volume {
    before: String,
    muted: bool,
}

impl Volume {
    /// `percent` of full output volume, unmuted.
    pub fn set(percent: u8) -> Self {
        let before = run("osascript", &["-e", "output volume of (get volume settings)"]).trim().to_string();
        let muted = run("osascript", &["-e", "output muted of (get volume settings)"]).trim() == "true";
        run("osascript", &["-e", &format!("set volume output volume {percent} without output muted")]);
        Volume { before, muted }
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        let muted = if self.muted { "with" } else { "without" };
        let _ = Command::new("osascript")
            .args(["-e", &format!("set volume output volume {} {muted} output muted", self.before)])
            .status();
    }
}

/// Plays a file from the speakers and waits for it to end.
pub fn play(path: &Path) {
    let status = Command::new("afplay").arg(path).status().expect("afplay");
    assert!(status.success(), "afplay failed");
}

/// Starts playing a file; wait on the child to let it finish.
pub fn play_async(path: &Path) -> Child {
    Command::new("afplay").arg(path).spawn().expect("afplay")
}

/// The current default output device's name (for the report).
pub fn output_device() -> String {
    let out = run("system_profiler", &["SPAudioDataType"]);
    let mut name = String::new();
    for line in out.lines() {
        let t = line.trim();
        if t.ends_with(':') && !t.starts_with("Audio") && !t.starts_with("Devices") {
            name = t.trim_end_matches(':').to_string();
        }
        if t == "Default Output Device: Yes" {
            return name;
        }
    }
    "unknown".into()
}
