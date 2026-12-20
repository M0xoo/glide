//! The real Glide app driven by the real agent (Claude, on the user's subscription), doing
//! real tasks on this Mac's screen.
//!
//! Requests are typed the way a person does: ⌥Space, the words, Return (System Events). What
//! Glide did comes back through its trace (`GLIDE_TRACE`: phases, tool calls, questions,
//! answers) and what Claude reported (its stream, copied by a wrapper: turns, cost). Glide
//! runs with its own settings (voice off) and the user's Glide is quit for the case and
//! reopened afterwards. Don't touch the mouse or keyboard while a case runs: Glide would
//! (rightly) see you take over.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::app::{app_path, glide_running, quit_glide};
use crate::{out_dir, run, wait_for};

pub struct AgentRun {
    dir: PathBuf,
    trace: PathBuf,
    claude_log: PathBuf,
    user_had_glide: bool,
    /// What the test typed into the panel; any other submission is Glide typing into itself.
    typed: std::sync::Mutex<Vec<String>>,
}

/// The real `claude`: `GLIDE_E2E_CLAUDE`, else where Claude Code installs it.
pub(crate) fn real_claude() -> PathBuf {
    if let Some(p) = std::env::var_os("GLIDE_E2E_CLAUDE") {
        return p.into();
    }
    let home = std::env::var("HOME").unwrap();
    ["/.local/bin/claude", "/.claude/local/claude"]
        .iter()
        .map(|p| PathBuf::from(format!("{home}{p}")))
        .chain([PathBuf::from("/opt/homebrew/bin/claude"), PathBuf::from("/usr/local/bin/claude")])
        .find(|p| p.exists())
        .expect("claude isn't installed: set GLIDE_E2E_CLAUDE")
}

impl AgentRun {
    /// Launch Glide with the real agent and wait until it's ready for a request.
    pub fn launch(label: &str) -> AgentRun {
        Self::start(label, None)
    }

    /// Launch Glide with voice on (hands-free) and the test's "mouth": what [`AgentRun::say`]
    /// says goes into the mic signal (`GLIDE_VOICE_INJECT_DIR`). Waits until it listens.
    /// With `solo`, the room is left out of the mic signal (only what the case says is heard).
    pub fn launch_voice(label: &str, solo: bool) -> AgentRun {
        let r = Self::start(label, Some(solo));
        let ready = r.wait_event(0, Duration::from_secs(60), |e| e["kind"] == "voice" && e["event"] == "ready");
        assert!(ready.is_some(), "Glide's voice never got ready: {:?}", r.events());
        std::thread::sleep(Duration::from_millis(800));
        r
    }

