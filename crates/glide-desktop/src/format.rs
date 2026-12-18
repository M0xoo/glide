//! Observation → compact text for the model. Small output is fast output: one line per
//! element, ids first, coordinates rounded.

use crate::action::ellipsize;
use crate::{Node, Observation};
use glide_core::Rect;
use std::fmt::Write;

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
