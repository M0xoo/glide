//! What the full-screen overlay draws: the agent's cursor, its next target, annotations,
//! and a caption with what the agent is saying.

use crate::geometry::{Point, Rect};

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub id: u64,
    pub rect: Rect,
    pub label: String,
    /// Hide after this time (engine clock, ms).
    pub until_ms: u64,
}

/// The agent's words, shown on screen next to what it is working on.
#[derive(Clone, Debug, PartialEq)]
pub struct Caption {
    pub text: String,
    /// Where it points: the agent's cursor or target. `None` shows it as a subtitle.
    pub anchor: Option<Point>,
    /// Still being written (streaming); it stays until the full text arrives.
    pub live: bool,
    /// Hide after this time (engine clock, ms).
    pub until_ms: u64,
}

impl Caption {
    /// Just long enough to read: 2.5 s plus ~45 ms a character, at most 9 s.
    pub fn read_time_ms(text: &str) -> u64 {
        (2_500 + 45 * text.chars().count() as u64).min(9_000)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stage {
    /// Where the agent's pointer is; drawn as a ghost cursor while it acts.
    pub cursor: Option<Point>,
    /// The element the next action lands on, shown just before it happens.
    pub target: Option<Annotation>,
    /// Marks the agent draws to point things out.
    pub annotations: Vec<Annotation>,
    /// The agent is driving the screen (edge glow on).
    pub driving: bool,
    /// What the agent is saying now.
    pub caption: Option<Caption>,
    /// What the user pointed Glide at, ringed until the agent has answered about it.
    pub picked: Option<crate::pick::Pick>,
    /// The window a watch just started on: marked at its corners for a moment, so the user sees
    /// which one it is.
    pub watched: Option<Annotation>,
}

impl Stage {
    /// Show (or keep writing) the agent's words. `done` means the text is complete, so the
    /// caption starts its read timer; while streaming it stays put.
    pub fn say(&mut self, text: &str, done: bool, now_ms: u64) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let anchor = self.anchor();
        let until_ms = now_ms + Caption::read_time_ms(text);
        self.caption = Some(Caption { text: text.to_string(), anchor, live: !done, until_ms });
    }

    /// Where the agent's attention is: its cursor while it drives, else its last target.
    fn anchor(&self) -> Option<Point> {
        self.cursor.filter(|_| self.driving).or_else(|| self.target.as_ref().map(|t| t.rect.center()))
    }

    /// Anything due to disappear by `now_ms`?
    pub fn has_expired(&self, now_ms: u64) -> bool {
        self.annotations.iter().any(|a| a.until_ms <= now_ms)
            || self.target.as_ref().is_some_and(|t| t.until_ms <= now_ms)
            || self.caption.as_ref().is_some_and(|c| !c.live && c.until_ms <= now_ms)
            || self.watched.as_ref().is_some_and(|w| w.until_ms <= now_ms)
    }

    pub fn expire(&mut self, now_ms: u64) {
        if self.caption.as_ref().is_some_and(|c| !c.live && c.until_ms <= now_ms) {
            self.caption = None;
        }
        self.annotations.retain(|a| a.until_ms > now_ms);
        if self.target.as_ref().is_some_and(|t| t.until_ms <= now_ms) {
            self.target = None;
        }
        if self.watched.as_ref().is_some_and(|w| w.until_ms <= now_ms) {
            self.watched = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_drops_old_marks() {
        let mark = |id, until_ms| Annotation { id, rect: Rect::default(), label: String::new(), until_ms };
        let mut s = Stage { target: Some(mark(1, 100)), annotations: vec![mark(2, 50), mark(3, 500)], ..Default::default() };
        s.expire(100);
        assert!(s.target.is_none());
        assert_eq!(s.annotations.iter().map(|a| a.id).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn caption_follows_the_cursor_and_waits_while_streaming() {
        let at = Point { x: 10.0, y: 20.0 };
        let mut s = Stage { cursor: Some(at), driving: true, ..Default::default() };
        s.say("Opening", false, 0);
        assert_eq!(s.caption.as_ref().unwrap().anchor, Some(at));
        assert!(!s.has_expired(1_000_000), "a live caption never expires");
        let done = "Opening Safari.";
        s.say(done, true, 0);
        assert!(s.has_expired(Caption::read_time_ms(done)));
        s.expire(Caption::read_time_ms(done));
        assert!(s.caption.is_none());
    }

    #[test]
    fn caption_without_focus_is_a_subtitle() {
        let mut s = Stage::default();
        s.say("  ", true, 0);
        assert!(s.caption.is_none(), "blank text shows nothing");
        s.say("Done.", true, 0);
        assert_eq!(s.caption.unwrap().anchor, None);
    }
}
