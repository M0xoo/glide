//! A Codex home (`CODEX_HOME`) of Glide's own, so nothing in the user's `~/.codex` reaches a
//! Glide session (config.toml with its MCP servers, developer instructions and model provider,
//! AGENTS.md, skills, plugins, history) and nothing Codex writes lands there.
//!
//! The one thing shared is the login: `auth.json` here is a symlink to the user's. Codex
//! resolves it and writes the file it points to, taking the lock next to it (checked against
//! Codex 0.177: a login through the link updated the target and left the link in place), so a
//! token refresh during a Glide session lands in the user's own file under the same lock their
//! own Codex uses, and can't leave them holding a spent refresh token. Should a Codex ever
//! replace the link with a file of its own, [`reconcile`] copies a newer, valid login back and
//! puts the link back.

use serde_json::Value;
use std::path::{Path, PathBuf};

const AUTH: &str = "auth.json";

/// The user's own Codex home.
pub fn real() -> PathBuf {
    match std::env::var("CODEX_HOME") {
        Ok(h) if !h.is_empty() => PathBuf::from(h),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".codex"),
    }
}

/// Where Glide's own home for one-off CLI calls (`--version`, `features list`) lives.
pub fn for_cli() -> PathBuf {
    std::env::temp_dir().join("glide-codex-home")
}

/// Make `dir` a Codex home holding only the user's login (none if they signed out).
pub fn prepare(dir: &Path, real: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    reconcile(dir, real);
    let (link, target) = (dir.join(AUTH), real.join(AUTH));
    let linked = std::fs::read_link(&link).is_ok_and(|t| t == target);
    if !target.exists() {
        // Signed out of Codex: so is Glide.
        let _ = std::fs::remove_file(&link);
    } else if !linked {
        let _ = std::fs::remove_file(&link);
        symlink(&target, &link).map_err(|e| format!("can't link Codex's login into {}: {e}", dir.display()))?;
    }
    Ok(())
}

/// If Codex replaced the login link with a file of its own: carry a newer, valid login back to
/// the user's home (atomically, 0600), drop the copy and link again.
pub fn reconcile(dir: &Path, real: &Path) {
    let link = dir.join(AUTH);
    let Ok(meta) = std::fs::symlink_metadata(&link) else { return };
    if !meta.is_file() {
        return;
    }
    let target = real.join(AUTH);
    let ours = std::fs::read_to_string(&link).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let theirs = std::fs::read_to_string(&target).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    // No login in the user's home means they signed out: never sign them back in.
    if let (Some(ours), Some(theirs)) = (&ours, &theirs) {
        if valid(ours) && newer(ours, theirs) {
            let _ = write_private(&target, &serde_json::to_string_pretty(ours).unwrap_or_default());
        }
    }
    let _ = std::fs::remove_file(&link);
    if target.exists() {
        let _ = symlink(&target, &link);
    }
}

fn valid(auth: &Value) -> bool {
    auth["tokens"]["refresh_token"].as_str().is_some_and(|t| !t.is_empty()) || auth["OPENAI_API_KEY"].as_str().is_some_and(|k| !k.is_empty())
}

/// Whether `a` was refreshed after `b` (Codex writes `last_refresh` as RFC 3339 UTC, so the
/// strings sort by time). Unsure means no.
fn newer(a: &Value, b: &Value) -> bool {
    match (a["last_refresh"].as_str(), b["last_refresh"].as_str()) {
        (Some(a), Some(b)) => a.ends_with('Z') && b.ends_with('Z') && a.len() == b.len() && a > b,
        (Some(_), None) => true,
        _ => false,
    }
}

