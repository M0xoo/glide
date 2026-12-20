//! API keys, kept in the user's login Keychain (service "Glide API key", account = provider
//! id), never in settings.json. `GLIDE_KEY_<ID>` (e.g. `GLIDE_KEY_OPENROUTER`) overrides the
//! Keychain, for tests and CI.
//!
//! The key goes to `security` on its stdin (`security -i`), never in its arguments, so it
//! doesn't show up in the process list.

use std::collections::HashMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;

const SERVICE: &str = "Glide API key";
const SECURITY: &str = "/usr/bin/security";

/// Keys read this run (`None`: looked, there's none), so a session start doesn't wait on the
/// Keychain every time.
static CACHE: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);

fn env_var(provider: &str) -> String {
    format!("GLIDE_KEY_{}", provider.to_uppercase().replace(|c: char| !c.is_ascii_alphanumeric(), "_"))
}

/// The key for `provider`, if the user set one.
pub fn get(provider: &str) -> Option<String> {
    if let Ok(k) = std::env::var(env_var(provider)) {
        return Some(k).filter(|k| !k.trim().is_empty());
    }
    from_keychain(provider)
}

/// Whether `GLIDE_KEY_<ID>` sets the key (it wins over the Keychain).
pub fn in_env(provider: &str) -> bool {
    std::env::var(env_var(provider)).is_ok_and(|k| !k.trim().is_empty())
}

/// Whether the Keychain holds a key for `provider` (one from the environment doesn't count:
/// the Model sheet can't remove that).
pub fn in_keychain(provider: &str) -> bool {
    from_keychain(provider).is_some()
}

fn from_keychain(provider: &str) -> Option<String> {
    if let Some(hit) = CACHE.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|c| c.get(provider)) {
        return hit.clone();
    }
    // Not under the lock: a locked Keychain can keep `security` waiting on its unlock dialog.
    let out = Command::new(SECURITY).args(["find-generic-password", "-s", SERVICE, "-a", provider, "-w"]).stderr(Stdio::null()).output().ok()?;
    let found = if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|k| !k.is_empty())
    } else if out.status.code() == Some(ITEM_NOT_FOUND) {
        None
    } else {
        // Locked, or access refused: say "no key" now, but ask again next time.
        return None;
    };
    remember(provider, found.clone());
    found
}

/// `security`'s exit code when there's no such item (errSecItemNotFound).
const ITEM_NOT_FOUND: i32 = 44;

fn remember(provider: &str, key: Option<String>) {
    CACHE.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(provider.to_string(), key);
}

/// Whether `provider` has a key, without reading it into a string the caller keeps.
pub fn has(provider: &str) -> bool {
    get(provider).is_some()
}

/// Save (or, with an empty `key`, remove) the key for `provider`.
pub fn set(provider: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        let out = Command::new(SECURITY).args(["delete-generic-password", "-s", SERVICE, "-a", provider]).output().map_err(|e| format!("Couldn't reach the Keychain: {e}"))?;
        if !out.status.success() && out.status.code() != Some(ITEM_NOT_FOUND) {
            return Err(format!("The Keychain kept the key: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        remember(provider, None);
        return Ok(());
    }
    if key.chars().any(|c| c.is_control() || c == '"' || c == '\\') {
        return Err("That doesn't look like an API key.".into());
    }
    let mut child = Command::new(SECURITY)
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't reach the Keychain: {e}"))?;
    {
        let mut stdin = child.stdin.take().ok_or("Couldn't reach the Keychain.")?;
        writeln!(stdin, "add-generic-password -U -s \"{SERVICE}\" -a \"{provider}\" -l \"Glide: {provider}\" -w \"{key}\"")
            .map_err(|e| format!("Couldn't reach the Keychain: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("Couldn't reach the Keychain: {e}"))?;
    let err = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() || err.contains("error") {
        return Err(format!("The Keychain refused the key: {}", err.trim()));
    }
    remember(provider, Some(key.to_string()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_var_names_are_shell_safe() {
        assert_eq!(env_var("openrouter"), "GLIDE_KEY_OPENROUTER");
        assert_eq!(env_var("open-ai"), "GLIDE_KEY_OPEN_AI");
    }

    #[test]
    fn keys_that_would_break_the_command_are_refused() {
        assert!(set("glide-test-never", "abc\" -X \"").is_err());
        assert!(set("glide-test-never", "a\nb").is_err());
    }

    /// Real Keychain round trip. Ignored: it touches the user's login Keychain.
    #[test]
    #[ignore]
    fn round_trips_through_the_keychain() {
        set("glide-test", "sk-test-123").unwrap();
        assert_eq!(get("glide-test").as_deref(), Some("sk-test-123"));
        set("glide-test", "").unwrap();
        assert_eq!(get("glide-test"), None);
    }
}
