//! The app bundle Glide is running from, and what version it is.

use crate::shell;
use crate::version::Version;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Bundle {
    /// `…/Glide.app`
    pub path: PathBuf,
    pub version: Version,
}

impl Bundle {
    /// The bundle this process runs from; `None` when it isn't in one (`cargo run`).
    pub fn current() -> Option<Self> {
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        // …/Glide.app/Contents/MacOS/glide
        let path = exe.parent()?.parent()?.parent()?.to_path_buf();
        Self::at(&path)
    }

    /// The bundle at `path`, if it is one with a readable version.
    pub fn at(path: &Path) -> Option<Self> {
        if path.extension()? != "app" {
            return None;
        }
        let version = Version::parse(&plist_value(path, "CFBundleShortVersionString")?)?;
        Some(Bundle { path: path.to_path_buf(), version })
    }

    /// Why this copy can't replace itself, if it can't.
    pub fn not_replaceable(&self) -> Option<String> {
        let p = self.path.to_string_lossy();
        if p.contains("/AppTranslocation/") || p.starts_with("/Volumes/") {
            return Some("Glide is running from the disk image or Downloads. Move it to Applications, open it from there, then update.".into());
        }
        let parent = self.path.parent()?;
        let probe = parent.join(format!(".glide-write-test-{}", std::process::id()));
        match std::fs::create_dir(&probe) {
            Ok(()) => {
                let _ = std::fs::remove_dir(&probe);
                None
            }
            Err(_) => Some(format!("Glide can't write to {}. Download the new version from the release page instead.", parent.display())),
        }
    }
}

pub fn plist_value(bundle: &Path, key: &str) -> Option<String> {
    let plist = bundle.join("Contents/Info.plist");
    let plist = plist.to_str()?;
    shell::output("/usr/bin/plutil", &["-extract", key, "raw", "-o", "-", plist]).ok().map(|s| s.trim().to_string())
}
