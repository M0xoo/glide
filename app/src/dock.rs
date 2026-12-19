//! Keeps the panel where the user put it. Rune re-places an overlay from its placement whenever
//! its height changes (a message sent, a line added), which would snap a dragged panel back to
//! the default spot. So the dock watches the panel's real window frame, and once it comes to
//! rest after a drag, pins it there: in the lower half of the screen by its bottom-left corner
//! (it grows upward, a card opening above the line), in the upper half by its top-left (it
//! grows downward, the card opening below), so a card always has room.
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long the panel must sit still before its spot is pinned.
const SETTLE: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(100);
/// Moves smaller than this are rounding, not the user.
const SLOP: f32 = 1.0;
/// The panel's height as one line.
const LINE_H: f32 = 44.0;

/// Which edge of the screen the panel is pinned to, and so which way it grows when a card
/// opens: from the bottom, upward (the card above the line); from the top, downward (the card
/// below it), so a panel parked near the top never grows off the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    Top,
    #[default]
    Bottom,
}

/// The card opens below the line (the panel is pinned to the top). Read by the panel's view
/// and by the drag code (where the text is).
static CARD_BELOW: AtomicBool = AtomicBool::new(false);

pub fn card_below() -> bool {
    CARD_BELOW.load(Ordering::Relaxed)
}

pub fn set_side(side: Side) {
    CARD_BELOW.store(side == Side::Top, Ordering::Relaxed);
}

/// The panel's spot: its left edge and its distance from the edge it's pinned to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pin {
    left: f32,
    margin: f32,
    side: Side,
}

impl Pin {
    /// The spot of the line (the one-line strip, `LINE_H` tall) whose top is at `line_top`:
    /// pinned to the nearer half's edge.
    fn of_line(left: f32, line_top: f32, screen_h: f32) -> Self {
        if line_top + LINE_H / 2.0 < screen_h / 2.0 {
            Pin { left, margin: line_top, side: Side::Top }
        } else {
            Pin { left, margin: screen_h - (line_top + LINE_H), side: Side::Bottom }
        }
    }

    /// Where the line's top is on a screen `screen_h` tall.
    fn line_top(self, screen_h: f32) -> f32 {
        match self.side {
            Side::Top => self.margin,
            Side::Bottom => screen_h - self.margin - LINE_H,
        }
    }

    fn near(self, other: Pin, screen_h: f32) -> bool {
        (self.left - other.left).abs() <= SLOP && (self.line_top(screen_h) - other.line_top(screen_h)).abs() <= SLOP
    }

    /// Does the line, `width` wide, at this spot sit wholly on a `screen` (w, h)?
    fn fits(self, screen: (f32, f32), width: f32) -> bool {
        (0.0..=screen.0 - width).contains(&self.left) && (0.0..=screen.1 - LINE_H).contains(&self.line_top(screen.1))
    }

    fn placement(self) -> OverlayPlacement {
        let edge = match self.side {
            Side::Top => ScreenEdge::Top,
            Side::Bottom => ScreenEdge::Bottom,
        };
        OverlayPlacement::Edge { edge, margin: self.margin, align: Align::Start, inset: self.left }
    }

    fn to_text(self) -> String {
        format!("{} {} {}\n", self.left, self.margin, if self.side == Side::Top { "top" } else { "bottom" })
    }

    /// `left margin [top|bottom]` (older files have no side: bottom).
    fn from_text(text: &str) -> Option<Pin> {
        let mut parts = text.split_whitespace();
        let left = parts.next()?.parse().ok()?;
        let margin = parts.next()?.parse().ok()?;
        let side = if parts.next() == Some("top") { Side::Top } else { Side::Bottom };
        Some(Pin { left, margin, side })
    }
}

/// What the dock wants done after a look at the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    /// Pin the panel at this spot (and save it).
    Pin(Pin),
    /// The spot doesn't fit the screen any more: back to the default place.
    Home,
    /// The panel grew the wrong way from its spot (a card pushed its line off it): place it
    /// at its spot again. Not saved: the spot hasn't changed.
    Replace(Pin),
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
    /// The edge the panel is pinned to now: where the line is in its frame (the card's on
    /// the other side of it).
    side: Side,
    /// We just pinned it to the other edge, and when: until its window lands there, the frames
    /// seen are the old layout's (read from the new side they'd look off-screen).
    flipped: Option<(Pin, Instant)>,
    /// Since when the panel has looked grown the wrong way.
    wrong_since: Option<Instant>,
    /// The height it was put back at already (once per card, never a loop).
    replaced_at: Option<f64>,
}

