//! Has the agent said the task is over? "Keep going" ("finish it") sends it back to work after
//! each turn until it says so, or needs the user.
//!
//! What the user sees is up to the agent: it shows a message with the `tell_user` tool, and its
//! own text is never shown.

/// The agent's message says the task can't go any further (the game ended, nothing is left),
/// or that it needs the user (a problem, a question): "keep going" stops there.
pub fn says_over(text: &str) -> bool {
    let t = text.to_lowercase();
    OVER.iter().any(|p| t.contains(p)) || STUCK.iter().any(|p| t.contains(p)) || t.trim_end().ends_with('?')
}

const OVER: &[&str] = &[
    "game over", "game is over", "you win", "you won", "i won", "won the game", "reached 2048", "no moves left", "no more moves",
    "no valid moves", "nothing left to", "all done", "it's over", "it is over",
];

/// Words that say the agent is stuck.
const STUCK: &[&str] = &["couldn't", "could not", "can't", "cannot", "failed"];

#[cfg(test)]
mod tests {
    use super::says_over;

    #[test]
    fn knows_when_keep_going_has_nowhere_to_go() {
        for r in ["Game over: score **3,412**, best tile 256.", "No moves left.", "Shall I keep going?", "I couldn't find the board."] {
            assert!(says_over(r), "{r:?}");
        }
        for r in ["Played 40 moves; score 1,204, best tile 128.", "Done."] {
            assert!(!says_over(r), "{r:?}");
        }
    }
}
