//! What a simulated app is: a window of widgets that answers clicks, keys and typing.

use crate::files::Files;
use glide_core::Rect;

/// One thing on screen, as the accessibility tree would show it.
#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    /// Accessibility role without the `AX` prefix: `Button`, `TextArea`, `StaticText`, …
    pub role: &'static str,
    pub label: String,
    pub value: Option<String>,
    pub frame: Rect,
    pub focused: bool,
}

impl Widget {
    pub fn new(role: &'static str, label: impl Into<String>, frame: Rect) -> Self {
        Self { role, label: label.into(), value: None, frame, focused: false }
    }

    pub fn value(mut self, v: impl Into<String>) -> Self {
        self.value = Some(v.into());
        self
    }

    pub fn focused(mut self, f: bool) -> Self {
        self.focused = f;
        self
    }
}

/// A menu in the menu bar: its title and items, each the label and the key chord it runs.
pub type Menu = (&'static str, Vec<(&'static str, &'static str)>);

/// A simulated app. Widgets are in screen points; `press` and `set_value` take an index into
/// `widgets()` as it is now.
pub trait App: Send {
    fn name(&self) -> &str;
    fn title(&self) -> String;
    fn frame(&self) -> Rect;
    fn widgets(&self) -> Vec<Widget>;
    /// Its menus after the app menu (File, Edit, …). Choosing an item presses its chord.
    fn menus(&self) -> Vec<Menu> {
        vec![]
    }
    /// The widget was clicked or pressed.
    fn press(&mut self, index: usize, files: &mut Files) -> Result<(), String>;
    /// A key or chord (`cmd+a`, `return`, `left`). Whether the app took it.
    fn key(&mut self, combo: &str, files: &mut Files) -> bool;
    /// Text typed with the keyboard focus in the app.
    fn type_text(&mut self, text: &str, files: &mut Files);
    /// Accessibility set-value on a field.
    fn set_value(&mut self, index: usize, text: &str) -> Result<(), String> {
        let _ = (index, text);
        Err("not a field".into())
    }
    /// Text the user would see that a test checks (a document's text, a display).
    fn state(&self) -> String {
        String::new()
    }
}

/// A key chord, normalised: lower case, modifiers sorted and named one way (`cmd+shift+g`).
pub fn chord(combo: &str) -> String {
    let mut mods = vec![];
    let mut key = String::new();
    for part in combo.to_lowercase().split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part {
            "cmd" | "command" | "meta" | "super" | "⌘" => mods.push("cmd"),
            "shift" | "⇧" => mods.push("shift"),
            "alt" | "option" | "opt" | "⌥" => mods.push("alt"),
            "ctrl" | "control" | "⌃" => mods.push("ctrl"),
            k => {
                key = match k {
                    "enter" | "⏎" => "return".into(),
                    "esc" => "escape".into(),
                    "arrowleft" => "left".into(),
                    "arrowright" => "right".into(),
                    "arrowup" => "up".into(),
                    "arrowdown" => "down".into(),
                    "backspace" | "back_space" => "delete".into(),
                    other => other.into(),
                }
            }
        }
    }
    mods.sort_by_key(|m| ["cmd", "ctrl", "alt", "shift"].iter().position(|x| x == m));
    mods.dedup();
    mods.into_iter().map(String::from).chain(std::iter::once(key)).collect::<Vec<_>>().join("+")
}

#[cfg(test)]
mod tests {
    use super::chord;

    #[test]
    fn chords_are_named_one_way() {
        assert_eq!(chord("Shift+Cmd+G"), "cmd+shift+g");
        assert_eq!(chord("command+backspace"), "cmd+delete");
        assert_eq!(chord("Enter"), "return");
        assert_eq!(chord("ArrowLeft"), "left");
    }
}