/// How long a window may take to land after its side flipped.
const FLIP_MAX: Duration = Duration::from_secs(2);

impl Tracker {
    pub fn new(side: Side) -> Self {
        Tracker { side, ..Default::default() }
    }

    pub fn look(&mut self, frame: Rect, screen: (f32, f32), now: Instant, button_down: bool) -> Option<Move> {
        if let Some(fix) = self.grew_wrong_way(frame, screen, now, button_down) {
            return fix;
        }
        // The line is the frame's top strip when the card opens below it, else its bottom one:
        // a card opening or closing doesn't move the line, so it isn't a move.
        let line_top = match self.side {
            Side::Top => frame.y as f32,
            Side::Bottom => (frame.y + frame.h) as f32 - LINE_H,
        };
        let pin = Pin::of_line(frame.x as f32, line_top, screen.1);
        if let Some((target, at)) = self.flipped {
            if !pin.near(target, screen.1) && now.duration_since(at) < FLIP_MAX {
                return None;
            }
            self.flipped = None;
        }
        match self.seen {
            Some((p, _)) if p.near(pin, screen.1) => {}
            _ => self.seen = Some((pin, now)),
        }
        let (pin, since) = self.seen?;
        if now.duration_since(since) < SETTLE || button_down {
            return None;
        }
        if !pin.fits(screen, frame.w as f32) {
            self.placed = true;
            self.side = Side::Bottom;
            return Some(Move::Home);
        }
        if self.placed || self.rest.is_none() {
            // Our own placement (or where the panel opened): that's where it rests.
            self.placed = false;
            self.rest = Some(pin);
            return None;
        }
        if self.rest.is_some_and(|r| r.near(pin, screen.1)) {
            return None;
        }
        // The user moved it.
        self.rest = Some(pin);
        self.placed = true;
        if pin.side != self.side {
            self.flipped = Some((pin, now));
        }
        self.side = pin.side;
        Some(Move::Pin(pin))
    }
}

impl Tracker {
    /// A card should grow the panel away from its pinned edge, leaving the line where it is.
    /// If the line is where it rests but on the wrong strip of the frame (the card went the
    /// other way, off the screen's edge), put the panel back at its spot, once per card. Read
    /// as a move instead, it would be pinned in the wrong place or sent home.
    /// `Some(decision)` when the frame is grown the wrong way; `None` to look as usual.
    fn grew_wrong_way(&mut self, frame: Rect, screen: (f32, f32), now: Instant, button_down: bool) -> Option<Option<Move>> {
        let card = frame.h as f32 - LINE_H;
        if card <= SLOP {
            self.replaced_at = None;
        }
        let rest = self.rest.filter(|_| card > SLOP && !button_down && self.flipped.is_none());
        let Some(rest) = rest else {
            self.wrong_since = None;
            return None;
        };
        let expected = rest.line_top(screen.1);
        let (top_strip, bottom_strip) = (frame.y as f32, (frame.y + frame.h) as f32 - LINE_H);
        let (here, other) = match self.side {
            Side::Top => (top_strip, bottom_strip),
            Side::Bottom => (bottom_strip, top_strip),
        };
        if (here - expected).abs() <= SLOP || (other - expected).abs() > SLOP {
            self.wrong_since = None;
            return None;
        }
        let since = *self.wrong_since.get_or_insert(now);
        // Two looks in a row (~100 ms): long enough to skip a frame mid-resize, short enough
        // that a card on the wrong side only flickers.
        if now.duration_since(since) < POLL || self.replaced_at == Some(frame.h) {
            return Some(None);
        }
        self.replaced_at = Some(frame.h);
        self.wrong_since = None;
        Some(Some(Move::Replace(rest)))
    }
}

