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

/// `area` (global points, any display) as a JPEG. Retina captures come at 2 px a point: kept
/// that sharp up to `max_width`, so small text in a picked area stays readable.
pub fn area(area: Rect, max_width: u32) -> Result<Screenshot, DesktopError> {
    // A file of its own: a capture that overran its wait is still running when the next starts.
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("glide-area-{}-{n}.jpg", std::process::id()));
    let p = path.to_string_lossy().to_string();
    let region = format!("-R{:.0},{:.0},{:.0},{:.0}", area.x, area.y, area.w.max(1.0), area.h.max(1.0));
    run("screencapture", &["-x", "-t", "jpg", &region, &p])?;
    let (px_w, px_h) = image_size(&p).unwrap_or((area.w.round() as u32, area.h.round() as u32));
    let width = px_w.min(max_width).max(1);
    if width < px_w {
        run("sips", &["--resampleWidth", &width.to_string(), "-s", "formatOptions", "75", &p])?;
    }
    let jpeg = std::fs::read(&path).map_err(|e| DesktopError::Failed(format!("reading screenshot: {e}")))?;
    let _ = std::fs::remove_file(&path);
    let height = (f64::from(px_h) * f64::from(width) / f64::from(px_w.max(1))).round() as u32;
    Ok(Screenshot { jpeg, width, height, points_per_pixel: area.w / f64::from(width) })
}

/// An image's size in pixels, from `sips`.
fn image_size(path: &str) -> Option<(u32, u32)> {
    let out = Command::new("sips").args(["-g", "pixelWidth", "-g", "pixelHeight", path]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let value = |key: &str| text.lines().find_map(|l| l.trim().strip_prefix(key)?.trim().parse().ok());
    Some((value("pixelWidth:")?, value("pixelHeight:")?))
}

fn run(cmd: &str, args: &[&str]) -> Result<(), DesktopError> {
    run_within(cmd, args, RUN_MAX)
}

fn run_within(cmd: &str, args: &[&str], max: std::time::Duration) -> Result<(), DesktopError> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| DesktopError::Failed(format!("{cmd}: {e}")))?;
    // A capture takes ~150 ms; one that hangs mustn't hold up the agent (or the user's answer).
    let deadline = std::time::Instant::now() + max;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(DesktopError::Failed(format!("{cmd} took over {} ms", max.as_millis())));
            }
            Err(e) => return Err(DesktopError::Failed(format!("{cmd}: {e}"))),
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut e, &mut err);
    }
    let err = err.trim().to_string();
    if cmd == "screencapture" {
        return Err(DesktopError::Permission(format!("Screen Recording for Glide ({err})")));
    }
    Err(DesktopError::Failed(format!("{cmd}: {err}")))
}

/// The longest a `screencapture` or `sips` run may take.
const RUN_MAX: std::time::Duration = std::time::Duration::from_secs(4);

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_hung_tool_is_stopped() {
        let started = Instant::now();
        let r = run_within("/bin/sleep", &["5"], Duration::from_millis(150));
        assert!(matches!(r, Err(DesktopError::Failed(ref m)) if m.contains("took over")), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    }

    #[test]
    fn a_quick_tool_runs_as_before() {
        assert!(run_within("/usr/bin/true", &[], Duration::from_secs(2)).is_ok());
        assert!(matches!(run_within("/usr/bin/false", &[], Duration::from_secs(2)), Err(DesktopError::Failed(_))));
    }
}
