//! Drag the panel from anywhere on it, the input included.
//!
//! Rune moves a window only from a press on a drag band, and a text field keeps its presses: the
//! panel could be moved only by the slivers around its input, and a drag that began on the
//! text selected it instead. So a local AppKit monitor watches presses on the panel: once one
//! has travelled far enough to be a move, not a click or a selection, the window follows the
//! pointer, event by event, and Rune sees none of it.
//!
//! - Text (the input, a reply or question card) keeps short drags for selecting: a move starts
//!   only after [`TEXT_SLOP`]. Anywhere else, after [`SLOP`].
//! - When a press becomes a move, Rune sees its pointer leave the window (one drag event far
//!   outside), so the release lands off the panel and no button it began on fires (Rune takes
//!   a release where it last saw the pointer, not where the mouse-up says). Selectable text
//!   (the input, a reply) is the exception: a release there only places the caret, and the far
//!   drag would select all of it.
//! - Where it lands is pinned and saved by the dock, as after any drag.

use rune_objc::app_kit::{NSEvent, NSEventMask, NSEventType, NSWindow};
use rune_objc::foundation::NSThread;
use rune_objc::{msg_send, NSPoint, RcBlock, Retained};
use std::cell::RefCell;
use std::ptr::NonNull;
use std::sync::Mutex;

/// How far a press on text must travel before it moves the panel (shorter drags select).
pub const TEXT_SLOP: f64 = 24.0;
/// How far a press anywhere else must travel: past a click's wobble (Rune still takes a press
/// that moved up to 8 pt as a click).
pub const SLOP: f64 = 8.0;
/// The one-line strip at the panel's bottom (top, when the card opens below); beside it, the
/// card (text).
const LINE_H: f64 = 44.0;

/// The input's rect in the panel's window points (top-left origin), from its layout.
static INPUT: Mutex<Option<[f32; 4]>> = Mutex::new(None);
/// The open reply's text, likewise; `None` while no reply shows.
static REPLY: Mutex<Option<[f32; 4]>> = Mutex::new(None);

pub fn set_input_rect(rect: [f32; 4]) {
    *INPUT.lock().unwrap_or_else(|p| p.into_inner()) = Some(rect);
}

pub fn set_reply_rect(rect: Option<[f32; 4]>) {
    *REPLY.lock().unwrap_or_else(|p| p.into_inner()) = rect;
}

/// A press on the panel, and whether it has become a move.
struct Press {
    window: Retained<NSWindow>,
    from: NSPoint,
    origin: NSPoint,
    slop: f64,
    /// Begun on selectable text: its pointer stays put for Rune (see the module notes).
    on_selectable: bool,
    moving: bool,
}

thread_local! {
    static PRESS: RefCell<Option<Press>> = const { RefCell::new(None) };
    static MONITOR: RefCell<Option<Retained<rune_objc::AnyObject>>> = const { RefCell::new(None) };
}

/// Whether a press at `(x, y)` (window points, top-left origin) in a window `h` tall is on
/// text: the input, or the card beside the line (above it, or below it when `card_below`).
pub fn on_text(x: f64, y: f64, h: f64, card_below: bool, input: Option<[f32; 4]>) -> bool {
    let on_card = if card_below { y > LINE_H } else { y < h - LINE_H };
    on_card || in_rect(x, y, input)
}

/// Whether `(x, y)` is inside `rect` (`[x, y, w, h]`).
pub fn in_rect(x: f64, y: f64, rect: Option<[f32; 4]>) -> bool {
    rect.is_some_and(|[ix, iy, iw, ih]| {
        let (ix, iy, iw, ih) = (f64::from(ix), f64::from(iy), f64::from(iw), f64::from(ih));
        x >= ix && x <= ix + iw && y >= iy && y <= iy + ih
    })
}

/// Whether a press that travelled `(dx, dy)` is a move.
pub fn is_move(dx: f64, dy: f64, slop: f64) -> bool {
    dx.hypot(dy) >= slop
}

/// Watch presses on the window numbered `panel()` (main thread; once).
pub fn install(panel: fn() -> Option<u32>) {
    if !NSThread::is_main_thread() || MONITOR.with(|m| m.borrow().is_some()) {
        return;
    }
    let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        let raw = event.as_ptr();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: AppKit hands a live event to this main-thread callback.
            handle(unsafe { event.as_ref() }, panel)
        }))
        .unwrap_or(None)
        .unwrap_or(raw)
    });
    let mask = NSEventMask::LeftMouseDown | NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp;
    // SAFETY: main thread; AppKit copies the block, which returns the incoming event, null, or
    // an autoreleased replacement. The token is kept for the app's life.
    let token = unsafe { NSEvent::add_local_monitor(mask, &block) };
    MONITOR.with(|m| *m.borrow_mut() = token);
}

