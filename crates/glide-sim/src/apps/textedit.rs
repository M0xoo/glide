//! A plain text editor: one document, a text area with the keyboard focus.

use crate::app::{chord, App, Menu, Widget};
use crate::files::Files;
use glide_core::Rect;

#[derive(Default)]
pub struct TextEdit {
    text: String,
    /// ⌘A: the next typing replaces everything.
    all_selected: bool,
    saved_as: Option<String>,
}

impl TextEdit {
    fn area(&self) -> Rect {
        let w = super::WINDOW;
        Rect::new(w.x + 10.0, w.y + 40.0, w.w - 20.0, w.h - 50.0)
    }
}

impl App for TextEdit {
    fn name(&self) -> &str {
        "TextEdit"
    }
    fn title(&self) -> String {
        self.saved_as.clone().unwrap_or_else(|| "Untitled".into())
    }
    fn frame(&self) -> Rect {
        super::WINDOW
    }
    fn widgets(&self) -> Vec<Widget> {
        vec![Widget::new("TextArea", "", self.area()).value(self.text.clone()).focused(true)]
    }
    fn menus(&self) -> Vec<Menu> {
        vec![("File", vec![("New", "cmd+n"), ("Save…", "cmd+s")]), ("Edit", vec![("Select All", "cmd+a"), ("Undo", "cmd+z")])]
    }
    fn press(&mut self, _: usize, _: &mut Files) -> Result<(), String> {
        self.all_selected = false;
        Ok(())
    }
    fn key(&mut self, combo: &str, files: &mut Files) -> bool {
        match chord(combo).as_str() {
            "cmd+a" => self.all_selected = true,
            "cmd+n" => *self = Self::default(),
            "cmd+s" => {
                let path = format!("{}/Documents/{}.txt", crate::files::HOME, self.title());
                files.add_file(&path);
                self.saved_as = Some(self.title());
            }
            "return" => self.type_text("\n", files),
            "delete" => {
                if std::mem::take(&mut self.all_selected) {
                    self.text.clear();
                } else {
                    self.text.pop();
                }
            }
            "left" | "right" | "up" | "down" | "escape" | "tab" => {}
            _ => return false,
        }
        true
    }
    fn type_text(&mut self, text: &str, _: &mut Files) {
        if std::mem::take(&mut self.all_selected) {
            self.text.clear();
        }
        self.text.push_str(text);
    }
    fn set_value(&mut self, index: usize, text: &str) -> Result<(), String> {
        if index != 0 {
            return Err("not a field".into());
        }
        self.text = text.to_string();
        Ok(())
    }
    fn state(&self) -> String {
        self.text.clone()
    }
}
