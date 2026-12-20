//! A hard question the agent put to a stronger model (the `ask_expert` tool), as the panel
//! shows it while that model thinks: which model, the time so far, the question when asked,
//! and × to stop it.

#[derive(Clone, Debug, PartialEq)]
pub struct Thinking {
    pub id: u64,
    /// The model, as settings show it ("Opus").
    pub model: String,
    pub question: String,
    /// When it was asked (engine clock, ms).
    pub started_ms: u64,
    /// Seconds so far, as shown: moved on once a second, so the panel redraws that often.
    pub elapsed_s: u64,
}

impl Thinking {
    /// “0:14”.
    pub fn clock(&self) -> String {
        crate::watching::clock(self.elapsed_s)
    }

    /// “Opus is working out: which route is shortest”.
    pub fn sentence(&self) -> String {
        format!("{} is working out: {}", self.model, self.question.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_which_model_is_on_what() {
        let t = Thinking { id: 1, model: "Opus".into(), question: "Which route is shortest? ".into(), started_ms: 0, elapsed_s: 74 };
        assert_eq!((t.clock().as_str(), t.sentence().as_str()), ("1:14", "Opus is working out: Which route is shortest?"));
    }
}
