//! What Glide knows about its user (`profile.md`, see `glide_core::profile`): kept by the
//! agent's `remember` tool, read into the system prompt when a session starts. The file is read
//! fresh each time, so the user's own edits count from the next session.

use crate::inner::Inner;
use glide_core::profile::{Profile, Remembered};
use std::path::Path;
use std::sync::Mutex;

const FILE: &str = "profile.md";

/// One change to the file at a time (read, change, write).
static WRITING: Mutex<()> = Mutex::new(());

pub fn load(dir: &Path) -> Profile {
    read(dir).map(|t| Profile::from_text(&t)).unwrap_or_default()
}

/// The file's text (empty when there's none); an error only when it's there but can't be
/// read. Read leniently: saved by an editor in another encoding, its facts still count (a stray
/// byte mustn't empty it).
fn read(dir: &Path) -> std::io::Result<String> {
    match std::fs::read(dir.join(FILE)) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// The facts as the system prompt carries them (empty without any).
pub fn for_prompt(dir: &Path) -> String {
    load(dir).for_prompt()
}

/// Keep a fact (in place of `replaces`, or forget `replaces` when there's no fact).
pub fn remember(dir: &Path, fact: Option<&str>, replaces: Option<&str>) -> Remembered {
    let _one = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    // Unreadable now (permissions, an editor mid-save): writing would replace every fact.
    let Ok(before) = read(dir) else { return Remembered::Rejected("the profile file can't be read right now") };
    let mut profile = Profile::from_text(&before);
    let done = profile.remember(fact, replaces);
    if !matches!(done, Remembered::Known | Remembered::Rejected(_)) && !(matches!(done, Remembered::NoMatch) && fact.is_none()) {
        // What the user wrote around the facts (headings, notes) stays.
        save(dir, &profile.to_text_over(&before));
    }
    done
}

fn save(dir: &Path, text: &str) {
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!("{FILE}.tmp"));
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(FILE));
    }
}

pub fn count(inner: &Inner) -> usize {
    load(&inner.support_dir).facts().len()
}

/// Open the file in a text editor (created with its header if there's none yet).
pub fn open_in_editor(inner: &Inner) {
    let path = inner.support_dir.join(FILE);
    if !path.exists() {
        save(&inner.support_dir, &Profile::default().to_text());
    }
    let _ = std::process::Command::new("open").arg("-t").arg(&path).spawn();
}

pub fn forget(inner: &Inner) {
    let _one = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let _ = std::fs::remove_file(inner.support_dir.join(FILE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_saved_in_another_encoding_keeps_its_facts() {
        let dir = std::env::temp_dir().join(format!("glide-profile-enc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Edited in an app that saved it as Latin-1: "é" is one byte, not UTF-8.
        std::fs::write(dir.join(FILE), b"- Prefers Safari.\n- Lives in Montr\xe9al.\n").unwrap();
        assert!(for_prompt(&dir).contains("Prefers Safari."), "the facts still reach the prompt");
        remember(&dir, Some("Writes emails in French."), None);
        let kept = String::from_utf8_lossy(&std::fs::read(dir.join(FILE)).unwrap()).into_owned();
        assert!(kept.contains("Prefers Safari.") && kept.contains("Writes emails in French."), "{kept}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn facts_kept_by_one_session_reach_the_next_ones_prompt() {
        let dir = std::env::temp_dir().join(format!("glide-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(for_prompt(&dir), "");
        assert_eq!(remember(&dir, Some("Calls ~/Documents/Reports “the stash”."), None), Remembered::Added);
        assert!(for_prompt(&dir).contains("- Calls ~/Documents/Reports “the stash”."));
        // The user edits the file by hand: the next prompt has their version.
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap().replace("the stash", "the vault");
        std::fs::write(dir.join(FILE), text).unwrap();
        assert!(for_prompt(&dir).contains("“the vault”"));
        assert_eq!(remember(&dir, None, Some("the vault")), Remembered::Forgotten("Calls ~/Documents/Reports “the vault”.".into()));
        assert_eq!(for_prompt(&dir), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
