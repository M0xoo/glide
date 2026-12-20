//! Claude Code's voice dictation, for users whose agent is Claude.
//!
//! Dictation is a feature of Claude Code's own terminal UI (tap mode: Space to start, Space to
//! send; <https://code.claude.com/docs/en/voice-dictation>), so that is what runs here: the
//! user's `claude`, signed in as they are, in a terminal nobody sees. Glide presses the keys
//! and a `UserPromptSubmit` hook hands over the text and blocks the prompt, so no model ever
//! runs on it. It opens the mic itself, as Glide's child, under Glide's permission.
//!
//! The session is its own: the user's settings, hooks and plugins aren't loaded or changed, and
//! what's said isn't kept in their Claude Code history.
//!
//! What to do when is [`crate::relay`]'s; this file is the process, the threads and the clock.

use crate::agent::Msg;
use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;

/// How to run Claude Code for dictation.
#[derive(Clone, Debug, PartialEq)]
pub struct ClaudeCode {
    pub binary: String,
    /// PATH for it (a GUI app doesn't have the shell's).
    pub path: String,
    /// A folder of Glide's own to run it in.
    pub dir: PathBuf,
}

/// Languages Claude Code can take dictation in. It hears any other as English, so those stay
/// with Apple.
pub(crate) const LANGUAGES: &[&str] = &["cs", "da", "nl", "en", "fr", "de", "el", "hi", "id", "it", "ja", "ko", "no", "pl", "pt", "ru", "es", "sv", "tr", "uk"];

/// Claude Code in a terminal of its own. Dropping it ends it (and if Glide dies, its terminal
/// closes, which ends it too).
pub(crate) struct Session {
    child: Child,
    terminal: File,
    fifo: PathBuf,
    /// Our own end of the pipe, to tell its reader that's all.
    end_of_words: File,
}

