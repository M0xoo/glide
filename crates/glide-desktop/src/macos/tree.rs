//! Walk an accessibility tree into a flat, addressable element list.
//!
//! One `AXUIElementCopyMultipleAttributeValues` per element keeps a walk to one IPC round
//! trip per node. Only what a user could see or use is kept: controls, links, labelled
//! text and images, clipped to the window.

use super::ax::{frame_of, Ax};
use super::cf::{self, Cf};
use crate::{Node, ObserveOptions};
use glide_core::Rect;

const ATTRS: [&str; 11] = [
    "AXRole", "AXSubrole", "AXTitle", "AXDescription", "AXValue", "AXPosition", "AXSize", "AXEnabled", "AXFocused",
    "AXChildren", "AXPlaceholderValue",
];
// Positions in ATTRS.
const ROLE: usize = 0;
const SUBROLE: usize = 1;
const TITLE: usize = 2;
const DESC: usize = 3;
const VALUE: usize = 4;
const POS: usize = 5;
const SIZE: usize = 6;
const ENABLED: usize = 7;
const FOCUSED: usize = 8;
const CHILDREN: usize = 9;
const PLACEHOLDER: usize = 10;

/// Upper bound on elements visited per walk, so a huge web page can't stall a step.
const MAX_VISITED: usize = 5000;
const MAX_DEPTH: usize = 64;

const EVERYWHERE: Rect = Rect::new(-1e6, -1e6, 2e6, 2e6);

/// `GLIDE_AX_DEBUG=1` prints every visited element (role, child count, frame) to stderr.
fn debug_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("GLIDE_AX_DEBUG").is_some())
}

fn debug_line(v: &[Option<Cf>], frame: Option<Rect>, depth: usize) {
    let role = v[ROLE].as_ref().and_then(Cf::to_string).unwrap_or_default();
    let kids = v[CHILDREN].as_ref().and_then(Cf::to_vec).map_or(0, |c| c.len());
    let f = frame.map(|f| format!("@{:.0},{:.0} {:.0}×{:.0}", f.x, f.y, f.w, f.h)).unwrap_or_default();
    eprintln!("{}{role} kids={kids} {f}", "  ".repeat(depth.min(30)));
}

pub struct Walk {
    pub nodes: Vec<Node>,
    pub elements: Vec<Ax>,
    pub truncated: bool,
}

pub struct Walker<'a> {
    opts: &'a ObserveOptions,
    clip: Rect,
    names: Cf,
    query: Option<String>,
    out: Walk,
    visited: usize,
}

impl<'a> Walker<'a> {
    /// `clip` limits the walk to what is visible; a text query searches everything instead,
    /// so the agent can read a long page without scrolling it.
    pub fn new(opts: &'a ObserveOptions, clip: Rect) -> Self {
        let keys: Vec<Cf> = ATTRS.iter().map(|a| cf::string(a)).collect();
        let names = cf::array(&keys.iter().collect::<Vec<_>>());
        let query = opts.query.as_ref().map(|q| q.to_lowercase()).filter(|q| !q.is_empty());
        let clip = if query.is_some() || opts.whole { EVERYWHERE } else { clip };
        Self { opts, clip, names, query, out: Walk { nodes: Vec::new(), elements: Vec::new(), truncated: false }, visited: 0 }
    }

    /// Walk `root` down to `max_depth` levels.
    pub fn walk(&mut self, root: &Ax, max_depth: usize) {
        let mut stack = vec![(root.clone(), 0usize)];
        while let Some((el, depth)) = stack.pop() {
            if self.visited >= MAX_VISITED || self.opts.until.is_some_and(|t| std::time::Instant::now() >= t) {
                self.out.truncated = true;
                return;
            }
            self.visited += 1;
            let v = el.attrs(&self.names, ATTRS.len());
            let frame = frame_of(v[POS].as_ref(), v[SIZE].as_ref());
            if debug_enabled() {
                debug_line(&v, frame, depth);
            }
            // A visible box that misses the window can't hold anything visible either.
            if frame.is_some_and(|f| !f.is_empty() && !f.intersects(&self.clip)) {
                continue;
            }
            self.consider(&el, &v, frame);
            if depth < max_depth.min(MAX_DEPTH) {
                let children: Vec<Ax> = v[CHILDREN].as_ref().and_then(Cf::to_vec).unwrap_or_default().into_iter().filter_map(Ax::from_cf).collect();
                // Reverse so the stack pops children in reading order.
                stack.extend(children.into_iter().rev().map(|c| (c, depth + 1)));
            }
        }
    }

