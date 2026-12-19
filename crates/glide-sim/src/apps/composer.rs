//! A social post composer, as on X: the draft, the card previewing a link in it (with its own
//! "Remove" button, which takes the card away and keeps the link), and Post.

use crate::app::{chord, App, Widget};
use crate::files::Files;
use glide_core::Rect;

pub struct Composer {
    text: String,
    all_selected: bool,
    /// The card was removed: it stays away (the link stays in the text).
    dismissed: bool,
    posted: bool,
}

impl Composer {
    /// A draft with a link in it, its preview showing.
    pub fn with_draft(text: &str) -> Self {
        Self { text: text.into(), all_selected: false, dismissed: false, posted: false }
    }

    fn link(&self) -> Option<&str> {
        self.text.split_whitespace().find(|w| w.contains("://"))
    }

    /// A link in the draft shows a card previewing it, unless it was removed.
    fn preview(&self) -> bool {
        self.link().is_some() && !self.dismissed
    }
}

const FRAME: Rect = super::WINDOW;

impl App for Composer {
    fn name(&self) -> &str {
        "Composer"
    }
    fn title(&self) -> String {
        "New post".into()
    }
    fn frame(&self) -> Rect {
        FRAME
    }
    fn widgets(&self) -> Vec<Widget> {
        let mut w = vec![Widget::new("TextArea", "Post text", Rect::new(FRAME.x + 20.0, FRAME.y + 40.0, FRAME.w - 40.0, 120.0)).value(self.text.clone()).focused(true)];
        if self.preview() {
            let site = self.link().and_then(|l| l.split("://").nth(1)).and_then(|l| l.split('/').next()).unwrap_or("").to_string();
            w.push(Widget::new("Image", format!("{site} card"), Rect::new(FRAME.x + 20.0, FRAME.y + 180.0, 500.0, 220.0)));
            w.push(Widget::new("Button", "Remove", Rect::new(FRAME.x + 490.0, FRAME.y + 186.0, 24.0, 24.0)));
        }
        w.push(Widget::new("Button", "Post", Rect::new(FRAME.x + FRAME.w - 120.0, FRAME.y + FRAME.h - 60.0, 90.0, 36.0)));
        w
    }
    fn press(&mut self, index: usize, _: &mut Files) -> Result<(), String> {
        let label = self.widgets().get(index).map(|w| w.label.clone()).unwrap_or_default();
        match label.as_str() {
            "Remove" => self.dismissed = true,
            "Post" => self.posted = true,
            _ => self.all_selected = false,
        }
        Ok(())
    }
    fn key(&mut self, combo: &str, files: &mut Files) -> bool {
        match chord(combo).as_str() {
            "cmd+a" => self.all_selected = true,
            "return" => self.type_text("\n", files),
            "delete" => {
                if std::mem::take(&mut self.all_selected) {
                    self.text.clear();
                } else {
                    self.text.pop();
                }
            }
            "left" | "right" | "up" | "down" | "escape" | "tab" | "cmd+down" | "cmd+up" => {}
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
    /// The draft, then whether its link preview shows and whether it was posted.
    fn state(&self) -> String {
        format!("{}\n[preview: {}] [posted: {}]", self.text, self.preview(), self.posted)
    }
}
