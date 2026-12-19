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


/// `kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements`.
const ON_SCREEN: u32 = 1 | 1 << 4;

/// The app owning the frontmost ordinary window that isn't `besides`'s: the app the user was in
/// before turning to Glide. Window order from the window server, front to back.
pub fn front_app_besides(besides: i32) -> Option<i32> {
    // SAFETY: Copy call returns a +1 array (owned by `list`); dictionary values are borrowed from
    // it and read while it lives.
    unsafe {
        let list = Cf::owned(CGWindowListCopyWindowInfo(ON_SCREEN, 0))?;
        let (layer_key, pid_key, alpha_key, bounds_key) =
            (cf::string("kCGWindowLayer"), cf::string("kCGWindowOwnerPID"), cf::string("kCGWindowAlpha"), cf::string("kCGWindowBounds"));
        list.to_vec()?.into_iter().find_map(|info| {
            let number = |key: &Cf| Cf::retained(CFDictionaryGetValue(info.as_ptr(), key.as_ptr())).and_then(|n| n.to_f64());
            let (layer, pid) = (number(&layer_key)?, number(&pid_key)? as i32);
            // A background helper's invisible or tiny window isn't one the user works in.
            let seen = number(&alpha_key).is_none_or(|a| a > 0.0);
            let bounds = CFDictionaryGetValue(info.as_ptr(), bounds_key.as_ptr());
            let mut r = CGRect::default();
            let big = !bounds.is_null() && CGRectMakeWithDictionaryRepresentation(bounds, &mut r) && r.size.width >= 100.0 && r.size.height >= 50.0;
            (layer == 0.0 && pid != besides && seen && big).then_some(pid)
        })
    }
}
