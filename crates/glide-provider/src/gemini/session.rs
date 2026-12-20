//! The `gemini --acp` child process: its files, arguments and environment, then the shared
//! ACP plumbing ([`crate::acp::spawn`]) driving Gemini's [`Machine`].

use super::acp::Machine;
use super::config;
use crate::{SessionSpec, Started};
use std::path::Path;
use std::process::Command;

/// Start a session; `user_gemini` is the user's own `~/.gemini` (for their sign-in).
pub fn spawn(binary: &str, path: String, spec: &SessionSpec, user_gemini: &Path) -> Result<Started, String> {
    let files = config::write_files(spec, user_gemini)?;
    let (set, remove) = config::env(&files, path);
    let mut cmd = Command::new(binary);
    cmd.args(config::args(spec)).current_dir(&spec.cwd);
    for (k, v) in set {
        cmd.env(k, v);
    }
    for k in remove {
        cmd.env_remove(k);
    }
    let (machine, init) = Machine::new(&spec.cwd.display().to_string(), spec.mcp.clone());
    crate::acp::spawn(cmd, machine, init, ())
}