    fn start(label: &str, voice: Option<bool>) -> AgentRun {
        let app = app_path();
        assert!(app.exists(), "{} is missing: run scripts/bundle.sh debug first", app.display());
        let user_had_glide = glide_running();
        quit_glide();
        let dir = out_dir().join("agent").join(label);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("support")).unwrap();
        // GLIDE_E2E_MODEL / GLIDE_E2E_EFFORT: compare models on the same cases.
        let mut settings = json!({ "voice": voice.is_some() });
        for (var, key) in [("GLIDE_E2E_MODEL", "model"), ("GLIDE_E2E_EFFORT", "effort")] {
            if let Ok(v) = std::env::var(var) {
                settings[key] = json!(v);
            }
        }
        std::fs::write(dir.join("support/settings.json"), settings.to_string()).unwrap();
        std::fs::create_dir_all(dir.join("say")).unwrap();
        let trace = dir.join("trace.jsonl");
        let claude_log = dir.join("claude.jsonl");
        std::fs::write(&trace, "").unwrap();
        std::fs::write(&claude_log, "").unwrap();
        let wrapper = dir.join("claude.sh");
        std::fs::write(&wrapper, format!("#!/bin/bash\n'{}' \"$@\" | tee -a '{}'\n", real_claude().display(), claude_log.display())).unwrap();
        run("chmod", &["+x", wrapper.to_str().unwrap()]);
        let status = Command::new("open")
            .args(["-n", "-a"])
            .arg(&app)
            .args(["--env", &format!("GLIDE_SUPPORT_DIR={}", dir.join("support").display())])
            .args(["--env", &format!("GLIDE_TRACE={}", trace.display())])
            .args(["--env", &format!("GLIDE_WATCH_LOG={}", dir.join("watch.jsonl").display())])
            .args(["--env", &format!("GLIDE_CLAUDE_BIN={}", wrapper.display())])
            .args(["--env", &format!("GLIDE_VOICE_INJECT_DIR={}", dir.join("say").display())])
            .args(["--env", &format!("GLIDE_VOICE_INJECT_SOLO={}", if voice == Some(true) { "1" } else { "0" })])
            // Early actions on or off (`GLIDE_EARLY_ACT`), as the test was run with.
            .args(std::env::vars().filter(|(k, _)| k == "GLIDE_EARLY_ACT").flat_map(|(k, v)| ["--env".to_string(), format!("{k}={v}")]))
            .status()
            .unwrap();
        assert!(status.success(), "couldn't open {}", app.display());
        let r = AgentRun { dir, trace, claude_log, user_had_glide, typed: Default::default() };
        let ready = wait_for(Duration::from_secs(60), || (r.phase().as_deref() == Some("Idle")).then_some(()));
        assert!(ready.is_some(), "Glide never got ready: {:?}", r.events());
        r
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Everything traced so far.
    pub fn events(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(&self.trace).unwrap_or_default();
        text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// The latest phase.
    pub fn phase(&self) -> Option<String> {
        self.events().iter().rev().find(|e| e["kind"] == "phase").and_then(|e| e["phase"].as_str().map(str::to_string))
    }

    /// Type into Glide's panel like a person: ⌥Space, the text, Return. Returns the trace index
    /// to read what follows from.
    pub fn type_request(&self, text: &str) -> usize {
        let mark = self.events().len();
        self.typed.lock().unwrap().push(text.to_string());
        let script = format!(
            "tell application \"System Events\"\n key code 49 using option down\n delay 0.6\n keystroke \"{}\"\n delay 0.2\n key code 36\nend tell",
            text.replace('\\', "\\\\").replace('"', "\\\"")
        );
        run("osascript", &["-e", &script]);
        let sent = wait_for(Duration::from_secs(5), || self.events()[mark..].iter().any(|e| e["kind"] == "submit").then_some(()));
        assert!(sent.is_some(), "Glide didn't receive {text:?}");
        mark
    }

    /// Say `text` to Glide (a `say` recording fed into the mic). Returns the trace index from
    /// before it was said and the time (ms since 1970) the speech ended.
    pub fn say(&self, text: &str) -> (usize, u64) {
        let mark = self.events().len();
        let n = std::fs::read_dir(self.dir.join("say")).map(|d| d.count()).unwrap_or(0);
        let part = self.dir.join("say").join(format!("{n:03}.part"));
        run("say", &["-o", part.to_str().unwrap(), "--file-format=AIFF", text]);
        std::fs::rename(&part, part.with_extension("aiff")).unwrap();
        let end = self.wait_event(mark, Duration::from_secs(30), |e| e["kind"] == "voice" && e["event"] == "injected");
        let end = end.unwrap_or_else(|| panic!("the recording of {text:?} never played"));
        // What Glide heard is the user's words, not a stray submission.
        if let Some(sent) = self.wait_event(mark, Duration::from_secs(10), |e| e["kind"] == "submit") {
            self.typed.lock().unwrap().push(sent["text"].as_str().unwrap_or_default().to_string());
        }
        (mark, end["t"].as_u64().unwrap_or(0))
    }

    /// The first thing Glide did on screen after `mark` (a key, a click, …) and when (ms since 1970).
    pub fn first_action(&self, mark: usize, timeout: Duration) -> Option<(String, u64)> {
        let e = self.wait_event(mark, timeout, |e| e["kind"] == "action")?;
        Some((e["what"].as_str().unwrap_or("?").to_string(), e["t"].as_u64()?))
    }

    /// What Glide sent on as the user's words after `mark`.
    pub fn submitted(&self, mark: usize) -> Vec<String> {
        self.events().get(mark..).unwrap_or_default().iter().filter(|e| e["kind"] == "submit").filter_map(|e| e["text"].as_str().map(str::to_string)).collect()
    }

    /// Wait until the agent is done with the request typed at `mark`: it worked, and is now
    /// idle (or waiting on the user, or paused). The final phase, or `None` on timeout.
    pub fn wait_settled(&self, mark: usize, timeout: Duration) -> Option<String> {
        wait_for(timeout, || {
            let events = self.events();
            let after = events.get(mark..).unwrap_or_default();
            let worked = after.iter().any(|e| e["kind"] == "tool");
            let phase = self.phase()?;
            (worked && matches!(phase.as_str(), "Idle" | "Waiting" | "Paused" | "TookOver")).then_some(phase)
        })
    }

    /// Wait for a trace event after `mark` that `pred` accepts.
    pub fn wait_event(&self, mark: usize, timeout: Duration, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        wait_for(timeout, || self.events().get(mark..).unwrap_or_default().iter().find(|e| pred(e)).cloned())
    }

    /// Submissions nobody typed: Glide's own keys that landed in its own panel.
    pub fn stray_submits(&self) -> Vec<String> {
        let typed = self.typed.lock().unwrap().clone();
        self.events()
            .iter()
            .filter(|e| e["kind"] == "submit")
            .filter_map(|e| e["text"].as_str())
            .filter(|t| !typed.iter().any(|y| y.trim() == t.trim()))
            .map(str::to_string)
            .collect()
    }

    /// Tool calls after `mark`.
    pub fn tools(&self, mark: usize) -> Vec<Value> {
        self.events().into_iter().skip(mark).filter(|e| e["kind"] == "tool").collect()
    }

    /// The last answer shown in the panel after `mark`.
    pub fn reply(&self, mark: usize) -> Option<String> {
        self.events().into_iter().skip(mark).rfind(|e| e["kind"] == "reply").and_then(|e| e["text"].as_str().map(str::to_string))
    }

    /// What Claude reported at the end of its turns: (turns, cost in USD), summed.
    pub fn usage(&self) -> (u64, f64) {
        let text = std::fs::read_to_string(&self.claude_log).unwrap_or_default();
        text.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["type"] == "result")
            .fold((0, 0.0), |(t, c), v| (t + v["num_turns"].as_u64().unwrap_or(0), c + v["total_cost_usd"].as_f64().unwrap_or(0.0)))
    }

