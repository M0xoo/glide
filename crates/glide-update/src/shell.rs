//! Running the macOS tools the updater leans on (curl, ditto, codesign, spctl, shasum, plutil).

use std::process::Command;

/// Run `program args…`; its stdout on success, else what it said on stderr.
pub fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let err = err.trim();
    let name = program.rsplit('/').next().unwrap_or(program);
    if err.is_empty() {
        return Err(format!("{name} failed ({})", out.status));
    }
    // Most tools already start the line with their name ("curl: (6) Could not resolve host").
    let line = last_line(err);
    Err(format!("{name}: {}", line.strip_prefix(&format!("{name}: ")).unwrap_or(line)))
}

fn last_line(text: &str) -> &str {
    text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(text).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_named_once_in_its_error() {
        let err = output("/usr/bin/curl", &["-fsS", "--max-time", "5", "file:///nonexistent-glide-test"]).unwrap_err();
        assert!(err.starts_with("curl: (") && !err.contains("curl: curl:"), "{err}");
    }
}
