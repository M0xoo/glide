//! A browser on a plain web page: it's at the address it was sent to, and says so.

use crate::app::{chord, App, Widget};
use crate::files::Files;
use glide_core::Rect;

pub struct Page {
    /// Every address it was sent to, the one it shows last.
    pub been: Vec<String>,
    typing: Option<String>,
}

impl Page {
    pub fn at(url: &str) -> Self {
        Self { been: vec![bare(url)], typing: None }
    }

    fn here(&self) -> &str {
        self.been.last().map_or("", String::as_str)
    }
}

fn bare(url: &str) -> String {
    url.trim().trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.").trim_end_matches('/').to_string()
}

impl App for Page {
    fn name(&self) -> &str {
        "Google Chrome"
    }
    fn title(&self) -> String {
        self.here().into()
    }
    fn frame(&self) -> Rect {
        super::WINDOW
    }
    fn widgets(&self) -> Vec<Widget> {
        let w = super::WINDOW;
        vec![
            Widget::new("TextField", "Address and search bar", Rect::new(w.x + 80.0, w.y + 40.0, w.w - 100.0, 26.0)).value(self.typing.clone().unwrap_or_else(|| self.here().into())),
            Widget::new("Heading", format!("Welcome to {}", self.here()), Rect::new(w.x + 40.0, w.y + 120.0, 500.0, 40.0)),
        ]
    }
    fn press(&mut self, index: usize, _: &mut Files) -> Result<(), String> {
        if index == 0 {
            self.typing = Some(String::new());
        }
        Ok(())
    }
    fn key(&mut self, combo: &str, _: &mut Files) -> bool {
        match chord(combo).as_str() {
            "cmd+l" | "cmd+t" => self.typing = Some(String::new()),
            "return" => match self.typing.take().filter(|t| !t.trim().is_empty()) {
                Some(t) => self.been.push(bare(&t)),
                None => return false,
            },
            _ => return false,
        }
        true
    }
    fn type_text(&mut self, text: &str, _: &mut Files) {
        if let Some(t) = &mut self.typing {
            t.push_str(text);
        }
    }
    fn state(&self) -> String {
        self.been.join(" ")
    }
}