    /// Measurements for the report: time, tool calls by kind, errors, turns, cost.
    pub fn measure(&self, mark: usize, started: Instant) -> Value {
        let tools = self.tools(mark);
        let count = |n: &str| tools.iter().filter(|t| t["name"] == n).count();
        let (turns, cost) = self.usage();
        json!({
            "secs": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            "tools": tools.len(), "observe": count("observe"), "act": count("act"), "screenshot": count("screenshot"),
            "ran_early": self.events().iter().skip(mark).filter(|e| e["kind"] == "early").filter_map(|e| e["ran"].as_u64()).sum::<u64>(),
            "tool_errors": tools.iter().filter(|t| t["error"] == true).count(),
            "turns": turns, "cost_usd": (cost * 1000.0).round() / 1000.0,
            "stray_submits": self.stray_submits().len(),
        })
    }
}

impl AgentRun {
    /// Fail the case if Glide typed into its own panel at any point.
    pub fn assert_no_stray_submits(&self) {
        let stray = self.stray_submits();
        assert!(stray.is_empty(), "Glide's own keys were sent as the user's words: {stray:?}");
    }
}

impl Drop for AgentRun {
    fn drop(&mut self) {
        quit_glide();
        if self.user_had_glide {
            let _ = Command::new("open").arg("/Applications/Glide.app").status();
        }
    }
}

/// Move the pointer like a hand on the mouse (real events, not Glide's).
pub fn nudge_mouse() {
    let bin = out_dir().join("nudge");
    if !bin.exists() {
        let src = crate::root().join("e2e/assets/nudge.swift");
        run("swiftc", &["-O", "-o", bin.to_str().unwrap(), src.to_str().unwrap()]);
    }
    run(bin.to_str().unwrap(), &[]);
}

/// A word no model would make up, to find what a case typed.
pub fn nonce() -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() % 100_000;
    format!("glide{n}")
}

/// Apps a case uses, put back as they were: quit if the case opened them; documents the case
/// opened are closed without saving (the user's own documents are left alone). Only apps with
/// documents (TextEdit) get AppleScript; others are quit with a signal, so no "wants to
/// control" prompt ever appears.
pub struct Apps {
    before: Vec<(String, bool, Vec<String>)>,
}

