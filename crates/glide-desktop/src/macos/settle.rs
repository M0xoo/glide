//! A cheap summary of what's in front, to tell when an action's effect has landed.

use super::ax::Ax;
use super::cf;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Changes when the front app changes, a window or sheet opens or closes, a window moves or
/// is retitled, its content is rebuilt, focus moves, or the focused field's text changes. In a
/// web page also when something is added or removed around the focused element (a link card
/// under a post being written, a list filling in) or the page loads. A few dozen accessibility
/// requests, no tree walk (a few ms).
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
        around_focus(&f, &mut h);
    }
    h.finish()
}

/// How many ancestors of the focused element to look at. A page's content sits 5 to 15 levels
/// under its web area; the nearest ones are where a step's effect shows (a card under the
/// field, a reply under the post).
const FOCUS_DEPTH: usize = 12;

/// The window-level summary can't see inside a web page: a click or typing that changes the
/// page keeps the window's title and children. So the children count of each ancestor of the
/// focused element, up to the page's web area, and the page's load state (`AXLoaded`,
/// `AXLoadingProgress`: Chromium, WebKit and Firefox report both) and address.
fn around_focus(focused: &Ax, h: &mut DefaultHasher) {
    let keys = [cf::string("AXRole"), cf::string("AXParent")];
    let names = cf::array(&keys.iter().collect::<Vec<_>>());
    let mut at = focused.clone();
    for _ in 0..FOCUS_DEPTH {
        at.count("AXChildren").hash(h);
        // Role and parent in one round trip: this runs every poll.
        let mut v = at.attrs(&names, 2).into_iter();
        let (role, parent) = (v.next().flatten(), v.next().flatten());
        if role.and_then(|r| r.to_string()).as_deref() == Some("AXWebArea") {
            at.attr("AXLoaded").and_then(|v| v.to_bool()).hash(h);
            at.attr("AXLoadingProgress").and_then(|v| v.to_f64()).map(|p| (p * 10.0) as i64).hash(h);
            at.attr("AXURL").map(|u| u.hash_code()).hash(h);
            return;
        }
        match parent.and_then(Ax::from_cf) {
            Some(p) => at = p,
            None => return,
        }
    }
}