/// Write `path` whole or not at all, readable by its owner only.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("glide-{}.tmp", std::process::id()));
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::fs::copy(target, link).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("glide-codex-home-test-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn login(refreshed: &str, token: &str) -> String {
        format!(r#"{{"auth_mode":"chatgpt","tokens":{{"refresh_token":"{token}","access_token":"a"}},"last_refresh":"{refreshed}"}}"#)
    }

    #[test]
    fn holds_only_a_link_to_the_users_login() {
        let (real, dir) = (tmp("real1"), tmp("dir1"));
        std::fs::write(real.join("auth.json"), login("2026-12-13T22:25:38.277410Z", "r1")).unwrap();
        std::fs::write(real.join("config.toml"), "developer_instructions = \"x\"").unwrap();
        std::fs::write(real.join("AGENTS.md"), "be a pirate").unwrap();
        prepare(&dir, &real).unwrap();
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["auth.json"]);
        assert_eq!(std::fs::read_link(dir.join("auth.json")).unwrap(), real.join("auth.json"));
        // Again: nothing changes.
        prepare(&dir, &real).unwrap();
        assert_eq!(std::fs::read_link(dir.join("auth.json")).unwrap(), real.join("auth.json"));
    }

    #[test]
    fn signed_out_user_means_signed_out_glide() {
        let (real, dir) = (tmp("real2"), tmp("dir2"));
        std::fs::write(real.join("auth.json"), login("2026-12-13T22:25:38.277410Z", "r1")).unwrap();
        prepare(&dir, &real).unwrap();
        std::fs::remove_file(real.join("auth.json")).unwrap();
        prepare(&dir, &real).unwrap();
        assert!(std::fs::symlink_metadata(dir.join("auth.json")).is_err());
        // A copy Codex left behind doesn't sign the user back in either.
        std::fs::write(dir.join("auth.json"), login("2026-12-20T10:00:00.000000Z", "r2")).unwrap();
        prepare(&dir, &real).unwrap();
        assert!(!real.join("auth.json").exists());
        assert!(std::fs::symlink_metadata(dir.join("auth.json")).is_err());
    }

    #[test]
    fn a_newer_login_codex_wrote_here_goes_back_to_the_user() {
        let (real, dir) = (tmp("real3"), tmp("dir3"));
        std::fs::write(real.join("auth.json"), login("2026-12-13T22:25:38.277410Z", "old")).unwrap();
        std::fs::write(dir.join("auth.json"), login("2026-12-20T10:00:00.000000Z", "new")).unwrap();
        reconcile(&dir, &real);
        let back: Value = serde_json::from_str(&std::fs::read_to_string(real.join("auth.json")).unwrap()).unwrap();
        assert_eq!(back["tokens"]["refresh_token"], "new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(real.join("auth.json")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(std::fs::read_link(dir.join("auth.json")).unwrap(), real.join("auth.json"));
    }

    #[test]
    fn an_older_or_broken_copy_never_overwrites_the_users_login() {
        let (real, dir) = (tmp("real4"), tmp("dir4"));
        let theirs = login("2026-12-20T10:00:00.000000Z", "theirs");
        std::fs::write(real.join("auth.json"), &theirs).unwrap();
        std::fs::write(dir.join("auth.json"), login("2026-12-13T22:25:38.277410Z", "stale")).unwrap();
        reconcile(&dir, &real);
        assert_eq!(std::fs::read_to_string(real.join("auth.json")).unwrap(), theirs);
        std::fs::remove_file(dir.join("auth.json")).unwrap(); // Codex replaces the link, never writes through it here
        std::fs::write(dir.join("auth.json"), r#"{"last_refresh":"2027-01-01T00:00:00.000000Z","tokens":{}}"#).unwrap();
        reconcile(&dir, &real);
        assert_eq!(std::fs::read_to_string(real.join("auth.json")).unwrap(), theirs);
        std::fs::remove_file(dir.join("auth.json")).unwrap();
        std::fs::write(dir.join("auth.json"), "not json").unwrap();
        reconcile(&dir, &real);
        assert_eq!(std::fs::read_to_string(real.join("auth.json")).unwrap(), theirs);
        assert_eq!(std::fs::read_link(dir.join("auth.json")).unwrap(), real.join("auth.json"));
    }
}
