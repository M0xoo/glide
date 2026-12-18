//! What the full-screen overlay draws: the agent's cursor, its next target, annotations.

use crate::geometry::{Point, Rect};

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub id: u64,
    pub rect: Rect,
    pub label: String,
    /// Hide after this time (engine clock, ms).
    pub until_ms: u64,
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
}

impl Stage {
    pub fn expire(&mut self, now_ms: u64) {
        self.annotations.retain(|a| a.until_ms > now_ms);
        if self.target.as_ref().is_some_and(|t| t.until_ms <= now_ms) {
            self.target = None;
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
}
