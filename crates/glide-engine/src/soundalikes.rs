//! Names the recognizer doesn't know, heard ahead of time (see `glide_core::soundalike`): when
//! Glide has nothing to do, the speech helper has a system voice say the user's recent file
//! names and app names into a file (never out loud) and transcribes them. What it heard is
//! kept in `heard-names.tsv` and fixes those names in what the user says, by lookup.
//!
//! It never gets in the user's way: it runs only while Glide is idle and the user is quiet,
//! waits between names whenever they talk or Glide works, and runs at background priority.

use crate::inner::Inner;
use glide_core::soundalike::{self, Heard};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

const FILE: &str = "heard-names.tsv";
/// How long after launch the first round starts (Glide's own start comes first).
const FIRST_AFTER: Duration = Duration::from_secs(45);
/// How often recent files are looked at again.
const EVERY: Duration = Duration::from_secs(6 * 3600);
/// The user is quiet if they made no sound for this long.
const QUIET_FOR_MS: u64 = 15_000;
/// Names heard per round (two voices each, about a second a sentence).
const PER_ROUND: usize = 60;
/// Recent files: used in the last this many days.
const RECENT_DAYS: u32 = 30;
/// The system voices that say the names: two, so two pronunciations are heard.
const VOICES: [&str; 2] = ["Samantha", "Daniel"];
/// Said as a request, so the name is heard as it would be.
const CARRIER: &str = "Open";
/// The longest a Spotlight query may take.
const MDFIND_MAX: Duration = Duration::from_secs(20);

pub fn load(dir: &Path) -> Heard {
    std::fs::read_to_string(dir.join(FILE)).map(|t| Heard::from_text(&t)).unwrap_or_default()
}

fn save(dir: &Path, heard: &Heard) {
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!("{FILE}.tmp"));
    if std::fs::write(&tmp, heard.to_text()).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(FILE));
    }
}

/// Start hearing names in the background, now and then, if voice is on.
pub fn start(inner: &Arc<Inner>) {
    if std::env::var("GLIDE_VOICE").is_ok_and(|v| v == "off") || !inner.settings().voice {
        return;
    }
    let first = std::env::var("GLIDE_NAMES_AFTER_MS").ok().and_then(|v| v.parse().ok()).map_or(FIRST_AFTER, Duration::from_millis);
    let inner = inner.clone();
    let _ = std::thread::Builder::new().name("glide-names".into()).spawn(move || {
        std::thread::sleep(first);
        while !inner.is_closed() {
            round(&inner);
            let mut waited = Duration::ZERO;
            while waited < EVERY && !inner.is_closed() {
                std::thread::sleep(Duration::from_secs(5));
                waited += Duration::from_secs(5);
            }
        }
    });
}

/// Glide is doing nothing and the user is quiet.
fn idle(inner: &Inner) -> bool {
    let now = inner.now_ms();
    !inner.is_closed()
        && inner.read(|s| {
            !s.phase.is_busy() && !s.voice.speaking && s.transcript.is_empty() && s.closing.is_empty() && (s.last_loud_ms == 0 || now.saturating_sub(s.last_loud_ms) > QUIET_FOR_MS)
        })
}