impl Session {
    pub fn start(with: &ClaudeCode, language: &str, number: u64, tx: &Sender<Msg>) -> Result<Self, String> {
        // The folder's name is a hint to the recognizer ("Glide").
        let cwd = with.dir.join("Glide");
        std::fs::create_dir_all(&cwd).map_err(|e| e.to_string())?;
        // In the user's own temporary folder; by process, so two Glides don't take each other's.
        let fifo = std::env::temp_dir().join(format!("glide-heard-{}-{number}", std::process::id()));
        remove_stale_fifos();
        let words = open_fifo(&fifo)?;
        let end_of_words = words.try_clone().map_err(|e| e.to_string())?;
        let (terminal, tty) = open_terminal()?;
        let dup = || tty.try_clone().map(Stdio::from).map_err(|e| e.to_string());
        let mut cmd = Command::new(&with.binary);
        cmd.args(args(&fifo, language))
            .current_dir(&cwd)
            .env("PATH", &with.path)
            .env("TERM", "xterm-256color")
            .env("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1")
            .env("DISABLE_AUTOUPDATER", "1")
            .stdin(dup()?)
            .stdout(dup()?)
            .stderr(dup()?);
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                // A session with this terminal as its own, so closing it hangs up on Claude Code.
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().map_err(|e| format!("couldn't start {}: {e}", with.binary))?;
        let session = Self { child, terminal, fifo, end_of_words };
        let mut screen = session.terminal.try_clone().map_err(|e| e.to_string())?;
        let drew = tx.clone();
        std::thread::Builder::new()
            .name("glide-claude-screen".into())
            .spawn(move || {
                let (mut buf, mut plain) = ([0u8; 16 * 1024], Plain::default());
                while let Ok(n @ 1..) = screen.read(&mut buf) {
                    if drew.send(Msg::Drew(number, plain.text(&buf[..n]))).is_err() {
                        return;
                    }
                }
                let _ = drew.send(Msg::Gone(number));
            })
            .map_err(|e| e.to_string())?;
        let heard = tx.clone();
        std::thread::Builder::new()
            .name("glide-claude-words".into())
            .spawn(move || {
                // One JSON object per prompt, back to back. Ends with a `null` (see `drop`).
                for v in serde_json::Deserializer::from_reader(BufReader::new(words)).into_iter::<Value>() {
                    let Some(text) = v.ok().and_then(|v| v["prompt"].as_str().map(str::to_string)) else { return };
                    if heard.send(Msg::Heard(number, text)).is_err() {
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(session)
    }

    pub fn press(&mut self, keys: &str) {
        let _ = self.terminal.write_all(keys.as_bytes()).and_then(|()| self.terminal.flush());
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = self.end_of_words.write_all(b"null ");
        let _ = std::fs::remove_file(&self.fifo);
    }
}

/// `claude`'s arguments: none of the user's setup, no tools, dictation on for this session only
/// (`/voice` would change their settings), and a hook that takes each prompt and blocks it.
fn args(fifo: &Path, language: &str) -> Vec<String> {
    let quoted = fifo.to_string_lossy().replace('\'', r"'\''");
    let hook = format!("/bin/cat > '{quoted}'; echo Glide has it >&2; exit 2");
    let settings = json!({
        "voice": { "enabled": true, "mode": "tap" },
        "language": language,
        "prefersReducedMotion": true,
        "hooks": { "UserPromptSubmit": [{ "hooks": [{ "type": "command", "command": hook, "timeout": 5 }] }] },
    });
    ["--setting-sources", "", "--settings", &settings.to_string(), "--strict-mcp-config", "--tools", "", "--model", "haiku"].map(String::from).to_vec()
}

/// Pipes left by a Glide that quit (nothing is ever in them): its process is gone.
fn remove_stale_fifos() {
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let name = e.file_name();
        let pid = name.to_str().and_then(|n| n.strip_prefix("glide-heard-")).and_then(|n| n.split('-').next()).and_then(|p| p.parse::<i32>().ok());
        // SAFETY: signal 0 only asks whether the process is there.
        if pid.is_some_and(|p| p > 0 && unsafe { libc::kill(p, 0) } == -1) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The pipe the hook writes to: what's said never touches the disk.
fn open_fifo(path: &Path) -> Result<File, String> {
    let _ = std::fs::remove_file(path);
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: `c` is a valid C string for the length of the call.
    if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } == -1 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // Open for writing too, so it doesn't end between one prompt and the next.
    File::options().read(true).write(true).open(path).map_err(|e| e.to_string())
}

/// A terminal wide enough that a long sentence stays on few lines: our end, and the program's.
fn open_terminal() -> Result<(File, OwnedFd), String> {
    let (mut ours, mut theirs) = (-1, -1);
    let mut size = libc::winsize { ws_row: 50, ws_col: 240, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: every pointer is valid for the call (null where one is optional), and the two
    // descriptors it returns are ours alone.
    unsafe {
        if libc::openpty(&mut ours, &mut theirs, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) == -1 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let (ours, theirs) = (File::from_raw_fd(ours), OwnedFd::from_raw_fd(theirs));
        // Not for other children: one holding our end would keep the terminal open.
        for fd in [ours.as_raw_fd(), theirs.as_raw_fd()] {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        Ok((ours, theirs))
    }
}

/// Terminal output without its control sequences (which may be split between reads).
#[derive(Default)]
struct Plain {
    state: Esc,
    bytes: Vec<u8>,
}

#[derive(Default, PartialEq)]
enum Esc {
    #[default]
    No,
    /// After ESC.
    Start,
    /// `ESC [ …` up to a final byte.
    Csi,
    /// `ESC ] …` (and the like) up to BEL or `ESC \`.
    Text,
}

impl Plain {
    fn text(&mut self, data: &[u8]) -> String {
        for &b in data {
            self.state = match (&self.state, b) {
                (Esc::Text, 0x07) => Esc::No,
                (_, 0x1b) => Esc::Start,
                (Esc::Text, _) => Esc::Text,
                (Esc::Start, b'[') => Esc::Csi,
                (Esc::Start, b']' | b'P' | b'_' | b'^') => Esc::Text,
                (Esc::Start, b' '..=b'/') => Esc::Start,
                (Esc::Csi, 0x40..=0x7e) | (Esc::Start, _) => Esc::No,
                (Esc::Csi, _) => Esc::Csi,
                (Esc::No, _) => {
                    self.bytes.push(b);
                    Esc::No
                }
            };
        }
        // A character cut in two waits for the rest of it.
        let whole = match std::str::from_utf8(&self.bytes) {
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            _ => self.bytes.len(),
        };
        let rest = self.bytes.split_off(whole);
        String::from_utf8_lossy(&std::mem::replace(&mut self.bytes, rest)).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::TICK;
    use crate::relay::{Do, Relay};
    use std::sync::mpsc::channel;
    use std::time::Instant;

    #[test]
    fn plain_text_survives_sequences_and_characters_split_between_reads() {
        let all = "\x1b[38;2;1;2;3m❯\x1b[m \x1b]0;title\x07Open\x1b(B\x1b]8;;x\x1b\\ Safari\x1b[2G".as_bytes();
        for cut in 0..all.len() {
            let mut p = Plain::default();
            let got = p.text(&all[..cut]) + &p.text(&all[cut..]);
            assert_eq!(got, "❯ Open Safari", "cut at {cut}");
        }
    }

    #[test]
    fn the_session_is_its_own_and_blocks_every_prompt() {
        let a = args(Path::new("/Users/o'neil/Application Support/Glide/heard"), "fr");
        let at = |f: &str| a[a.iter().position(|x| x == f).unwrap() + 1].clone();
        assert_eq!((at("--setting-sources").as_str(), at("--tools").as_str()), ("", ""));
        let s: Value = serde_json::from_str(&at("--settings")).unwrap();
        assert_eq!((s["voice"]["mode"].as_str(), s["language"].as_str()), (Some("tap"), Some("fr")));
        let hook = s["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"].as_str().unwrap();
        assert!(hook.contains(r"'/Users/o'\''neil/Application Support/Glide/heard'") && hook.ends_with("exit 2"), "{hook}");
    }

    /// The real Claude Code comes up to its prompt, in a folder it has never seen.
    #[test]
    #[ignore = "runs the user's Claude Code"]
    fn claude_code_comes_up() {
        let dir = std::env::temp_dir().join(format!("glide-dictation-{}", std::process::id()));
        let path = format!("{}/.local/bin:/opt/homebrew/bin:/usr/bin:/bin", std::env::var("HOME").unwrap());
        let with = ClaudeCode { binary: std::env::var("GLIDE_AGENT_VOICE").unwrap_or("claude".into()), path, dir: dir.clone() };
        let (tx, rx) = channel();
        let began = Instant::now();
        let mut session = Session::start(&with, "en", 1, &tx).unwrap();
        let mut relay = Relay::default();
        relay.started(0);
        let mut all = String::new();
        while !relay.waits() {
            let now = began.elapsed().as_millis() as u64;
            let todo = match rx.recv_timeout(TICK) {
                Ok(Msg::Drew(_, t)) => {
                    all += &t;
                    relay.drew(&t, now)
                }
                Ok(Msg::Gone(_)) => panic!("it ended: {all}"),
                _ => relay.time(now),
            };
            for d in todo {
                match d {
                    Do::Keys(k) => {
                        println!("{now} ms: pressing {k:?}");
                        session.press(k);
                    }
                    Do::GiveUp(why) => panic!("{why}; it drew: {all}"),
                    Do::Emit(_) => {}
                }
            }
        }
        println!("up after {} ms", began.elapsed().as_millis());
        drop(session);
        let _ = std::fs::remove_dir_all(dir);
    }
}
