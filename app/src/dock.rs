//! Keeps the panel where the user put it. Rune re-places an overlay from its placement whenever
//! its height changes (a message sent, a line added), which would snap a dragged panel back to
//! the default spot. So the dock watches the panel's real window frame, and once it has come to
//! rest after a drag, pins it there by its bottom-left corner: it then grows upward in place.
//! The spot is saved, so Glide reopens where you left it.
//!
//! It reads the frame from the window server because an OS-driven drag of an overlay doesn't
//! reach Rune's layout callbacks.

use crate::panel::Panel;
use glide_desktop::macos::{primary_button_down, window_frame};
use rune::{Align, OverlayHandle, OverlayPlacement, ScreenEdge};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long the panel must sit still before its spot is pinned.
const SETTLE: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(100);
/// Moves smaller than this are rounding, not the user.
const SLOP: f32 = 1.0;

/// The panel's spot: its left edge and its distance from the bottom of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pin {
    left: f32,
    bottom_margin: f32,
}

impl Pin {
    fn near(self, other: Pin) -> bool {
        (self.left - other.left).abs() <= SLOP && (self.bottom_margin - other.bottom_margin).abs() <= SLOP
    }

    fn placement(self) -> OverlayPlacement {
        OverlayPlacement::Edge { edge: ScreenEdge::Bottom, margin: self.bottom_margin.max(0.0), align: Align::Start, inset: self.left.max(0.0) }
    }
}

/// Where the panel was left last time, if it still fits on a `screen` (w, h) display for a
/// panel `size` (w, h).
pub fn saved(screen: (f32, f32), size: (f32, f32)) -> Option<OverlayPlacement> {
    let text = std::fs::read_to_string(file()).ok()?;
    let mut nums = text.split_whitespace().map(str::parse::<f32>);
    let pin = Pin { left: nums.next()?.ok()?, bottom_margin: nums.next()?.ok()? };
    let fits = (0.0..=screen.0 - size.0).contains(&pin.left) && (0.0..=screen.1 - size.1).contains(&pin.bottom_margin);
    fits.then(|| pin.placement())
}

/// Keep `panel` where the user leaves it, on a display `screen_h` points tall.
pub fn start(panel: OverlayHandle<Panel>, screen_h: f32) {
    std::thread::Builder::new()
        .name("glide-dock".into())
        .spawn(move || {
            let mut pinned: Option<Pin> = None;
            let mut seen: Option<(Pin, Instant)> = None;
            loop {
                std::thread::sleep(POLL);
                let Some(f) = panel.window_number().and_then(window_frame) else { continue };
                let pin = Pin { left: f.x as f32, bottom_margin: screen_h - (f.y + f.h) as f32 };
                match seen {
                    Some((p, _)) if p.near(pin) => {}
                    _ => seen = Some((pin, Instant::now())),
                }
                let Some((pin, since)) = seen else { continue };
                let first = pinned.is_none();
                if since.elapsed() < SETTLE || pinned.is_some_and(|p| p.near(pin)) || primary_button_down() {
                    continue;
                }
                pinned = Some(pin);
                if first {
                    // Where it opened; nothing to move or save yet.
                    continue;
                }
                panel.set_placement(Some(pin.placement()));
                save(pin);
            }
        })
        .expect("spawn dock");
}

fn save(pin: Pin) {
    let _ = std::fs::create_dir_all(glide_engine::settings::support_dir());
    let _ = std::fs::write(file(), format!("{} {}\n", pin.left, pin.bottom_margin));
}

fn file() -> PathBuf {
    glide_engine::settings::support_dir().join("panel-position")
}
