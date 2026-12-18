use crate::ElementId;
use glide_core::Point;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Element(ElementId),
    Point(Point),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Button {
    #[default]
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Real pointer click (visible, works everywhere the user could click).
    Click { target: Target, button: Button, count: u8 },
    /// Accessibility press: no pointer, works for off-screen controls.
    Press { id: ElementId },
    Type { text: String },
    /// A key or chord such as `cmd+l`, `return`, `shift+tab`.
    Key { combo: String },
    Scroll { at: Option<Target>, dx: f64, dy: f64 },
    SetValue { id: ElementId, text: String },
    Focus { id: ElementId },
    Drag { from: Target, to: Target },
    MovePointer { to: Target },
    OpenUrl { url: String },
    OpenApp { name: String },
    Wait { ms: u64 },
}

impl Action {
    /// Changes something on screen (so the interjection gate applies).
    pub fn is_mutating(&self) -> bool {
        !matches!(self, Self::Wait { .. } | Self::MovePointer { .. })
    }

    /// Where the action lands, to show it before it happens.
    pub fn target(&self) -> Option<Target> {
        match self {
            Self::Click { target, .. } => Some(*target),
            Self::Press { id } | Self::SetValue { id, .. } | Self::Focus { id } => Some(Target::Element(*id)),
            Self::Scroll { at, .. } => *at,
            Self::Drag { from, .. } => Some(*from),
            Self::MovePointer { to } => Some(*to),
            _ => None,
        }
    }

    /// Short human description for the activity feed.
    pub fn describe(&self) -> String {
        fn t(target: &Target) -> String {
            match target {
                Target::Element(id) => format!("[{id}]"),
                Target::Point(p) => format!("({:.0}, {:.0})", p.x, p.y),
            }
        }
        match self {
            Self::Click { target, button, count } => {
                let kind = match (button, count) {
                    (Button::Right, _) => "Right-click",
                    (_, 2) => "Double-click",
                    _ => "Click",
                };
                format!("{kind} {}", t(target))
            }
            Self::Press { id } => format!("Press [{id}]"),
            Self::Type { text } => format!("Type “{}”", ellipsize(text, 40)),
            Self::Key { combo } => format!("Key {combo}"),
            Self::Scroll { dy, dx, .. } => format!("Scroll {}", if dy.abs() >= dx.abs() { if *dy > 0.0 { "down" } else { "up" } } else { "sideways" }),
            Self::SetValue { id, text } => format!("Set [{id}] to “{}”", ellipsize(text, 40)),
            Self::Focus { id } => format!("Focus [{id}]"),
            Self::Drag { from, to } => format!("Drag {} → {}", t(from), t(to)),
            Self::MovePointer { to } => format!("Point at {}", t(to)),
            Self::OpenUrl { url } => format!("Open {}", ellipsize(url, 60)),
            Self::OpenApp { name } => format!("Open {name}"),
            Self::Wait { ms } => format!("Wait {ms} ms"),
        }
    }
}

pub fn ellipsize(s: &str, max: usize) -> String {
    let s = s.replace('\n', " ⏎ ");
    if s.chars().count() <= max {
        s
    } else {
        format!("{}…", s.chars().take(max.saturating_sub(1)).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_are_short_and_readable() {
        assert_eq!(Action::Click { target: Target::Element(4), button: Button::Left, count: 2 }.describe(), "Double-click [4]");
        assert_eq!(Action::Type { text: "a".repeat(50) }.describe().chars().count(), "Type “”".chars().count() + 40);
        assert_eq!(Action::Scroll { at: None, dx: 0.0, dy: -300.0 }.describe(), "Scroll up");
    }

    #[test]
    fn waiting_and_pointing_dont_count_as_changes() {
        assert!(!Action::Wait { ms: 5 }.is_mutating());
        assert!(Action::Key { combo: "return".into() }.is_mutating());
    }
}
