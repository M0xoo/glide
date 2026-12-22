//! Learning how the user talks, off the hot path: what they corrected is saved for the next
//! utterance (`learned-words.tsv`), and every voice request is logged (`voice-log.jsonl`) so
//! mishearings can be counted. The log is written on a thread of their own after the words went
//! out; the learned words (a few KB) right away, so saves keep their order. Applying what was
//! learned is a lookup (see `glide_core::learn`). How long the user pauses mid-thought is kept
//! too (`pauses.tsv`, see `glide_core::pacing`).

use crate::inner::Inner;
use crate::state::Heard;
use glide_core::learn::{self, Learned};
use std::io::Write;
use std::path::{Path, PathBuf};

const LEARNED_FILE: &str = "learned-words.tsv";
const LOG_FILE: &str = "voice-log.jsonl";
/// The log is cut back to its newer half past this size.
const LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// How soon after a voice request a "no, I said …" counts as correcting it.
const CORRECTS_WITHIN_MS: u64 = 30_000;
/// How fresh what was heard must be to go with the message it became.
const HEARD_FRESH_MS: u64 = 15_000;
/// The most other readings shown to the agent.
const OTHER_READINGS: usize = 2;

pub fn load(dir: &Path) -> Learned {
    *LOADED.lock().unwrap_or_else(|p| p.into_inner()) = modified(&dir.join(LEARNED_FILE));
    std::fs::read_to_string(dir.join(LEARNED_FILE)).map(|t| Learned::from_text(&t)).unwrap_or_default()
}

/// When the file was last read or written by Glide: an edit by hand after that is read again.
static LOADED: std::sync::Mutex<Option<std::time::SystemTime>> = std::sync::Mutex::new(None);

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Read the learned words again if the file changed since (the user edited it): one `stat`.
pub fn refresh(inner: &Inner) {
    let path = inner.support_dir.join(LEARNED_FILE);
    let now = modified(&path);
    let seen = *LOADED.lock().unwrap_or_else(|p| p.into_inner());
    if now.is_some() && now != seen {
        *inner.learned.lock().unwrap_or_else(|p| p.into_inner()) = load(&inner.support_dir);
    }
}

/// Open the learned words for editing (created empty if there are none yet).
pub fn open_in_editor(inner: &Inner) {
    let path = inner.support_dir.join(LEARNED_FILE);
    if !path.exists() {
        let _ = std::fs::create_dir_all(&inner.support_dir);
        let _ = std::fs::write(&path, "");
    }
    let _ = std::process::Command::new("open").arg("-t").arg(&path).spawn();
}

/// Write the learned words (a few KB at most; on the caller's thread, so saves keep their order).
fn save(dir: PathBuf, learned: Learned) {
    let _ = std::fs::create_dir_all(&dir);
    let tmp = dir.join(format!("{LEARNED_FILE}.tmp"));
    let path = dir.join(LEARNED_FILE);
    if std::fs::write(&tmp, learned.to_text()).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
        // Glide's own write: not an edit to read back.
        *LOADED.lock().unwrap_or_else(|p| p.into_inner()) = modified(&path);
    }
}

/// How long the user pauses mid-thought (glide_core::pacing): one line a pause.
const PAUSES_FILE: &str = "pauses.tsv";

pub fn load_pauses(dir: &Path) -> glide_core::Pauses {
    std::fs::read_to_string(dir.join(PAUSES_FILE)).map(|t| glide_core::Pauses::from_text(&t)).unwrap_or_default()
}

/// Write the pauses (a few KB) off the voice threads, one save at a time.
pub fn save_pauses(dir: PathBuf, text: String) {
    static SAVING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    std::thread::spawn(move || {
        let _one = SAVING.lock().unwrap_or_else(|p| p.into_inner());
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join(format!("{PAUSES_FILE}.tmp"));
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(PAUSES_FILE));
        }
    });
}

/// Wall-clock ms: learned pairs outlive the engine's own clock.
pub(crate) fn wall_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// What Glide heard that became `text`, if it was said (not typed) just now.
pub fn heard_for(inner: &Inner, text: &str) -> Option<Heard> {
    let now = inner.now_ms();
    inner.read(|s| s.heard.clone()).filter(|h| h.text.trim() == text.trim() && now.saturating_sub(h.at_ms) < HEARD_FRESH_MS)
}

/// The user's words, before they go anywhere: if they correct the last voice request ("no, I
/// said Figma"), learn what was misheard. Returns the pair learned.
pub fn learn_from(inner: &Inner, text: &str) -> Option<(String, String)> {
    let c = learn::correction(text)?;
    let now = inner.now_ms();
    let last = inner.read(|s| s.last_voice_request.clone()).filter(|h| now.saturating_sub(h.at_ms) < CORRECTS_WITHIN_MS)?;
    // What the recognizer heard first, then what was sent (a correction may have made it worse).
    let pair = learn::misheard(&last.first, &c).or_else(|| learn::misheard(&last.text, &c))?;
    // A typed correction comes with no utterance to have read the file again: an edit by hand
    // since must not be written over.
    refresh(inner);
    let learned = {
        let mut l = inner.learned.lock().unwrap_or_else(|p| p.into_inner());
        l.learn(&pair.0, &pair.1, wall_ms());
        l.clone()
    };
    save(inner.support_dir.clone(), learned);
    if let Some(t) = &inner.trace {
        t.voice("learned", Some(&format!("{} → {}", pair.0, pair.1)), None);
    }
    // Once is enough: a second "no" corrects the correction, not the request.
    inner.update_quiet(|s| {
        s.last_voice_request = None;
        false
    });
    Some(pair)
}

