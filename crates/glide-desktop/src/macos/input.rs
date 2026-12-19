//! Synthetic input. Every event carries [`GLIDE_MARK`] so the event tap can tell Glide's
//! own clicks and keys from the user's.

use super::ffi::*;
use crate::keys::{Chord, Modifiers};
use crate::Button;
use glide_core::Point;
use std::ptr;
use std::thread::sleep;
use std::time::Duration;

/// Stamped into `kCGEventSourceUserData` on every event Glide posts.
pub const GLIDE_MARK: i64 = 0x0617_1DE0;

/// One posted event, released after posting.
fn post(event: CGEventRef, flags: Option<u64>) {
    if event.is_null() {
        return;
    }
    // SAFETY: `event` is a fresh +1 CGEvent; we tag, post and release it exactly once.
    unsafe {
        CGEventSetIntegerValueField(event, kCGEventSourceUserData, GLIDE_MARK);
        if let Some(f) = flags {
            CGEventSetFlags(event, f);
        }
        CGEventPost(kCGHIDEventTap, event);
        CFRelease(event as CFTypeRef);
    }
}

fn mouse(kind: u32, at: Point, button: u32, clicks: i64) {
    // SAFETY: plain event constructor; ownership passes to `post`.
    let e = unsafe { CGEventCreateMouseEvent(ptr::null_mut(), kind, CGPoint { x: at.x, y: at.y }, button) };
    if clicks > 0 && !e.is_null() {
        // SAFETY: `e` is a live event.
        unsafe { CGEventSetIntegerValueField(e, kCGMouseEventClickState, clicks) };
    }
    post(e, None);
}

pub fn pointer() -> Point {
    // SAFETY: an empty event reports the current pointer location; released right after.
    unsafe {
        let e = CGEventCreate(ptr::null_mut());
        if e.is_null() {
            return Point::default();
        }
        let p = CGEventGetLocation(e);
        CFRelease(e as CFTypeRef);
        Point { x: p.x, y: p.y }
    }
}

/// Glide the pointer to `to` in a few steps: visible to the user, and apps that track hover
/// see a real path.
pub fn move_to(to: Point) {
    let from = pointer();
    let dist = ((to.x - from.x).powi(2) + (to.y - from.y).powi(2)).sqrt();
    let steps = (dist / 60.0).clamp(1.0, 10.0) as usize;
    for i in 1..=steps {
        let t = i as f64 / steps as f64;
        let ease = 1.0 - (1.0 - t).powi(3);
        mouse(kCGEventMouseMoved, Point { x: from.x + (to.x - from.x) * ease, y: from.y + (to.y - from.y) * ease }, kCGMouseButtonLeft, 0);
        sleep(Duration::from_millis(6));
    }
}

pub fn click(at: Point, button: Button, count: u8) {
    move_to(at);
    let (down, up, b) = match button {
        Button::Left => (kCGEventLeftMouseDown, kCGEventLeftMouseUp, kCGMouseButtonLeft),
        Button::Right => (kCGEventRightMouseDown, kCGEventRightMouseUp, kCGMouseButtonRight),
    };
    let count = i64::from(count.max(1));
    for n in 1..=count {
        mouse(down, at, b, n);
        sleep(Duration::from_millis(12));
        mouse(up, at, b, n);
        // The gap inside a double click; after the last up the window server already has the
        // events in order, so the next action doesn't need to wait on this one.
        if n < count {
            sleep(Duration::from_millis(30));
        }
    }
}

pub fn drag(from: Point, to: Point) {
    move_to(from);
    mouse(kCGEventLeftMouseDown, from, kCGMouseButtonLeft, 1);
    for i in 1..=12 {
        let t = f64::from(i) / 12.0;
        mouse(kCGEventLeftMouseDragged, Point { x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t }, kCGMouseButtonLeft, 0);
        sleep(Duration::from_millis(12));
    }
    mouse(kCGEventLeftMouseUp, to, kCGMouseButtonLeft, 1);
}

