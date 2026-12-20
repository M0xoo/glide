//! Apple's on-device speech recognition (SpeechAnalyzer, macOS 26+) through the `glide-voice`
//! helper, which lives next to Glide's binary (in Glide.app: `Contents/MacOS/glide-voice`).
//!
//! The helper process inherits Glide's privacy permissions (it is Glide's child, inside its
//! bundle), so the microphone prompt names Glide.

use crate::{event, Recognizer, VoiceEvent};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;

pub struct AppleSpeech {
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
}

impl AppleSpeech {
    /// Start the helper. Its events (from `Ready` on) arrive on the receiver.
    pub fn spawn() -> Result<(Self, Receiver<VoiceEvent>), String> {
        let path = helper().ok_or("Voice input isn't installed with this copy of Glide.")?;
        Self::spawn_at(path, &[])
    }

    /// Run the helper at `path` with extra arguments (tests use `--file`).
    pub fn spawn_at(path: PathBuf, args: &[&str]) -> Result<(Self, Receiver<VoiceEvent>), String> {
        let mut child = Command::new(&path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Couldn't start voice input ({}): {e}", path.display()))?;
        let stdin = child.stdin.take().ok_or("voice helper has no stdin")?;
        let stdout = child.stdout.take().ok_or("voice helper has no stdout")?;
        let (tx, rx) = channel();
        std::thread::Builder::new().name("glide-voice".into()).spawn(move || pump(stdout, &tx)).map_err(|e| e.to_string())?;
        Ok((Self { stdin: Mutex::new(stdin), child: Mutex::new(child) }, rx))
    }

    /// Also report what the mic hears, as [`VoiceEvent::Audio`] (the helper only does while asked).
    pub(crate) fn send_audio(&self, on: bool) {
        self.send(if on { "audio on" } else { "audio off" });
    }

    fn send(&self, line: &str) {
        let mut w = self.stdin.lock().unwrap_or_else(|p| p.into_inner());
        let _ = writeln!(w, "{line}").and_then(|()| w.flush());
    }
}

impl Recognizer for AppleSpeech {
    fn start(&self) {
        self.send("start");
    }
    fn next(&self) {
        self.send("next");
    }
    fn stop(&self) {
        self.send("stop");
    }
    fn cancel(&self) {
        self.send("cancel");
    }
    fn shutdown(&self) {
        self.send("quit");
        let mut child = self.child.lock().unwrap_or_else(|p| p.into_inner());
        let _ = child.kill();
        let _ = child.wait();
    }
    fn judge_turn(&self) {
        self.send("turn");
    }
    fn set_context(&self, words: &[String]) {
        let clean: Vec<String> = words.iter().map(|w| w.replace(['\t', '\n'], " ")).filter(|w| !w.trim().is_empty()).collect();
        self.send(&format!("context {}", clean.join("\t")));
    }
}

impl Drop for AppleSpeech {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn pump(stdout: std::process::ChildStdout, tx: &Sender<VoiceEvent>) {
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(ev) = event::parse(&line) {
            if tx.send(ev).is_err() {
                return;
            }
        }
    }
    let _ = tx.send(VoiceEvent::Exited);
}

/// `GLIDE_VOICE_HELPER`, else `glide-voice` next to the running binary.
pub fn helper() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("GLIDE_VOICE_HELPER") {
        return Some(PathBuf::from(p));
    }
    let p = std::env::current_exe().ok()?.parent()?.join("glide-voice");
    p.exists().then_some(p)
}
