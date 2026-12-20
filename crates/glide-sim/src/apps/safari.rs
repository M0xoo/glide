//! Safari on its start page: there to be opened (every Mac has it).

use crate::app::{App, Widget};
use crate::files::Files;
use glide_core::Rect;

#[derive(Default)]
pub struct Safari {
    address: String,
}

const FRAME: Rect = super::WINDOW;

impl App for Safari {
    fn name(&self) -> &str {
        "Safari"
    }
    fn title(&self) -> String {
        "Start Page".into()
    }
    fn frame(&self) -> Rect {
        FRAME
    }
    fn widgets(&self) -> Vec<Widget> {
        vec![Widget::new("TextField", "Smart Search Field", Rect::new(FRAME.x + 150.0, FRAME.y + 10.0, 600.0, 28.0)).value(self.address.clone())]
    }
    fn press(&mut self, _: usize, _: &mut Files) -> Result<(), String> {
        Ok(())
    }
    fn key(&mut self, _: &str, _: &mut Files) -> bool {
        true
    }
    fn type_text(&mut self, text: &str, _: &mut Files) {
        self.address.push_str(text);
    }
}