/// Scroll by pixels; positive `dy` moves the content down the page (like scrolling down).
pub fn scroll(dx: f64, dy: f64) {
    let steps = ((dx.abs().max(dy.abs())) / 80.0).ceil().clamp(1.0, 30.0) as i32;
    let (sx, sy) = (-(dx / f64::from(steps)) as i32, -(dy / f64::from(steps)) as i32);
    for _ in 0..steps {
        // SAFETY: plain event constructor; ownership passes to `post`.
        post(unsafe { CGEventCreateScrollWheelEvent2(ptr::null_mut(), kCGScrollEventUnitPixel, 2, sy, sx, 0) }, None);
        sleep(Duration::from_millis(8));
    }
}

fn flags(m: Modifiers) -> u64 {
    [(m.cmd, kCGEventFlagMaskCommand), (m.shift, kCGEventFlagMaskShift), (m.alt, kCGEventFlagMaskAlternate), (m.ctrl, kCGEventFlagMaskControl), (m.func, kCGEventFlagMaskSecondaryFn)]
        .into_iter()
        .filter(|(on, _)| *on)
        .fold(0, |acc, (_, f)| acc | f)
}

pub fn chord(c: Chord) {
    let f = flags(c.mods);
    for down in [true, false] {
        // SAFETY: plain event constructor; ownership passes to `post`.
        post(unsafe { CGEventCreateKeyboardEvent(ptr::null_mut(), c.key, down) }, Some(f));
        sleep(Duration::from_millis(8));
    }
}

const RETURN: Chord = Chord { key: 36, mods: Modifiers { cmd: false, shift: false, alt: false, ctrl: false, func: false } };

/// Type text as Unicode key events, independent of keyboard layout. Newlines press Return.
///
/// A text field takes a whole string from one event, so `into_field` sends up to 16 UTF-16
/// units per event (a slow field keeps up). Apps that read keys (Calculator, games) keep only
/// an event's first character ("4827*39=" came out as "4"), so otherwise each character goes
/// alone. A character is everything drawn as one (👩‍💻, 🇵🇹, é): its parts never split.
pub fn type_text(text: &str, into_field: bool) {
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            chord(RETURN);
        }
        let events = if into_field { utf16_chunks(line, 16) } else { utf16_chunks(line, 1) };
        for (n, units) in events.iter().enumerate() {
            for down in [true, false] {
                // SAFETY: fresh keyboard event; the UTF-16 slice outlives the call.
                unsafe {
                    let e = CGEventCreateKeyboardEvent(ptr::null_mut(), 0, down);
                    if !e.is_null() {
                        CGEventKeyboardSetUnicodeString(e, units.len(), units.as_ptr());
                    }
                    post(e, Some(0));
                }
            }
            // A breath so a slow app's queue keeps up: after each chunk, or every few keys.
            if into_field || n % 8 == 7 {
                sleep(Duration::from_millis(4));
            }
        }
    }
}

/// `text` as UTF-16 events of whole characters, at most `max` units each (a character longer
/// than that goes alone): half an emoji in one event and half in the next comes out as "�".
fn utf16_chunks(text: &str, max: usize) -> Vec<Vec<u16>> {
    let mut chunks: Vec<Vec<u16>> = vec![];
    for c in glide_core::text::pieces(text, 1) {
        let units: Vec<u16> = c.encode_utf16().collect();
        match chunks.last_mut() {
            Some(last) if last.len() + units.len() <= max => last.extend(units),
            _ => chunks.push(units),
        }
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_never_splits_a_character_between_events() {
        // 15 letters, then an emoji (2 units) that would straddle a 16-unit cut.
        let text = "abcdefghijklmno😀z";
        let chunks = utf16_chunks(text, 16);
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|c| c.len() <= 16));
        let back: String = chunks.iter().map(|c| String::from_utf16(c).expect("whole characters")).collect();
        assert_eq!(back, text);
    }

    #[test]
    fn keys_go_one_character_each() {
        let back: Vec<String> = utf16_chunks("4*👩\u{200D}💻e\u{301}", 1).iter().map(|c| String::from_utf16(c).unwrap()).collect();
        assert_eq!(back, ["4", "*", "👩\u{200D}💻", "e\u{301}"]);
    }
}
