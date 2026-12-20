//! Gmail in a browser tab: it takes a moment to load, then lists a few emails; clicking one
//! opens it.

use crate::app::{App, Widget};
use crate::files::Files;
use glide_core::Rect;
use std::time::{Duration, Instant};

/// A page over a home connection, signed in.
const LOAD: Duration = Duration::from_millis(1_200);

const MAIL: &[(&str, &str, &str)] = &[
    ("Alex Moreau", "Invoice for November", "Hi, the invoice is attached. It comes to 1,240 euros, due on the 5th."),
    ("Sarah Lind", "Lunch on Thursday", "Hey! Can we meet at 12:45 at the usual place? I have to be back by two."),
    ("GitHub", "[glide] Run failed: CI", "The workflow run for master failed at the lint step."),
    ("Sarah Lind", "Photos from the trip", "Here they are, sorry it took me so long!"),
];

pub struct Webmail {
    since: Instant,
    open: Option<usize>,
}

impl Webmail {
    pub fn load() -> Self {
        Self { since: Instant::now(), open: None }
    }

    fn loaded(&self) -> bool {
        self.since.elapsed() >= LOAD
    }
}

const FRAME: Rect = super::WINDOW;

impl App for Webmail {
    fn name(&self) -> &str {
        "Google Chrome"
    }
    fn title(&self) -> String {
        match (self.loaded(), self.open) {
            (false, _) => "Loading mail.google.com".into(),
            (true, None) => "Inbox (4) - Gmail".into(),
            (true, Some(i)) => format!("{} - Gmail", MAIL[i].1),
        }
    }
    fn frame(&self) -> Rect {
        FRAME
    }
    fn widgets(&self) -> Vec<Widget> {
        let line = |i: usize, h: f64| Rect::new(FRAME.x + 20.0, FRAME.y + 80.0 + i as f64 * 40.0, FRAME.w - 40.0, h);
        let mut w = vec![Widget::new("TextField", "Address and search bar", Rect::new(FRAME.x + 100.0, FRAME.y + 30.0, 600.0, 28.0)).value("mail.google.com/mail/u/0/#inbox")];
        if !self.loaded() {
            return w;
        }
        match self.open {
            None => w.extend(MAIL.iter().enumerate().map(|(i, (from, subject, _))| Widget::new("Link", format!("{from}, {subject}"), line(i, 32.0)))),
            Some(i) => {
                let (from, subject, body) = MAIL[i];
                w.push(Widget::new("Button", "Back to Inbox", line(0, 28.0)));
                w.push(Widget::new("Heading", subject, line(1, 32.0)));
                w.push(Widget::new("StaticText", format!("From {from}"), line(2, 20.0)));
                w.push(Widget::new("StaticText", body, line(3, 60.0)));
                w.push(Widget::new("Button", "Reply", line(5, 32.0)));
            }
        }
        w
    }
    fn press(&mut self, index: usize, _: &mut Files) -> Result<(), String> {
        match (self.loaded(), self.open, index) {
            (true, None, i) if i > 0 => self.open = Some(i - 1),
            (true, Some(_), 1) => self.open = None,
            _ => {}
        }
        Ok(())
    }
    fn key(&mut self, _: &str, _: &mut Files) -> bool {
        true
    }
    fn type_text(&mut self, _: &str, _: &mut Files) {}
    /// The email open.
    fn state(&self) -> String {
        self.open.map(|i| MAIL[i].1.to_string()).unwrap_or_default()
    }
}
