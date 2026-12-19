//! A cheap summary of what's in front, to tell when an action's effect has landed.

use super::ax::Ax;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Changes when the front app changes, a window or sheet opens or closes, a window moves or
/// is retitled, its content is rebuilt, focus moves, or the focused field's text changes. A
/// few accessibility requests, no tree walk (a few ms).
pub fn fingerprint() -> u64 {
    let mut h = DefaultHasher::new();
    let Some(pid) = Ax::system_wide().element("AXFocusedApplication").and_then(|a| a.pid()) else { return 0 };
    pid.hash(&mut h);
    let app = Ax::application(pid);
    app.elements("AXWindows").len().hash(&mut h);
    if let Some(w) = app.element("AXFocusedWindow") {
        w.string("AXTitle").hash(&mut h);
        w.elements("AXChildren").len().hash(&mut h);
        w.elements("AXSheets").len().hash(&mut h);
        w.frame().map(|r| [r.x, r.y, r.w, r.h].map(|v| v as i64)).hash(&mut h);
    }
    if let Some(f) = app.element("AXFocusedUIElement") {
        f.string("AXRole").hash(&mut h);
        f.string("AXTitle").hash(&mut h);
        // The text's length, not the text: a long document's value is megabytes to copy.
        match f.attr("AXNumberOfCharacters").and_then(|n| n.to_f64()) {
            Some(n) => (n as i64).hash(&mut h),
            None => f.attr("AXValue").and_then(|v| v.to_string()).map(|s| s.len()).hash(&mut h),
        }
    }
    h.finish()
}
