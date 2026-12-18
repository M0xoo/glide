//! Helpers for launching provider CLIs from a GUI app, which doesn't inherit the shell's PATH.

use std::path::Path;

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// Find `name` via an override env var, the usual install folders, then PATH.
pub fn find_binary(name: &str, override_var: &str) -> String {
    if let Ok(p) = std::env::var(override_var) {
        return p;
    }
    let home = home();
    [
        format!("{home}/.local/bin/{name}"),
        format!("{home}/.{name}/local/{name}"),
        format!("/opt/homebrew/bin/{name}"),
        format!("/usr/local/bin/{name}"),
    ]
    .into_iter()
    .find(|c| Path::new(c).exists())
    .unwrap_or_else(|| name.to_string())
}

/// PATH for child processes: install folders first, then whatever we inherited.
pub fn child_path() -> String {
    let inherited = std::env::var("PATH").unwrap_or_default();
    format!("{}/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin:{inherited}", home())
}
