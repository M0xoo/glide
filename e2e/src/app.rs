//! The real Glide app, with its own settings and two stand-ins:
//! - the speech helper runs behind a wrapper that copies its events to a log;
//! - `claude` is a stub that records what Glide sends and never answers, so a test sees exactly
//!   which requests Glide would have acted on, without anything happening on screen.
//!
//! The user's own Glide is quit for the test and started again afterwards.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

use crate::helper::Event;
use crate::{out_dir, root, wait_for};

pub struct GlideApp {
    dir: PathBuf,
    voice_log: PathBuf,
    claude_log: PathBuf,
    user_had_glide: bool,
    /// Quiet runs: the engine in this process, on a simulated desktop.
    engine: Option<glide_engine::Engine>,
}

/// The Glide.app under test: `GLIDE_E2E_APP`, else `target/Glide.app` (`scripts/bundle.sh`).
pub fn app_path() -> PathBuf {
    std::env::var_os("GLIDE_E2E_APP").map(PathBuf::from).unwrap_or_else(|| root().join("target/Glide.app"))
}

pub fn glide_running() -> bool {
    Command::new("pgrep").args(["-x", "glide"]).output().map(|o| o.status.success()).unwrap_or(false)
}

pub fn quit_glide() {
    let _ = Command::new("osascript").args(["-e", "quit app id \"dev.glide.Glide\""]).status();
    if wait_for(Duration::from_secs(5), || (!glide_running()).then_some(())).is_none() {
        let _ = Command::new("pkill").args(["-x", "glide"]).status();
        wait_for(Duration::from_secs(3), || (!glide_running()).then_some(()));
    }
}

fn seed(dir: &Path, support: &[(&str, String)]) {
    for (name, text) in support {
        std::fs::write(dir.join("support").join(name), text).unwrap();
    }
}

