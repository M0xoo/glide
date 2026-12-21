//! The apps installed on this Mac, by name: the words people use when they talk to Glide
//! ("open TextEdit", "switch to Xcode"). The speech recognizer gets them as hints, so it writes
//! "TextEdit" rather than "text edit".

use std::path::{Path, PathBuf};

/// Most hint words the recognizer is given (Apple suggests keeping contextual strings short).
pub const MAX_NAMES: usize = 100;

/// Where macOS keeps apps.
pub fn app_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = ["/Applications", "/Applications/Utilities", "/System/Applications", "/System/Applications/Utilities"]
        .iter()
        .map(PathBuf::from)
        .collect();
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(Path::new(&home).join("Applications"));
    }
    dirs
}

/// Installed app names, without duplicates, at most [`MAX_NAMES`]. Read again at most every
/// [`NAMES_FRESH`]: it's asked for with every word the user says.
pub fn app_names() -> Vec<String> {
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Vec<String>)>> = std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    match &*cache {
        Some((at, names)) if at.elapsed() < NAMES_FRESH => names.clone(),
        _ => {
            let mut names = app_names_in(&app_dirs());
            // Not in any of those folders (its own is full of system helpers), and asked for as
            // often as any: unknown, "Finder" was taken for the nearest name, FindMy.
            if !names.iter().any(|n| n == "Finder") {
                names.insert(0, "Finder".into());
            }
            *cache = Some((std::time::Instant::now(), names.clone()));
            names
        }
    }
}

/// How long the list of installed apps is good for.
const NAMES_FRESH: std::time::Duration = std::time::Duration::from_secs(30);

pub fn app_names_in(dirs: &[PathBuf]) -> Vec<String> {
    let mut names: Vec<String> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".app").map(str::to_string))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names.truncate(MAX_NAMES);
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finder_is_an_app() {
        assert!(app_names().iter().any(|n| n == "Finder"));
    }

    #[test]
    fn lists_app_bundles_once() {
        let root = std::env::temp_dir().join(format!("glide-apps-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        for p in [a.join("TextEdit.app"), a.join("Xcode.app"), b.join("textedit.app"), b.join("notes.txt")] {
            std::fs::create_dir_all(&p).unwrap();
        }
        assert_eq!(app_names_in(&[a, b, root.join("missing")]), vec!["TextEdit", "Xcode"]);
        let _ = std::fs::remove_dir_all(root);
    }
}