/// What to hand on instead of `event`: `None` passes it as is, `Some(null)` swallows it.
fn handle(event: &NSEvent, panel: fn() -> Option<u32>) -> Option<*mut NSEvent> {
    let kind = event.event_type();
    if kind == NSEventType::LeftMouseDown {
        // A new press ends any old one whose mouse-up never came (a tracking loop took it):
        // its drags must not move the panel from a press elsewhere.
        PRESS.with(|p| *p.borrow_mut() = None);
        let window = event.window()?;
        if panel().map(i64::from) != Some(event.window_number() as i64) {
            return None;
        }
        let frame = window.frame();
        let at = event.location_in_window();
        let input = *INPUT.lock().unwrap_or_else(|p| p.into_inner());
        let (x, y) = (at.x, frame.size.height - at.y);
        let slop = if on_text(x, y, frame.size.height, crate::dock::card_below(), input) { TEXT_SLOP } else { SLOP };
        let reply = *REPLY.lock().unwrap_or_else(|p| p.into_inner());
        let on_selectable = in_rect(x, y, input) || in_rect(x, y, reply);
        PRESS.with(|p| *p.borrow_mut() = Some(Press { window, from: NSEvent::mouse_location(), origin: frame.origin, slop, on_selectable, moving: false }));
        return None;
    }
    PRESS.with(|p| {
        let mut press = p.borrow_mut();
        let pr = press.as_mut()?;
        if kind == NSEventType::LeftMouseUp {
            let moved = pr.moving;
            let window_number = event.window_number();
            *press = None;
            // Rune saw the press: end it outside the window too.
            return moved.then(|| outside(event, window_number, NSEventType::LeftMouseUp));
        }
        let now = NSEvent::mouse_location();
        let (dx, dy) = (now.x - pr.from.x, now.y - pr.from.y);
        if !pr.moving && !is_move(dx, dy, pr.slop) {
            return None;
        }
        let started = !pr.moving;
        pr.moving = true;
        let to = NSPoint::new(pr.origin.x + dx, pr.origin.y + dy);
        // SAFETY: a live NSWindow on the main thread.
        unsafe {
            let (): () = msg_send![pr.window.as_objc_ptr(), setFrameOrigin: to];
        }
        // The first step of a move takes Rune's pointer off the panel (the button is still
        // down, so it sees it leave); the rest it never sees.
        if started && !pr.on_selectable {
            return Some(outside(event, event.window_number(), NSEventType::LeftMouseDragged));
        }
        Some(std::ptr::null_mut())
    })
}

/// A mouse event of `kind` like `event`, but far outside the window.
fn outside(event: &NSEvent, window_number: isize, kind: NSEventType) -> *mut NSEvent {
    let pressure = if kind == NSEventType::LeftMouseDragged { 1.0f32 } else { 0.0 };
    let far = NSPoint::new(-100_000.0, -100_000.0);
    // SAFETY: `+[NSEvent mouseEventWithType:...]` with the arguments of a plain mouse event; it
    // returns an autoreleased event (or nil, which swallows the original).
    unsafe {
        msg_send![
            rune_objc::class!(NSEvent),
            mouseEventWithType: kind,
            location: far,
            modifierFlags: event.modifier_flags(),
            timestamp: event.timestamp(),
            windowNumber: window_number,
            context: std::ptr::null_mut::<rune_objc::AnyObject>(),
            eventNumber: 0isize,
            clickCount: 1isize,
            pressure: pressure
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_the_input_and_the_card() {
        let input = Some([40.0, 8.0, 200.0, 28.0]);
        // One line, 44 tall: the input is text, the dot beside it isn't.
        assert!(on_text(100.0, 20.0, 44.0, false, input));
        assert!(!on_text(15.0, 20.0, 44.0, false, input));
        // A card above the line is text.
        assert!(on_text(15.0, 30.0, 200.0, false, input));
        assert!(!on_text(15.0, 180.0, 200.0, false, None));
        // Near the top of the screen the card opens below the line: the text is down there.
        assert!(on_text(15.0, 180.0, 200.0, true, None));
        assert!(!on_text(15.0, 20.0, 200.0, true, None));
    }

    #[test]
    fn a_long_drag_moves_a_short_one_doesnt() {
        assert!(!is_move(10.0, 10.0, TEXT_SLOP));
        assert!(is_move(0.0, 30.0, TEXT_SLOP));
        assert!(is_move(8.0, 0.0, SLOP));
        assert!(!is_move(4.0, 4.0, SLOP));
    }
}
