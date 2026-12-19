//! Keeps the panel where the user put it. Rune re-places an overlay from its placement whenever
//! its height changes (a message sent, a line added), which would snap a dragged panel back to
//! the default spot. So the dock watches the panel's real window frame, and once it comes to
//! rest after a drag, pins it there by its bottom-left corner: it then grows upward in place.
//! The spot is saved, so Glide reopens where you left it.
//!
//! Two rules keep it from fighting the user or itself:
//! - It only pins after a move it didn't make (a drag). Wherever its own re-placement lands is
//!   adopted as is, never "corrected": a correction that lands off by a few points would be
//!   corrected again, and again, walking the panel across the screen. (That happened: the
//!   screen height was read once at launch, a display change made it wrong, and every pin put
//!   the panel lower until it hit the bottom.)
//! - The screen is measured on every poll, so display changes are seen at once; a spot that no
//!   longer fits on the screen sends the panel home.
//!
//! It reads the frame from the window server because an OS-driven drag of an overlay doesn't
//! reach Rune's layout callbacks.

use crate::panel::Panel;
use glide_core::Rect;
use glide_desktop::macos::{primary_button_down, window_frame};
use rune::{Align, OverlayHandle, OverlayPlacement, ScreenEdge};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long the panel must sit still before its spot is pinned.
const SETTLE: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(100);
/// Moves smaller than this are rounding, not the user.
const SLOP: f32 = 1.0;
/// The panel's height as one line.
const LINE_H: f32 = 44.0;

/// The panel's spot: its left edge and its distance from the bottom of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pin {
    left: f32,
    bottom_margin: f32,
}

impl Pin {
    fn of(frame: Rect, screen_h: f32) -> Self {
        Pin { left: frame.x as f32, bottom_margin: screen_h - (frame.y + frame.h) as f32 }
    }

    fn near(self, other: Pin) -> bool {
        (self.left - other.left).abs() <= SLOP && (self.bottom_margin - other.bottom_margin).abs() <= SLOP
    }

    /// Does a panel of `size` at this spot sit wholly on a `screen` (w, h)?
    fn fits(self, screen: (f32, f32), size: (f32, f32)) -> bool {
        (0.0..=screen.0 - size.0).contains(&self.left) && (0.0..=screen.1 - size.1).contains(&self.bottom_margin)
    }

    fn placement(self) -> OverlayPlacement {
        OverlayPlacement::Edge { edge: ScreenEdge::Bottom, margin: self.bottom_margin, align: Align::Start, inset: self.left }
    }
}

/// What the dock wants done after a look at the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    /// Pin the panel at this spot (and save it).
    Pin(Pin),
    /// The spot doesn't fit the screen any more: back to the default place.
    Home,
}

/// The dock's decisions, apart from any window (so they can be tested).
#[derive(Debug, Default)]
pub struct Tracker {
    /// The spot the panel rests at: where we last placed it, or where it first appeared.
    rest: Option<Pin>,
    /// The latest spot seen, and since when.
    seen: Option<(Pin, Instant)>,
    /// We just moved the panel ourselves: adopt where it lands instead of reacting to it.
    placed: bool,
}

impl Tracker {
    pub fn look(&mut self, frame: Rect, screen: (f32, f32), now: Instant, button_down: bool) -> Option<Move> {
        let pin = Pin::of(frame, screen.1);
        match self.seen {
            Some((p, _)) if p.near(pin) => {}
            _ => self.seen = Some((pin, now)),
        }
        let (pin, since) = self.seen?;
        if now.duration_since(since) < SETTLE || button_down {
            return None;
        }
        // Judge the spot by the one-line panel: a question card grows it for a moment, and
        // that alone mustn't send a panel parked near the top back home.
        let size = (frame.w as f32, (frame.h as f32).min(LINE_H));
        if !pin.fits(screen, size) {
            self.placed = true;
            return Some(Move::Home);
        }
        if self.placed || self.rest.is_none() {
            // Our own placement (or where the panel opened): that's where it rests.
            self.placed = false;
            self.rest = Some(pin);
            return None;
        }
        if self.rest.is_some_and(|r| r.near(pin)) {
            return None;
        }
        // The user moved it.
        self.rest = Some(pin);
        self.placed = true;
        Some(Move::Pin(pin))
    }
}