/// Where the panel was left last time, if it still fits on a `screen` (w, h) display for a
/// panel `width` wide; the card opens on the side that keeps it on screen.
pub fn saved(screen: (f32, f32), width: f32) -> Option<OverlayPlacement> {
    let pin = Pin::from_text(&std::fs::read_to_string(file()).ok()?)?;
    pin.fits(screen, width).then(|| {
        set_side(pin.side);
        pin.placement()
    })
}

pub fn start(panel: OverlayHandle<Panel>, screen: fn() -> (f32, f32), home: fn() -> OverlayPlacement) {
    std::thread::Builder::new()
        .name("glide-dock".into())
        .spawn(move || {
            let mut tracker = Tracker::new(if card_below() { Side::Top } else { Side::Bottom });
            loop {
                std::thread::sleep(POLL);
                let Some(frame) = panel.window_number().and_then(window_frame) else { continue };
                let (placement, side) = match tracker.look(frame, screen(), Instant::now(), primary_button_down()) {
                    Some(Move::Pin(pin)) => {
                        save(pin);
                        (pin.placement(), pin.side)
                    }
                    Some(Move::Home) => {
                        let _ = std::fs::remove_file(file());
                        (home(), Side::Bottom)
                    }
                    Some(Move::Replace(pin)) => (pin.placement(), pin.side),
                    None => continue,
                };
                // The card moves to the side that has room: redrawn with it there, then placed.
                if card_below() != (side == Side::Top) {
                    set_side(side);
                    panel.update(|_, _| {});
                }
                panel.set_placement(Some(placement));
            }
        })
        .expect("spawn dock");
}

