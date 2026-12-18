//! Screenshots via the system `screencapture` tool, resized with `sips`. Windows that ask
//! not to be captured (Glide's own overlays) are left out by the OS.

use crate::{DesktopError, Screenshot};
use glide_core::Rect;
use std::process::Command;

pub fn main_display(screen: Rect, max_width: u32) -> Result<Screenshot, DesktopError> {
    let path = std::env::temp_dir().join(format!("glide-shot-{}.jpg", std::process::id()));
    let p = path.to_string_lossy().to_string();
    run("screencapture", &["-x", "-m", "-t", "jpg", &p])?;
    let width = max_width.min(screen.w.round() as u32).max(320);
    run("sips", &["--resampleWidth", &width.to_string(), "-s", "formatOptions", "72", &p])?;
    let jpeg = std::fs::read(&path).map_err(|e| DesktopError::Failed(format!("reading screenshot: {e}")))?;
    let _ = std::fs::remove_file(&path);
    let points_per_pixel = screen.w / f64::from(width);
    Ok(Screenshot { jpeg, width, height: (screen.h / points_per_pixel).round() as u32, points_per_pixel })
}

fn run(cmd: &str, args: &[&str]) -> Result<(), DesktopError> {
    let out = Command::new(cmd).args(args).output().map_err(|e| DesktopError::Failed(format!("{cmd}: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if cmd == "screencapture" {
        return Err(DesktopError::Permission(format!("Screen Recording for Glide ({err})")));
    }
    Err(DesktopError::Failed(format!("{cmd}: {err}")))
}