/// Mishearings Glide is sure of (a phrase read for training: what was said is known), as
/// (heard, meant): learned and saved like a correction.
pub fn learn_pairs(inner: &Inner, pairs: &[(String, String)]) {
    if pairs.is_empty() {
        return;
    }
    refresh(inner);
    let learned = {
        let mut l = inner.learned.lock().unwrap_or_else(|p| p.into_inner());
        for (heard, meant) in pairs {
            l.learn(heard, meant, wall_ms());
        }
        l.clone()
    };
    save(inner.support_dir.clone(), learned);
}

/// The line that goes with something said aloud: that it was heard by voice (so the agent
/// weighs sound-alikes: "review" when a link preview is on screen was "preview"), with the
/// recognizer's other readings when they differ in a word that matters.
pub fn voice_note(heard: &Heard) -> String {
    crate::prompts::heard_also(&learn::other_readings(&heard.text, &heard.alts, OTHER_READINGS))
}

/// Append one voice request to the log (on a thread of its own).
pub fn log(inner: &Inner, heard: &Heard, sent: &str, learned: Option<(String, String)>) {
    // What Glide started while the user still talked, and how long before the whole went.
    let now = inner.now_ms();
    let head = inner.read(|s| match &s.head_log {
        Some((did, at)) => Some(serde_json::json!({ "did": did, "ms_before_sent": now.saturating_sub(*at), "asked": s.head_asks })),
        None => (s.head_asks > 0).then(|| serde_json::json!({ "did": "nothing started", "asked": s.head_asks })),
    });
    let line = serde_json::json!({
        "head": head,
        "t": wall_ms(),
        "heard": heard.first,
        "alts": heard.alts,
        "fixes": heard.fixes,
        "sent": sent,
        "learned": learned,
        "by": heard.by,
    })
    .to_string();
    let path = inner.support_dir.join(LOG_FILE);
    std::thread::spawn(move || append(&path, &line));
}

fn append(path: &Path, line: &str) {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
        if let Ok(text) = std::fs::read_to_string(path) {
            let _ = std::fs::write(path, newer_half(&text));
        }
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

/// The whole lines in the second half of `text` (cut on a character boundary: a log line may
/// hold any language).
fn newer_half(text: &str) -> &str {
    let mut mid = text.len() / 2;
    while !text.is_char_boundary(mid) {
        mid += 1;
    }
    text[mid..].split_once('\n').map_or("", |(_, rest)| rest)
}

/// Forget everything learned (the user asked).
pub fn forget(inner: &Inner) {
    *inner.learned.lock().unwrap_or_else(|p| p.into_inner()) = Learned::default();
    let _ = std::fs::remove_file(inner.support_dir.join(LEARNED_FILE));
    *LOADED.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spoken_request_always_says_it_was_heard() {
        // "Remove the review." (the user said "preview"): every reading agreed, and the agent
        // took "review" literally, not knowing the words came from speech.
        let heard = Heard { first: "Remove the review.".into(), alts: vec![" review?".into(), " review".into()], text: "Remove the review.".into(), ..Default::default() };
        assert_eq!(voice_note(&heard), "(Heard by voice.)");
        let heard = Heard { first: "Go back to it.".into(), alts: vec!["Go back to us.".into()], text: "Go back to it.".into(), ..Default::default() };
        assert_eq!(voice_note(&heard), "(Heard by voice; it could also be: “Go back to us.”.)");
    }

    #[test]
    fn the_log_is_cut_on_a_character_boundary() {
        // Half of this is inside the "é" (bytes 0..2 "a\n", 2..4 "é"): slicing there panicked
        // on the log's thread, and every line after was lost.
        let text = "a\néé\nb\nc\n";
        assert_eq!(newer_half(text), "b\nc\n");
        assert_eq!(newer_half("ééé"), "");
    }

    #[test]
    fn the_log_keeps_its_newer_half_past_the_limit() {
        let dir = std::env::temp_dir().join(format!("glide-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(LOG_FILE);
        let line = "x".repeat(1000);
        for _ in 0..(LOG_MAX_BYTES / 1000 + 10) {
            append(&path, &line);
        }
        let len = std::fs::metadata(&path).unwrap().len();
        assert!(len <= LOG_MAX_BYTES / 2 + 20_000, "{len}");
        assert!(std::fs::read_to_string(&path).unwrap().lines().all(|l| l.len() == 1000));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
