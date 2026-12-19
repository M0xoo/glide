//! The speech helper (`glide-voice`), run as Glide so it may use the microphone.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use serde_json::Value;

use crate::{out_dir, root, run, sign_identity, wait_for};

/// One event from the helper.
#[derive(Debug, Clone)]
pub struct Event {
    pub json: Value,
}

/// Now, in ms since 1970 (the helper stamps its events the same way).
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Event {
    /// When the helper sent it (ms since 1970).
    pub fn t(&self) -> u64 {
        self.json["t"].as_u64().unwrap_or(0)
    }

    pub fn kind(&self) -> &str {
        self.json["type"].as_str().unwrap_or("")
    }
}

/// A running helper. Commands go in through a pipe; events come out into a file, read as they
/// arrive.
pub struct Helper {
    launcher: Child,
    commands: File,
    events_path: PathBuf,
    read: usize,
    events: Vec<Event>,
}

/// A bundle with Glide's identifier holding `binary`, signed like the user's Glide.
pub fn probe_bundle(name: &str, binary: &Path) -> PathBuf {
    let app = out_dir().join(format!("{name}.app"));
    let _ = std::fs::remove_dir_all(&app);
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::copy(binary, app.join("Contents/MacOS/glide-voice")).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.glide.Glide</string>
<key>CFBundleExecutable</key><string>glide-voice</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSUIElement</key><true/>
<key>NSMicrophoneUsageDescription</key><string>Glide end-to-end test</string>
</dict></plist>"#,
    )
    .unwrap();
    run("codesign", &["--force", "--sign", &sign_identity(), app.to_str().unwrap()]);
    app
}

/// The helper cargo built (`target/debug/glide-voice`, or `GLIDE_E2E_HELPER`).
pub fn built_helper() -> PathBuf {
    std::env::var_os("GLIDE_E2E_HELPER")
        .map(PathBuf::from)
        .unwrap_or_else(|| root().join("target/debug/glide-voice"))
}

impl Helper {
    /// Launches the helper as Glide with `env` and waits until its model is ready.
    pub fn launch(label: &str, env: &[(&str, String)]) -> Helper {
        let _ = Command::new("pkill").args(["-f", "GlideE2EProbe.app"]).status();
        let app = probe_bundle("GlideE2EProbe", &built_helper());
        let dir = out_dir().join("runs");
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join(format!("{label}.in"));
        let events_path = dir.join(format!("{label}.jsonl"));
        let _ = std::fs::remove_file(&fifo);
        run("mkfifo", &[fifo.to_str().unwrap()]);
        std::fs::write(&events_path, "").unwrap();
        let mut open = Command::new("open");
        open.args(["-n", "-W"]);
        // Helper settings from the test run (e.g. GLIDE_VOICE_MODEL=dictation) go through.
        for (k, v) in std::env::vars().filter(|(k, _)| k.starts_with("GLIDE_VOICE_")) {
            if !env.iter().any(|(e, _)| *e == k) {
                open.args(["--env", &format!("{k}={v}")]);
            }
        }
        for (k, v) in env {
            open.args(["--env", &format!("{k}={v}")]);
        }
        open.arg("--stdin").arg(&fifo).arg("--stdout").arg(&events_path);
        open.arg("--stderr").arg(dir.join(format!("{label}.err")));
        let launcher = open.arg(&app).spawn().expect("open");
        // Opening the pipe waits until the helper opens its end.
        let commands = OpenOptions::new().write(true).open(&fifo).unwrap();
        let mut h = Helper { launcher, commands, events_path, read: 0, events: vec![] };
        let ready = h.wait(Duration::from_secs(60), |e| e.kind() == "ready" || e.kind() == "error");
        let ready = ready.unwrap_or_else(|| panic!("the helper didn't start: {:?}", h.events));
        assert_eq!(ready.kind(), "ready", "helper failed: {}", ready.json);
        h
    }

    pub fn send(&mut self, cmd: &str) {
        writeln!(self.commands, "{cmd}").unwrap();
        self.commands.flush().unwrap();
    }

    /// Reads new events from the file.
    pub fn poll(&mut self) -> &[Event] {
        let text = std::fs::read_to_string(&self.events_path).unwrap_or_default();
        let Some(complete) = text.rfind('\n') else { return &self.events };
        for line in text[self.read..=complete].lines() {
            if let Ok(json) = serde_json::from_str::<Value>(line) {
                self.events.push(Event { json });
            }
        }
        self.read = complete + 1;
        &self.events
    }

    /// Waits for the first event (from now on) that matches.
    pub fn wait(&mut self, timeout: Duration, pred: impl Fn(&Event) -> bool) -> Option<Event> {
        let from = self.poll().len();
        wait_for(timeout, || self.poll()[from..].iter().find(|e| pred(e)).cloned())
    }

    /// Events so far.
    pub fn events(&mut self) -> Vec<Event> {
        self.poll().to_vec()
    }

    /// Gives the recognizer the same hints Glide does: the installed apps' names.
    pub fn send_app_hints(&mut self) {
        self.send(&format!("context {}", glide_desktop::apps::app_names().join("\t")));
    }

    /// `start`, waiting until an utterance takes the audio.
    pub fn start_listening(&mut self) {
        self.send("start");
        let e = self.wait(Duration::from_secs(10), |e| e.kind() == "listening" || e.kind() == "error");
        let e = e.expect("no `listening` after start");
        assert_eq!(e.kind(), "listening", "couldn't listen: {}", e.json);
    }

    /// `stop`, waiting until everything said has been delivered.
    pub fn stop_listening(&mut self) {
        self.send("stop");
        self.wait(Duration::from_secs(10), |e| e.kind() == "ended");
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.send("quit");
        if wait_for(Duration::from_secs(5), || self.launcher.try_wait().ok().flatten()).is_none() {
            let _ = self.launcher.kill();
            let _ = Command::new("pkill").args(["-f", "GlideE2EProbe.app"]).status();
        }
    }
}
