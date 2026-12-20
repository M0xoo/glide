//! Observation → compact text for the model. Small output is fast output: one line per
//! element, ids first, coordinates rounded.

use crate::action::ellipsize;
use crate::{Node, Observation};
use glide_core::{Pick, Rect};
use std::fmt::Write;

/// What the user may name on screen: element labels short enough to be said ("Reply All",
/// "Pull requests", "README.md"), each once, plus the window's title.
pub fn names_on_screen(o: &Observation) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let candidates = o.nodes.iter().map(|n| n.label.as_str()).chain(o.window.as_deref());
    for name in candidates {
        let name = name.trim();
        let words = name.split_whitespace().count();
        let fits = (3..=40).contains(&name.chars().count()) && (1..=5).contains(&words) && name.chars().any(char::is_alphabetic);
        if fits && !out.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
    }
    out
}

pub fn observation(o: &Observation) -> String {
    let mut s = String::with_capacity(64 * o.nodes.len() + 128);
    let _ = write!(s, "App: {}", o.app);
    if let Some(w) = &o.window {
        let _ = write!(s, " — window “{}”", ellipsize(w, 80));
    }
    if let Some(f) = &o.window_frame {
        let _ = write!(s, " {}", rect(f));
    }
    let _ = writeln!(s, "\nScreen {}", rect(&o.screen));
    if let Some(n) = o.nodes.iter().find(|n| n.focused) {
        let _ = writeln!(s, "Focused: [{}]", n.id);
    }
    for n in &o.nodes {
        node(&mut s, n);
    }
    if o.nodes.is_empty() {
        s.push_str("(no accessible elements: take a screenshot)\n");
    }
    if o.truncated {
        s.push_str("(more elements not shown: pass `query` to filter, or scroll)\n");
    }
    s
}

/// Everything written in the window, uncut, for a model that only reads it (no ids or
/// places): a document's whole text, a table's cells. At most `max` characters.
pub fn full_text(o: &Observation, max: usize) -> String {
    let mut s = format!("App: {}", o.app);
    if let Some(w) = &o.window {
        let _ = write!(s, " — window “{w}”");
    }
    s.push('\n');
    for n in &o.nodes {
        let value = n.value.as_deref().map(str::trim).filter(|v| !v.is_empty() && *v != n.label.trim());
        match (n.label.trim(), value) {
            ("", None) => {}
            ("", Some(v)) => { let _ = writeln!(s, "{}: {v}", n.role); }
            (l, None) => { let _ = writeln!(s, "{}: {l}", n.role); }
            (l, Some(v)) => { let _ = writeln!(s, "{} “{l}”: {v}", n.role); }
        }
    }
    let long = s.chars().count() > max;
    if long {
        s = s.chars().take(max).collect();
    }
    if long || o.truncated {
        s.push_str("\n(cut here: the window holds more)");
    }
    s
}

/// The elements the user picked, by id: in an area, every one whose middle is in it (the first
/// `MAX_PICKED`); on a spot, the smallest that holds it. `None` when there are none.
pub fn picked(o: &Observation, pick: &Pick) -> Option<String> {
    let inside = o.nodes.iter().filter(|n| pick.holds(&n.frame));
    let ids: Vec<String> = match pick {
        Pick::Area(_) => inside.take(MAX_PICKED).map(|n| format!("[{}]", n.id)).collect(),
        Pick::Point(_) => inside.min_by(|a, b| (a.frame.w * a.frame.h).total_cmp(&(b.frame.w * b.frame.h))).map(|n| format!("[{}]", n.id)).into_iter().collect(),
    };
    if ids.is_empty() {
        return None;
    }
    let more = matches!(pick, Pick::Area(_)) && o.nodes.iter().filter(|n| pick.holds(&n.frame)).count() > MAX_PICKED;
    Some(format!("Picked elements: {}{}", ids.join(" "), if more { " …" } else { "" }))
}