/// Wait until Glide is idle and the user quiet (false: Glide is closing).
fn wait_idle(inner: &Inner) -> bool {
    while !idle(inner) {
        if inner.is_closed() {
            return false;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    true
}

/// Hear the names not heard yet, each when Glide is idle.
fn round(inner: &Arc<Inner>) {
    if !wait_idle(inner) {
        return;
    }
    let Some(helper) = glide_voice::apple::helper() else { return };
    let is_word = |w: &str| soundalike::is_english(w, in_word_list);
    let known = inner.heard_names.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let mut seen = HashSet::new();
    let todo: Vec<String> = candidates()
        .into_iter()
        .filter(|n| seen.insert(n.to_lowercase()) && !known.knows(n) && soundalike::worth_hearing(n, is_word))
        .take(PER_ROUND)
        .collect();
    if todo.is_empty() {
        return;
    }
    if let Some(t) = &inner.trace {
        t.voice("names", Some(&format!("hearing {} names", todo.len())), None);
    }
    let heard = hear(inner, &helper, &todo);
    let mut all = inner.heard_names.lock().unwrap_or_else(|p| p.into_inner());
    for (name, forms) in heard {
        all.add(&name, &forms, is_word);
    }
    save(&inner.support_dir, &all);
    if let Some(t) = &inner.trace {
        t.voice("names", Some(&format!("{} names known, {} fixes", all.len(), all.pairs().len())), None);
    }
}

/// Each name and how it came out (all voices' forms), as long as Glide stays idle.
fn hear(inner: &Inner, helper: &Path, names: &[String]) -> Vec<(String, Vec<String>)> {
    // Background priority: efficiency cores, behind everything the user does.
    let child = Command::new("/usr/sbin/taskpolicy")
        .arg("-b")
        .arg(helper)
        .arg("--hear-names")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            if let Some(t) = &inner.trace {
                t.voice("names", Some(&format!("helper didn't start: {e}")), None);
            }
            return vec![];
        }
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else { return vec![] };
    let mut lines = BufReader::new(stdout).lines();
    let mut out = vec![];
    'names: for name in names {
        let mut forms: Vec<String> = vec![];
        for voice in VOICES {
            // The user talks or Glide works: wait (the helper stays up), then go on.
            if !wait_idle(inner) {
                break 'names;
            }
            if writeln!(stdin, "{voice}\t{}", soundalike::sentence(CARRIER, name)).and_then(|_| stdin.flush()).is_err() {
                break 'names;
            }
            // One line back per sentence (other lines, e.g. a model download notice, skipped).
            loop {
                let Some(Ok(line)) = lines.next() else {
                    if let Some(t) = &inner.trace {
                        t.voice("names", Some("helper ended early"), None);
                    }
                    break 'names;
                };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
                if v["type"] != "heard" {
                    continue;
                }
                let segs: Vec<Vec<String>> = serde_json::from_value(v["segs"].clone()).unwrap_or_default();
                for f in soundalike::heard_forms(&segs) {
                    if !forms.iter().any(|g| g.eq_ignore_ascii_case(&f)) {
                        forms.push(f);
                    }
                }
                break;
            }
        }
        out.push((name.clone(), forms));
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    out
}

/// English words, to tell names from ordinary words (the Mac's word list).
/// Whether a word (lowercase) is in the Mac's word list, read once.
pub(crate) fn in_word_list(w: &str) -> bool {
    static WORDS: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();
    WORDS.get_or_init(dictionary).contains(w)
}

fn dictionary() -> HashSet<String> {
    std::fs::read_to_string("/usr/share/dict/words").map(|t| t.lines().map(str::to_lowercase).collect()).unwrap_or_default()
}

/// Names the user may say: their recently used files and the apps on this Mac (and, for
/// tests, `GLIDE_NAMES`, one a line). Newest files first.
fn candidates() -> Vec<String> {
    if let Ok(names) = std::env::var("GLIDE_NAMES") {
        return names.lines().map(str::trim).filter(|n| !n.is_empty()).map(String::from).collect();
    }
    let mut out = recent_files();
    out.extend(glide_desktop::apps::app_names());
    out
}

/// Files used lately in the home folder, by name without extension (Spotlight; no permission
/// needed). Folders of apps and tools (Library, hidden ones, build output) left out.
fn recent_files() -> Vec<String> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let query = format!("kMDItemLastUsedDate >= $time.today(-{RECENT_DAYS}) && kMDItemContentTypeTree == \"public.content\"");
    let Ok(mut child) = Command::new("/usr/bin/mdfind").arg("-onlyin").arg(&home).arg(query).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return vec![] };
    // Spotlight can hang (an index being rebuilt): give up after a while, read what came.
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut s) = stdout {
            let _ = std::io::Read::read_to_string(&mut s, &mut text);
        }
        text
    });
    let started = std::time::Instant::now();
    while child.try_wait().ok().flatten().is_none() {
        if started.elapsed() > MDFIND_MAX {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.wait();
    let out = reader.join().unwrap_or_default();
    let skip = ["/Library/", "/node_modules/", "/target/", "/build/", "/.Trash/"];
    out
        .lines()
        .filter(|p| !skip.iter().any(|s| p.contains(s)) && !p.split('/').any(|part| part.starts_with('.')))
        .filter_map(|p| Path::new(p).file_stem().and_then(|s| s.to_str()).map(|s| s.replace(['_', '-'], " ").trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect()
}