/// A stand-in for Claude Code: each line Glide sends, stamped with when it arrived (ms since
/// 1970), and no answer. Glide's head-start judge (its own small session) gets the real one.
fn stub_claude(log: &Path) -> String {
    let marker = glide_engine::JUDGE_PROMPT_START;
    format!(
        "for a in \"$@\"; do case \"$a\" in \"{marker}\"*) exec '{}' \"$@\";; esac; done\nperl -MTime::HiRes=time -ne '$|=1; printf \"%d %s\", time()*1000, $_' >> '{}'",
        crate::agent::real_claude().display(),
        log.display()
    )
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/bash\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl GlideApp {
    /// Launches Glide with voice on and `env`, and waits until it is listening hands-free.
    pub fn launch(label: &str, env: &[(&str, String)]) -> GlideApp {
        Self::launch_seeded(label, env, &[])
    }

    /// [`GlideApp::launch`], with these files in Glide's support folder first (what it learned
    /// before: `pauses.tsv`, `learned-words.tsv`).
    pub fn launch_seeded(label: &str, env: &[(&str, String)], support: &[(&str, String)]) -> GlideApp {
        if crate::quiet() {
            return Self::launch_quiet(label, env, support);
        }
        let app = app_path();
        assert!(app.exists(), "{} is missing: run scripts/bundle.sh debug first", app.display());
        let user_had_glide = glide_running();
        quit_glide();

        let dir = out_dir().join("app").join(label);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("support")).unwrap();
        std::fs::write(dir.join("support/settings.json"), json!({ "voice": true }).to_string()).unwrap();
        seed(&dir, support);
        let voice_log = dir.join("voice.jsonl");
        let claude_log = dir.join("claude.jsonl");
        std::fs::write(&voice_log, "").unwrap();
        std::fs::write(&claude_log, "").unwrap();
        let helper = app.join("Contents/MacOS/glide-voice");
        script(&dir.join("voice.sh"), &format!("'{}' \"$@\" | tee -a '{}'", helper.display(), voice_log.display()));
        // Each line Glide sends, stamped with when it arrived (ms since 1970).
        script(&dir.join("claude.sh"), &stub_claude(&claude_log));

        let mut open = Command::new("open");
        open.args(["-n", "-a"]).arg(&app);
        let mut all: Vec<(String, String)> = vec![
            ("GLIDE_SUPPORT_DIR".into(), dir.join("support").display().to_string()),
            ("GLIDE_VOICE_HELPER".into(), dir.join("voice.sh").display().to_string()),
            ("GLIDE_CLAUDE_BIN".into(), dir.join("claude.sh").display().to_string()),
            // Apple's words, unless the case (or the run) asks for Claude Code's dictation.
            ("GLIDE_AGENT_VOICE".into(), std::env::var("GLIDE_AGENT_VOICE").unwrap_or("off".into())),
        ];
        // Helper settings from the test run (e.g. GLIDE_VOICE_MODEL=dictation) go through.
        all.extend(std::env::vars().filter(|(k, _)| k.starts_with("GLIDE_VOICE_") && !env.iter().any(|(e, _)| e == k)));
        all.retain(|(k, _)| !env.iter().any(|(e, _)| e == k));
        all.extend(env.iter().map(|(k, v)| (k.to_string(), v.clone())));
        for (k, v) in &all {
            open.args(["--env", &format!("{k}={v}")]);
        }
        assert!(open.status().unwrap().success(), "couldn't open {}", app.display());
        let g = GlideApp { dir, voice_log, claude_log, user_had_glide, engine: None };
        let listening = wait_for(Duration::from_secs(40), || g.voice_events().iter().any(|e| e.kind() == "listening").then_some(()));
        assert!(listening.is_some(), "Glide didn't start listening hands-free: {:?}", g.voice_events());
        g
    }

    /// Like [`GlideApp::launch`], but nothing on this Mac is used: Glide's engine runs in this
    /// process on a simulated desktop, and the speech helper hears a virtual mic (a quiet room
    /// plus the test's recordings) instead of the real one. The user's Glide keeps running.
    pub fn launch_quiet(label: &str, env: &[(&str, String)], support: &[(&str, String)]) -> GlideApp {
        let dir = out_dir().join("quiet").join(label);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("support")).unwrap();
        std::fs::write(dir.join("support/settings.json"), json!({ "voice": true }).to_string()).unwrap();
        seed(&dir, support);
        let (voice_log, claude_log) = (dir.join("voice.jsonl"), dir.join("claude.jsonl"));
        std::fs::write(&voice_log, "").unwrap();
        std::fs::write(&claude_log, "").unwrap();
        let helper = root().join("target/debug/glide-voice");
        assert!(helper.exists(), "{} is missing: cargo build -p glide-voice", helper.display());
        script(&dir.join("voice.sh"), &format!("'{}' \"$@\" | tee -a '{}'", helper.display(), voice_log.display()));
        script(&dir.join("claude.sh"), &stub_claude(&claude_log));
        let mut all: Vec<(String, String)> = vec![
            ("GLIDE_SUPPORT_DIR".into(), dir.join("support").display().to_string()),
            ("GLIDE_VOICE_HELPER".into(), dir.join("voice.sh").display().to_string()),
            ("GLIDE_CLAUDE_BIN".into(), dir.join("claude.sh").display().to_string()),
            // Apple's words, unless the case (or the run) asks for Claude Code's dictation.
            ("GLIDE_AGENT_VOICE".into(), std::env::var("GLIDE_AGENT_VOICE").unwrap_or("off".into())),
            ("GLIDE_TRACE".into(), dir.join("trace.jsonl").display().to_string()),
            ("GLIDE_VOICE_VIRTUAL_MIC".into(), "1".into()),
            // No names heard ahead of time (this Mac's own files) unless a case gives some.
            ("GLIDE_NAMES".into(), String::new()),
        ];
        all.extend(env.iter().map(|(k, v)| (k.to_string(), v.clone())));
        // Cases run one at a time; what one case set mustn't leak into the next.
        for k in ["GLIDE_VOICE_INJECT", "GLIDE_VOICE_INJECT_DIR", "GLIDE_VOICE_INJECT_SOLO", "GLIDE_VOICE_AEC", "GLIDE_VOICE", "GLIDE_NAMES_AFTER_MS", "GLIDE_HEAD_START"] {
            std::env::remove_var(k);
        }
        for (k, v) in &all {
            std::env::set_var(k, v);
        }
        let engine = glide_engine::Engine::new(std::sync::Arc::new(glide_sim::SimDesktop::default()), |_| {}).expect("engine");
        engine.start();
        let g = GlideApp { dir, voice_log, claude_log, user_had_glide: false, engine: Some(engine) };
        let listening = wait_for(Duration::from_secs(40), || g.voice_events().iter().any(|e| e.kind() == "listening").then_some(()));
        assert!(listening.is_some(), "Glide didn't start listening hands-free: {:?}", g.voice_events());
        g
    }

    /// The helper's events so far (times are not tracked here).
    pub fn voice_events(&self) -> Vec<Event> {
        std::fs::read_to_string(&self.voice_log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .map(|json| Event { json })
            .collect()
    }

    /// Every user message Glide sent to Claude: (when, ms since 1970; the words the user said).
    pub fn sent_to_claude(&self) -> Vec<(u64, String)> {
        std::fs::read_to_string(&self.claude_log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (t, json) = l.split_once(' ')?;
                Some((t.parse().ok()?, serde_json::from_str::<Value>(json).ok()?))
            })
            .filter(|(_, m)| m["type"] == "user")
            .map(|(t, m)| {
                let text = match &m["message"]["content"] {
                    Value::String(s) => s.clone(),
                    Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(" "),
                    _ => String::new(),
                };
                // What Glide adds about the screen ("[In front] Safari — …") isn't what was said.
                // Notes Glide puts before them ("[Meanwhile] …") go too.
                let mut said = text.as_str();
                while said.starts_with('[') {
                    said = match said.split_once("\n\n") {
                        Some((_, rest)) => rest,
                        // "[Said while you were working] …": the tag, then the words.
                        None => said.split_once("] ").map_or("", |(_, rest)| rest),
                    };
                }
                // …and the screen it sends after them ("[Screen now] …").
                let said = said.split("\n\n[Screen now]").next().unwrap_or(said);
                // …and the recognizer's other readings ("(Heard by voice; …)" or, with none, "(Heard by voice.)").
                let said = said.split("\n(Heard by voice").next().unwrap_or(said).to_string();
                (t, said)
            })
            .collect()
    }

    /// Just the texts sent to Claude.
    pub fn requests(&self) -> Vec<String> {
        self.sent_to_claude().into_iter().map(|(_, t)| t).collect()
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for GlideApp {
    fn drop(&mut self) {
        if let Some(engine) = self.engine.take() {
            engine.shutdown();
            return;
        }
        quit_glide();
        if self.user_had_glide {
            let installed = Path::new("/Applications/Glide.app");
            let mut open = Command::new("open");
            if installed.exists() { open.arg(installed) } else { open.args(["-b", "dev.glide.Glide"]) };
            let _ = open.status();
        }
    }
}
