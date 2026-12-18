//! The interjection gate.
//!
//! When the user says something while the agent is acting, any action the agent planned
//! *before* hearing it may be stale ("no, Tuesday" arrives while it clicks Monday). The
//! gate bumps a revision on every interjection; the first screen-changing action after a
//! new revision is rejected with the user's words, so the agent re-plans before acting.
//! A read-only call (observing the screen) acknowledges the interjection instead.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InterjectionGate {
    revision: u64,
    acknowledged: u64,
    latest: String,
}

impl InterjectionGate {
    /// Record what the user just said mid-task.
    pub fn note(&mut self, text: &str) {
        if self.has_pending() {
            self.latest.push_str(" / ");
        } else {
            self.latest.clear();
        }
        self.revision += 1;
        self.latest.push_str(text.trim());
    }

    pub fn has_pending(&self) -> bool {
        self.revision > self.acknowledged
    }

    /// For a screen-changing action: `Err(user words)` if the user spoke since the agent
    /// last looked. Rejects once per interjection.
    pub fn check_action(&mut self) -> Result<(), String> {
        match self.take() {
            Some(words) => Err(words),
            None => Ok(()),
        }
    }

    /// For a read-only call: hand over anything unseen so it rides along with the result.
    pub fn take(&mut self) -> Option<String> {
        if !self.has_pending() {
            return None;
        }
        self.acknowledged = self.revision;
        Some(std::mem::take(&mut self.latest))
    }

    /// A new task starts: nothing said before it can be stale.
    pub fn reset(&mut self) {
        self.acknowledged = self.revision;
        self.latest.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_action_after_an_interjection_is_rejected_once() {
        let mut g = InterjectionGate::default();
        assert!(g.check_action().is_ok());
        g.note("no, Tuesday");
        assert_eq!(g.check_action(), Err("no, Tuesday".into()));
        assert!(g.check_action().is_ok());
    }

    #[test]
    fn observing_acknowledges_and_joins_unseen_words() {
        let mut g = InterjectionGate::default();
        g.note("window seat");
        g.note("and cheapest");
        assert_eq!(g.take().as_deref(), Some("window seat / and cheapest"));
        assert!(g.check_action().is_ok());
        g.note("actually aisle");
        assert_eq!(g.take().as_deref(), Some("actually aisle"));
    }

    #[test]
    fn reset_forgets_old_interjections() {
        let mut g = InterjectionGate::default();
        g.note("old");
        g.reset();
        assert!(!g.has_pending());
        assert!(g.check_action().is_ok());
    }
}