/// Where the panel was left last time, if it still fits on a `screen` (w, h) display for a
/// panel `size` (w, h).
pub fn saved(screen: (f32, f32), size: (f32, f32)) -> Option<OverlayPlacement> {
    let text = std::fs::read_to_string(file()).ok()?;
    let mut nums = text.split_whitespace().map(str::parse::<f32>);
    let pin = Pin { left: nums.next()?.ok()?, bottom_margin: nums.next()?.ok()? };
    pin.fits(screen, size).then(|| pin.placement())
}

/// Keep `panel` where the user leaves it. `screen` measures the main display now; `home` is
/// the default placement.
pub fn start(panel: OverlayHandle<Panel>, screen: fn() -> (f32, f32), home: fn() -> OverlayPlacement) {
    std::thread::Builder::new()
        .name("glide-dock".into())
        .spawn(move || {
            let mut tracker = Tracker::default();
            loop {
                std::thread::sleep(POLL);
                let Some(frame) = panel.window_number().and_then(window_frame) else { continue };
                match tracker.look(frame, screen(), Instant::now(), primary_button_down()) {
                    Some(Move::Pin(pin)) => {
                        panel.set_placement(Some(pin.placement()));
                        save(pin);
                    }
                    Some(Move::Home) => {
                        panel.set_placement(Some(home()));
                        let _ = std::fs::remove_file(file());
                    }
                    None => {}
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f32, f32) = (1920.0, 1080.0);

    fn at(x: f64, y: f64) -> Rect {
        Rect::new(x, y, 276.0, 44.0)
    }

    /// Feed one frame for long enough to settle; return the last decision.
    fn rest(t: &mut Tracker, clock: &mut Instant, frame: Rect, screen: (f32, f32)) -> Option<Move> {
        let mut last = None;
        for _ in 0..4 {
            *clock += POLL;
            if let Some(m) = t.look(frame, screen, *clock, false) {
                last = Some(m);
            }
        }
        last
    }

    #[test]
    fn a_drag_is_pinned_once() {
        let (mut t, mut clock) = (Tracker::default(), Instant::now());
        assert_eq!(rest(&mut t, &mut clock, at(822.0, 1014.0), SCREEN), None, "where it opens is not a move");
        let moved = rest(&mut t, &mut clock, at(200.0, 300.0), SCREEN);
        assert_eq!(moved, Some(Move::Pin(Pin { left: 200.0, bottom_margin: 736.0 })));
        assert_eq!(rest(&mut t, &mut clock, at(200.0, 300.0), SCREEN), None, "and then left alone");
    }

    #[test]
    fn never_chases_its_own_placement() {
        // Our pin lands 180pt lower than meant (a stale screen size, an inset, anything):
        // adopt it; don't pin again, or the panel walks down the screen.
        let (mut t, mut clock) = (Tracker::default(), Instant::now());
        rest(&mut t, &mut clock, at(822.0, 1014.0), SCREEN);
        assert!(matches!(rest(&mut t, &mut clock, at(200.0, 300.0), SCREEN), Some(Move::Pin(_))));
        for _ in 0..5 {
            assert_eq!(rest(&mut t, &mut clock, at(200.0, 480.0), SCREEN), None);
        }
    }

    #[test]
    fn waits_for_the_drag_to_end() {
        let (mut t, mut clock) = (Tracker::default(), Instant::now());
        rest(&mut t, &mut clock, at(822.0, 1014.0), SCREEN);
        for _ in 0..10 {
            clock += POLL;
            assert_eq!(t.look(at(200.0, 300.0), SCREEN, clock, true), None, "button still down");
        }
    }

    #[test]
    fn a_spot_off_the_new_screen_goes_home() {
        let (mut t, mut clock) = (Tracker::default(), Instant::now());
        rest(&mut t, &mut clock, at(1500.0, 1000.0), SCREEN);
        // The display shrinks to 1440×900: the panel is now off its bottom-right.
        assert_eq!(rest(&mut t, &mut clock, at(1500.0, 1000.0), (1440.0, 900.0)), Some(Move::Home));
    }

    #[test]
    fn a_question_growing_the_panel_is_not_a_move() {
        // Parked near the top; a question card makes it 200pt taller, upward, keeping its bottom.
        let (mut t, mut clock) = (Tracker::default(), Instant::now());
        rest(&mut t, &mut clock, at(822.0, 1014.0), SCREEN);
        assert!(matches!(rest(&mut t, &mut clock, at(300.0, 60.0), SCREEN), Some(Move::Pin(_))));
        let tall = Rect::new(300.0, -140.0, 276.0, 244.0);
        assert_eq!(rest(&mut t, &mut clock, tall, SCREEN), None, "same bottom-left: stays, isn't sent home");
    }
}