const MAX_PICKED: usize = 40;

fn node(s: &mut String, n: &Node) {
    let _ = write!(s, "[{}] {}", n.id, n.role);
    if !n.label.is_empty() {
        let _ = write!(s, " “{}”", ellipsize(&n.label, 80));
    }
    if let Some(v) = n.value.as_deref().filter(|v| !v.is_empty() && *v != n.label) {
        let _ = write!(s, " = “{}”", ellipsize(v, 60));
    }
    if !n.enabled {
        s.push_str(" (disabled)");
    }
    let _ = writeln!(s, " {}", rect(&n.frame));
}

fn rect(r: &Rect) -> String {
    format!("@{:.0},{:.0} {:.0}×{:.0}", r.x, r.y, r.w, r.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(id: u32, role: &str, label: &str, value: Option<&str>) -> Node {
        Node { id, role: role.into(), label: label.into(), value: value.map(Into::into), frame: Rect::new(10.4, 20.6, 30.0, 40.0), enabled: true, focused: id == 2 }
    }

    #[test]
    fn a_pick_names_its_elements_by_id() {
        let at = |id: u32, x: f64, y: f64, w: f64, h: f64| Node { frame: Rect::new(x, y, w, h), ..n(id, "Button", "b", None) };
        let o = Observation { nodes: vec![at(1, 0.0, 0.0, 800.0, 600.0), at(2, 100.0, 100.0, 40.0, 20.0), at(3, 160.0, 100.0, 40.0, 20.0), at(4, 500.0, 500.0, 40.0, 20.0)], ..Default::default() };
        let area = Pick::Area(Rect::new(90.0, 90.0, 120.0, 40.0));
        assert_eq!(picked(&o, &area).as_deref(), Some("Picked elements: [2] [3]"));
        let spot = Pick::Point(glide_core::Point { x: 170.0, y: 110.0 });
        assert_eq!(picked(&o, &spot).as_deref(), Some("Picked elements: [3]"), "the smallest under it, not the window");
        assert_eq!(picked(&o, &Pick::Area(Rect::new(1000.0, 1000.0, 5.0, 5.0))), None);
    }

    #[test]
    fn full_text_keeps_a_long_document_whole() {
        let long = "word ".repeat(400);
        let o = Observation { app: "TextEdit".into(), window: Some("Plan".into()), nodes: vec![n(1, "Button", "Save", None), n(2, "TextArea", "", Some(&long)), n(3, "Group", "", None)], ..Default::default() };
        let t = full_text(&o, 10_000);
        assert!(t.starts_with("App: TextEdit — window “Plan”\nButton: Save\nTextArea: word word"), "{t}");
        assert!(t.contains(long.trim()) && !t.contains("Group"));
        let cut = full_text(&o, 100);
        assert!(cut.ends_with("(cut here: the window holds more)") && cut.chars().count() < 140);
    }

    #[test]
    fn one_line_per_element_with_ids_and_rounded_frames() {
        let o = Observation {
            app: "Safari".into(),
            window: Some("Stripe".into()),
            screen: Rect::new(0.0, 0.0, 1512.0, 982.0),
            nodes: vec![n(1, "Button", "Back", None), n(2, "TextField", "Search", Some("hello")), n(3, "StaticText", "Same", Some("Same"))],
            ..Default::default()
        };
        let text = observation(&o);
        assert!(text.starts_with("App: Safari — window “Stripe”\nScreen @0,0 1512×982\nFocused: [2]\n"));
        assert!(text.contains("[1] Button “Back” @10,21 30×40\n"));
        assert!(text.contains("[2] TextField “Search” = “hello” @10,21 30×40\n"));
        assert!(text.contains("[3] StaticText “Same” @10,21"), "value equal to label is not repeated");
    }

    #[test]
    fn empty_tree_points_to_screenshots() {
        assert!(observation(&Observation::default()).contains("take a screenshot"));
    }
}