/// Apps whose documents the tests look at through AppleScript.
const WITH_DOCUMENTS: &[&str] = &["TextEdit"];

impl Apps {
    pub fn note(names: &[&str]) -> Apps {
        Apps { before: names.iter().map(|n| (n.to_string(), app_running(n), documents(n))).collect() }
    }
}

impl Drop for Apps {
    fn drop(&mut self) {
        for (name, was_running, docs) in &self.before {
            if !app_running(name) {
                continue;
            }
            if !WITH_DOCUMENTS.contains(&name.as_str()) {
                if !was_running {
                    let _ = Command::new("pkill").args(["-x", name]).status();
                }
                continue;
            }
            for d in documents(name).iter().filter(|d| !docs.contains(d)) {
                let _ = osascript(&format!("tell application \"{name}\" to close (every document whose name is \"{d}\") saving no"));
            }
            if !was_running {
                let _ = osascript(&format!("tell application \"{name}\" to quit saving no"));
            }
        }
    }
}

pub fn app_running(name: &str) -> bool {
    Command::new("pgrep").args(["-x", name]).output().is_ok_and(|o| o.status.success())
}

/// Names of an app's open documents (empty for apps without documents or not running).
pub fn documents(name: &str) -> Vec<String> {
    if !WITH_DOCUMENTS.contains(&name) || !app_running(name) {
        return Vec::new();
    }
    osascript(&format!("tell application \"{name}\" to get name of every document"))
        .map(|s| s.trim().split(", ").filter(|d| !d.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// Text of every open TextEdit document, one after another.
pub fn textedit_text() -> String {
    if !app_running("TextEdit") {
        return String::new();
    }
    let script = "set out to \"\"\ntell application \"TextEdit\"\nrepeat with d in documents\nset out to out & (text of d) & linefeed\nend repeat\nend tell\nreturn out";
    osascript(script).unwrap_or_default()
}

pub fn osascript(script: &str) -> Option<String> {
    let out = Command::new("osascript").args(["-e", script]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A Chrome window of its own (a fresh profile under `target/e2e`), so a case never touches
/// the user's browser, tabs or sign-ins. Quit when dropped.
pub struct Browser {
    profile: PathBuf,
}

impl Browser {
    pub fn open(label: &str, url: &str) -> Browser {
        let profile = out_dir().join("chrome").join(label);
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile).unwrap();
        let b = Browser { profile };
        b.quit();
        run(
            "open",
            &[
                "-na",
                "Google Chrome",
                "--args",
                &format!("--user-data-dir={}", b.profile.display()),
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-features=Translate",
                "--window-size=1200,900",
                url,
            ],
        );
        let up = wait_for(Duration::from_secs(20), || b.pid());
        assert!(up.is_some(), "Chrome didn't start");
        std::thread::sleep(Duration::from_secs(3));
        b.front();
        b
    }

    /// The browser's main process.
    fn pid(&self) -> Option<u32> {
        let out = Command::new("pgrep").args(["-f", &format!("Google Chrome --user-data-dir={}", self.profile.display())]).output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().next()?.trim().parse().ok()
    }

    /// Bring this window to the front (an app opened from a background process stays behind
    /// the user's) and check it is: the case's keys must go to the game, not the user's apps.
    pub fn front(&self) {
        let pid = self.pid().expect("Chrome isn't running");
        let script = format!("tell application \"System Events\" to set frontmost of (first process whose unix id is {pid}) to true");
        let front = wait_for(Duration::from_secs(10), || {
            let _ = osascript(&script);
            std::thread::sleep(Duration::from_millis(300));
            let now = osascript("tell application \"System Events\" to get unix id of first process whose frontmost is true")?;
            (now.trim() == pid.to_string()).then_some(())
        });
        assert!(front.is_some(), "couldn't bring the test's Chrome to the front");
    }

    /// The front window's title (a test page reports through it).
    pub fn title(&self) -> Option<String> {
        let pid = self.pid()?;
        osascript(&format!("tell application \"System Events\" to get name of front window of (first process whose unix id is {pid})"))
    }

    fn quit(&self) {
        let _ = Command::new("pkill").args(["-f", &format!("user-data-dir={}", self.profile.display())]).status();
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.quit();
    }
}
