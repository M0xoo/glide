//! Window geometry from the window server: works for any window, ours included, without
//! Screen Recording (bounds aren't protected; titles and pixels are).

use super::cf::{self, Cf};
use super::ffi::*;
use glide_core::Rect;

/// `kCGWindowListOptionIncludingWindow`: just the window named.
const INCLUDING_WINDOW: u32 = 1 << 3;

/// The frame of window `number` in global points (top-left of the main display, y down).
pub fn window_frame(number: u32) -> Option<Rect> {
    // SAFETY: Copy call returns a +1 array (owned by `list`); the dictionary and bounds are
    // borrowed from it and read while it lives.
    unsafe {
        let list = Cf::owned(CGWindowListCopyWindowInfo(INCLUDING_WINDOW, number))?;
        let info = list.to_vec()?.into_iter().next()?;
        let key = cf::string("kCGWindowBounds");
        let bounds = CFDictionaryGetValue(info.as_ptr(), key.as_ptr());
        if bounds.is_null() {
            return None;
        }
        let mut r = CGRect::default();
        CGRectMakeWithDictionaryRepresentation(bounds, &mut r).then(|| Rect::new(r.origin.x, r.origin.y, r.size.width, r.size.height))
    }
}

/// Is the primary mouse button held down right now?
pub fn primary_button_down() -> bool {
    // SAFETY: plain state query; 0 = combined session state, 0 = left button.
    unsafe { CGEventSourceButtonState(0, 0) }
}