fn save(pin: Pin) {
    let _ = std::fs::create_dir_all(glide_engine::settings::support_dir());
    let _ = std::fs::write(file(), pin.to_text());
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
        let moved = rest(&mut t, &mut clock, at(200.0, 700.0), SCREEN);
        assert_eq!(moved, Some(Move::Pin(Pin { left: 200.0, margin: 336.0, side: Side::Bottom })));
        assert_eq!(rest(&mut t, &mut clock, at(200.0, 700.0), SCREEN), None, "and then left alone");
    }

    #[test]
    fn near_the_top_it_pins_by_its_top_so_a_card_opens_below() {
        let (mut t, mut clock) = (Tracker::default(), Instant::now());
        rest(&mut t, &mut clock, at(822.0, 1014.0), SCREEN);
        let moved = rest(&mut t, &mut clock, at(300.0, 60.0), SCREEN);
        assert_eq!(moved, Some(Move::Pin(Pin { left: 300.0, margin: 60.0, side: Side::Top })));
        assert!(matches!(moved.map(|m| match m { Move::Pin(p) => p.placement(), _ => unreachable!() }),
            Some(OverlayPlacement::Edge { edge: ScreenEdge::Top, .. })));
        // Placed there, a card opens: the panel grows downward, its line stays at the top.
        rest(&mut t, &mut clock, at(300.0, 60.0), SCREEN);
        let tall = Rect::new(300.0, 60.0, 276.0, 244.0);
        assert_eq!(rest(&mut t, &mut clock, tall, SCREEN), None, "a card opening is not a move");
        // Dragged back down past the middle: pinned by its bottom again, the card above.
        let moved = rest(&mut t, &mut clock, Rect::new(300.0, 700.0, 276.0, 244.0), SCREEN);
        assert_eq!(moved, Some(Move::Pin(Pin { left: 300.0, margin: 1080.0 - 700.0 - 44.0, side: Side::Bottom })), "the line is the top strip");
    }

    #[test]
    fn a_window_slow_to_flip_sides_isnt_sent_home() {
        // Dropped near the top with a 244pt card open (the card above, so the window starts
        // 200pt above the line): pinned by its top. The window server reports the old frame
        // for a while: wait for the new one, don't read it as off-screen.
        let (mut t, mut clock) = (Tracker::default(), Instant::now());
        rest(&mut t, &mut clock, Rect::new(822.0, 836.0, 276.0, 244.0), SCREEN);
        let moved = rest(&mut t, &mut clock, Rect::new(300.0, -190.0, 276.0, 244.0), SCREEN);
        assert_eq!(moved, Some(Move::Pin(Pin { left: 300.0, margin: 10.0, side: Side::Top })));
        for _ in 0..5 {
            assert_eq!(rest(&mut t, &mut clock, Rect::new(300.0, -190.0, 276.0, 244.0), SCREEN), None, "stale frame");
        }
        assert_eq!(rest(&mut t, &mut clock, Rect::new(300.0, 10.0, 276.0, 244.0), SCREEN), None, "landed");
        assert_eq!(rest(&mut t, &mut clock, Rect::new(300.0, 10.0, 276.0, 244.0), SCREEN), None);
    }

    #[test]
    fn never_chases_its_own_placement() {
        // Our pin lands 180pt lower than meant (a stale screen size, an inset, anything):
        // adopt it; don't pin again, or the panel walks down the screen.
        let (mut t, mut clock) = (Tracker::default(), Instant::now());
        rest(&mut t, &mut clock, at(822.0, 1014.0), SCREEN);
        assert!(matches!(rest(&mut t, &mut clock, at(200.0, 600.0), SCREEN), Some(Move::Pin(_))));
        for _ in 0..5 {
            assert_eq!(rest(&mut t, &mut clock, at(200.0, 780.0), SCREEN), None);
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
        // Parked low; a question card makes it 200pt taller, upward, keeping its bottom.
        let (mut t, mut clock) = (Tracker::default(), Instant::now());
        rest(&mut t, &mut clock, at(822.0, 1014.0), SCREEN);
        assert!(matches!(rest(&mut t, &mut clock, at(300.0, 800.0), SCREEN), Some(Move::Pin(_))));
        let tall = Rect::new(300.0, 600.0, 276.0, 244.0);
        assert_eq!(rest(&mut t, &mut clock, tall, SCREEN), None, "same bottom-left: stays");
    }

    #[test]
    fn a_panel_that_grew_the_wrong_way_is_put_back_not_sent_home() {
        // Reopened at its saved spot near the top (card below). Seen live: a card made it grow
        // upward instead, off the top of the screen, and the panel was sent home.
        let (mut t, mut clock) = (Tracker::new(Side::Top), Instant::now());
        assert_eq!(rest(&mut t, &mut clock, at(1600.0, 74.0), SCREEN), None);
        let grew_up = Rect::new(1600.0, -126.0, 276.0, 244.0);
        let pin = Pin { left: 1600.0, margin: 74.0, side: Side::Top };
        assert_eq!(rest(&mut t, &mut clock, grew_up, SCREEN), Some(Move::Replace(pin)));
        // Put back, it grows the right way: nothing more to do.
        assert_eq!(rest(&mut t, &mut clock, Rect::new(1600.0, 74.0, 276.0, 244.0), SCREEN), None);
        assert_eq!(rest(&mut t, &mut clock, at(1600.0, 74.0), SCREEN), None, "card closed");
    }

    #[test]
    fn a_low_panel_that_grew_down_is_put_back_too() {
        let (mut t, mut clock) = (Tracker::new(Side::Bottom), Instant::now());
        assert_eq!(rest(&mut t, &mut clock, at(822.0, 900.0), SCREEN), None);
        let grew_down = Rect::new(822.0, 900.0, 276.0, 244.0);
        assert_eq!(rest(&mut t, &mut clock, grew_down, SCREEN), Some(Move::Replace(Pin { left: 822.0, margin: 136.0, side: Side::Bottom })));
    }

    #[test]
    fn putting_back_is_tried_once_per_card_not_forever() {
        let (mut t, mut clock) = (Tracker::new(Side::Top), Instant::now());
        rest(&mut t, &mut clock, at(1600.0, 74.0), SCREEN);
        let grew_up = Rect::new(1600.0, -126.0, 276.0, 244.0);
        assert!(matches!(rest(&mut t, &mut clock, grew_up, SCREEN), Some(Move::Replace(_))));
        for _ in 0..5 {
            assert_eq!(rest(&mut t, &mut clock, grew_up, SCREEN), None, "still wrong: not again and again, and not home");
        }
    }

    #[test]
    fn the_saved_spot_keeps_its_side() {
        let top = Pin { left: 300.0, margin: 60.0, side: Side::Top };
        assert_eq!(Pin::from_text(&top.to_text()), Some(top));
        assert_eq!(Pin::from_text("200 736\n"), Some(Pin { left: 200.0, margin: 736.0, side: Side::Bottom }), "an older file");
        assert_eq!(Pin::from_text("junk"), None);
    }
}
