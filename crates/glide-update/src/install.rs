//! Download a release, prove it's Glide from us, and swap it in place of the running bundle.
//!
//! Nothing touches the installed app until the new one has passed every check:
//! 1. the zip's size and SHA-256 match what GitHub published;
//! 2. the unpacked app's signature is intact, from our Developer ID team, for Glide's bundle id;
//! 3. Gatekeeper accepts it (notarized);
//! 4. its version is the release's and newer than what runs now.
//!
//! The swap is two renames in the app's own folder, with the old bundle put back if the second
//! one fails. A Developer ID update keeps the same code identity, so macOS keeps Glide's
//! permissions (accessibility, screen recording, microphone).

use crate::bundle::{self, Bundle};
use crate::release::Release;
use crate::shell;
use std::path::{Path, PathBuf};

/// Apple team that signs Glide releases.
pub const TEAM: &str = "GZ599R4FTF";
pub const BUNDLE_ID: &str = "dev.glide.Glide";

/// Steps, for whoever shows progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Downloading,
    Verifying,
    Installing,
}

/// Replace `target` with `release`. On success the new app sits at `target.path`; relaunch it.
pub fn install(release: &Release, target: &Bundle, step: &dyn Fn(Step)) -> Result<(), String> {
    if let Some(why) = target.not_replaceable() {
        return Err(why);
    }
    if release.version <= target.version {
        return Err(format!("Glide {} is already installed", target.version));
    }
    let work = std::env::temp_dir().join(format!("glide-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("couldn't make a work folder ({e})"))?;
    let result = (|| {
        step(Step::Downloading);
        let zip = download(release, &work)?;
        step(Step::Verifying);
        let new = unpack(&zip, &work)?;
        // Checked where it will be swapped from, so what goes in place is exactly what passed.
        let staged = stage(&new, &target.path)?;
        if let Err(e) = verify(&staged, release) {
            let _ = std::fs::remove_dir_all(&staged);
            return Err(e);
        }
        step(Step::Installing);
        replace(&staged, &target.path)
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn download(release: &Release, work: &Path) -> Result<PathBuf, String> {
    let zip = work.join("Glide.zip");
    let to = path_str(&zip)?;
    shell::output("/usr/bin/curl", &["-fsSL", "--max-time", "900", "--retry", "2", "-o", to, &release.zip_url])
        .map_err(|e| format!("the download failed ({e})"))?;
    let size = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
    if release.zip_size > 0 && size != release.zip_size {
        return Err(format!("the download is incomplete ({size} of {} bytes)", release.zip_size));
    }
    if let Some(want) = &release.zip_sha256 {
        let got = shell::output("/usr/bin/shasum", &["-a", "256", to])?;
        let got = got.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
        if &got != want {
            return Err("the download doesn't match the published checksum".into());
        }
    }
    Ok(zip)
}

fn unpack(zip: &Path, work: &Path) -> Result<PathBuf, String> {
    let into = work.join("unpacked");
    shell::output("/usr/bin/ditto", &["-x", "-k", path_str(zip)?, path_str(&into)?]).map_err(|e| format!("couldn't unpack the download ({e})"))?;
    let app = into.join("Glide.app");
    app.is_dir().then_some(app).ok_or_else(|| "the download has no Glide.app".into())
}

/// The code requirement a release must meet: Apple-issued Developer ID chain, our team, our id.
pub fn requirement() -> String {
    format!("=anchor apple generic and identifier \"{BUNDLE_ID}\" and certificate leaf[subject.OU] = \"{TEAM}\"")
}

/// Is `app` a genuine, notarized Glide of exactly `release`'s version?
pub fn verify(app: &Path, release: &Release) -> Result<(), String> {
    let p = path_str(app)?;
    let req = requirement();
    shell::output("/usr/bin/codesign", &["--verify", "--deep", "--strict", "-R", &req, p])
        .map_err(|e| format!("the download isn't signed by Glide's developer ({e})"))?;
    shell::output("/usr/sbin/spctl", &["--assess", "--type", "execute", p]).map_err(|e| format!("macOS doesn't accept the download ({e})"))?;
    let got = bundle::plist_value(app, "CFBundleShortVersionString").unwrap_or_default();
    let id = bundle::plist_value(app, "CFBundleIdentifier").unwrap_or_default();
    if id != BUNDLE_ID || crate::Version::parse(&got).as_ref() != Some(&release.version) {
        return Err(format!("the download is {id} {got}, not Glide {}", release.version));
    }
    Ok(())
}

/// Copy `new` next to `target` (as `.Glide-update.app`), so the swap is on one volume.
fn stage(new: &Path, target: &Path) -> Result<PathBuf, String> {
    let dir = target.parent().ok_or("the app has no folder")?;
    let staged = dir.join(".Glide-update.app");
    let _ = std::fs::remove_dir_all(&staged);
    shell::output("/usr/bin/ditto", &[path_str(new)?, path_str(&staged)?]).map_err(|e| format!("couldn't copy the new version ({e})"))?;
    Ok(staged)
}

/// Put `staged` where `target` is. The two trade places in one step where the disk can (APFS),
/// so there is never a moment without a Glide.app; elsewhere the old bundle is moved aside
/// first and put back if the new one can't go in.
fn replace(staged: &Path, target: &Path) -> Result<(), String> {
    if exchange(staged, target).is_ok() {
        // `staged` now holds the old bundle. The running process keeps its open files.
        let _ = std::fs::remove_dir_all(staged);
        return Ok(());
    }
    let old = target.with_file_name(".Glide-old.app");
    let _ = std::fs::remove_dir_all(&old);
    if let Err(e) = std::fs::rename(target, &old) {
        let _ = std::fs::remove_dir_all(staged);
        return Err(format!("couldn't move the old version aside ({e})"));
    }
    if let Err(e) = std::fs::rename(staged, target) {
        let _ = std::fs::rename(&old, target);
        let _ = std::fs::remove_dir_all(staged);
        return Err(format!("couldn't put the new version in place ({e})"));
    }
    // The running process keeps its open files; the old bundle can go now.
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// Atomically swap the two paths (`renamex_np` with `RENAME_SWAP`; APFS and HFS+ support it).
fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::ffi::{c_char, c_int, c_uint, CString};
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }
    const RENAME_SWAP: c_uint = 0x2;
    let (a, b) = (CString::new(a.as_os_str().as_bytes())?, CString::new(b.as_os_str().as_bytes())?);
    // SAFETY: both are NUL-terminated paths that live until the call returns.
    if unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Open the app at `path` once this process has exited, with the same `GLIDE_*` settings it
/// was started with (a settings folder, a different agent binary).
pub fn relaunch_after_exit(path: &Path) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let script = format!("while /bin/kill -0 {} 2>/dev/null; do /bin/sleep 0.1; done; exec /usr/bin/open \"$@\"", std::process::id());
    let mut args = vec!["-c".to_string(), script, "relaunch".to_string()];
    for (k, v) in std::env::vars().filter(|(k, _)| k.starts_with("GLIDE_")) {
        args.extend(["--env".to_string(), format!("{k}={v}")]);
    }
    args.push(path_str(path)?.to_string());
    std::process::Command::new("/bin/sh")
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(|e| format!("couldn't relaunch ({e})"))
}

fn path_str(p: &Path) -> Result<&str, String> {
    p.to_str().ok_or_else(|| format!("{} isn't a usable path", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_requirement_pins_team_and_bundle_id() {
        let r = requirement();
        assert!(r.contains("anchor apple generic"));
        assert!(r.contains("leaf[subject.OU] = \"GZ599R4FTF\""));
        assert!(r.contains("identifier \"dev.glide.Glide\""));
    }

    #[test]
    fn swap_replaces_the_bundle_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("glide-swap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (target, new) = (dir.join("Glide.app"), dir.join("src/Glide.app"));
        std::fs::create_dir_all(target.join("Contents")).unwrap();
        std::fs::write(target.join("Contents/old"), "old").unwrap();
        std::fs::create_dir_all(new.join("Contents")).unwrap();
        std::fs::write(new.join("Contents/new"), "new").unwrap();
        let staged = stage(&new, &target).unwrap();
        replace(&staged, &target).unwrap();
        assert!(target.join("Contents/new").exists());
        assert!(!target.join("Contents/old").exists());
        assert!(!dir.join(".Glide-old.app").exists() && !dir.join(".Glide-update.app").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exchange_trades_two_folders_in_one_step() {
        let dir = std::env::temp_dir().join(format!("glide-exchange-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::create_dir_all(a.join("from-a")).unwrap();
        std::fs::create_dir_all(b.join("from-b")).unwrap();
        exchange(&a, &b).unwrap();
        assert!(a.join("from-b").exists() && b.join("from-a").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_replace_leaves_nothing_staged() {
        let dir = std::env::temp_dir().join(format!("glide-replace-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let staged = dir.join(".Glide-update.app");
        std::fs::create_dir_all(&staged).unwrap();
        // No Glide.app to replace: neither the swap nor the renames can work.
        assert!(replace(&staged, &dir.join("Glide.app")).is_err());
        assert!(!staged.exists() && !dir.join("Glide.app").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unsigned_app_fails_verification() {
        let dir = std::env::temp_dir().join(format!("glide-verify-test-{}", std::process::id()));
        let app = dir.join("Glide.app/Contents");
        std::fs::create_dir_all(&app).unwrap();
        let release = crate::release::parse(
            r#"{"tag_name":"v9.0.0","html_url":"h","assets":[{"name":"Glide.zip","browser_download_url":"u"}]}"#,
        )
        .unwrap();
        let err = verify(&dir.join("Glide.app"), &release).unwrap_err();
        assert!(err.contains("isn't signed by Glide's developer"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