    fn consider(&mut self, el: &Ax, v: &[Option<Cf>], frame: Option<Rect>) {
        let text = |i: usize| v[i].as_ref().and_then(Cf::to_string).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let role = text(ROLE).unwrap_or_default();
        let subrole = text(SUBROLE).unwrap_or_default();
        let value = text(VALUE).or_else(|| v[VALUE].as_ref().and_then(Cf::to_f64).map(|n| format!("{n}")));
        let label = [text(TITLE), text(DESC), text(PLACEHOLDER)].into_iter().flatten().next().unwrap_or_default();
        let Some(shown) = display_role(&role, &subrole, &label, value.as_deref(), self.opts.include_text) else { return };
        let Some(frame) = frame.filter(|f| !f.is_empty()) else { return };
        let (label, value) = if shown == "Text" { (value.unwrap_or(label), None) } else { (label, value) };
        if let Some(q) = &self.query {
            let hit = label.to_lowercase().contains(q) || value.as_deref().is_some_and(|v| v.to_lowercase().contains(q));
            if !hit {
                return;
            }
        }
        if self.out.nodes.len() >= self.opts.max_nodes {
            self.out.truncated = true;
            return;
        }
        let flag = |i: usize, default: bool| v[i].as_ref().and_then(Cf::to_bool).unwrap_or(default);
        self.out.elements.push(el.clone());
        self.out.nodes.push(Node {
            id: self.out.nodes.len() as u32 + 1,
            role: shown.to_string(),
            label,
            value,
            frame,
            enabled: flag(ENABLED, true),
            focused: flag(FOCUSED, false),
        });
    }

    /// Continue with the same element list but a new visibility clip (menus use the whole
    /// screen, the window uses its own frame).
    pub fn reclip(mut self, clip: Rect) -> Self {
        self.clip = if self.query.is_some() || self.opts.whole { EVERYWHERE } else { clip };
        self
    }

    pub fn finish(self) -> Walk {
        self.out
    }
}

/// Which elements are worth showing the model, and under what name. Pure; tested.
pub fn display_role(role: &str, subrole: &str, label: &str, value: Option<&str>, include_text: bool) -> Option<&'static str> {
    let has_text = !label.is_empty() || value.is_some_and(|v| !v.is_empty());
    Some(match role {
        "AXButton" if subrole == "AXCloseButton" => "CloseButton",
        "AXButton" => "Button",
        "AXMenuButton" | "AXPopUpButton" => "PopUp",
        "AXCheckBox" if subrole == "AXSwitch" => "Switch",
        "AXCheckBox" => "CheckBox",
        "AXRadioButton" => if subrole == "AXTabButton" { "Tab" } else { "Radio" },
        "AXTextField" if subrole == "AXSearchField" => "SearchField",
        "AXTextField" if subrole == "AXSecureTextField" => "SecureField",
        "AXTextField" => "TextField",
        "AXTextArea" => "TextArea",
        "AXComboBox" => "ComboBox",
        "AXLink" => "Link",
        "AXMenuItem" if has_text => "MenuItem",
        "AXMenuBarItem" if has_text => "Menu",
        "AXSlider" => "Slider",
        "AXIncrementor" | "AXStepper" => "Stepper",
        "AXDisclosureTriangle" => "Disclosure",
        "AXCell" | "AXRow" if !label.is_empty() => "Row",
        "AXHeading" if has_text => "Heading",
        "AXImage" if !label.is_empty() => "Image",
        "AXStaticText" if include_text && has_text => "Text",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::display_role;

    #[test]
    fn controls_kept_noise_dropped() {
        assert_eq!(display_role("AXButton", "", "", None, false), Some("Button"));
        assert_eq!(display_role("AXTextField", "AXSearchField", "Search", None, false), Some("SearchField"));
        assert_eq!(display_role("AXGroup", "", "Sidebar", None, true), None);
        assert_eq!(display_role("AXImage", "", "", None, true), None);
        assert_eq!(display_role("AXStaticText", "", "", Some("Total $42"), true), Some("Text"));
        assert_eq!(display_role("AXStaticText", "", "", Some("Total $42"), false), None);
    }
}
