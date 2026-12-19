//! When Glide puts words on the user's screen, and when it stays quiet.
//!
//! The user is watching their own screen. Anything Glide does there (a click, typing, a scroll,
//! an app opening) is already visible, so a label saying so is noise. Text is for what the
//! screen can't show by itself:
//!
//! 1. **Questions and confirmations**: the agent needs the user to decide.
//! 2. **Answers**: only when the user asked for information ("what's the total?") and the
//!    reply carries it; or a mark the agent draws on purpose (`annotate`).
//! 3. **Problems**: Glide is stuck, failed, or needs the user to do something.
//!
//! Never shown: narration while working ("I'll click Export"), descriptions of the action
//! about to happen (the target ring and cursor show it), any wrap-up of a task the user watched
//! happen ("Done", "I've updated the sheet and saved it"), replies to corrections (the change
//! on screen is the reply), echoes of what the user said, and status chatter ("Listening…",
//! "Sent"). At most one caption is up at a time, briefly; a new one replaces the old.

/// Is the agent's message worth a caption? `user_asked`: the user's last message asked for
/// information (see [`is_question`]). Without that, only a question back or a problem shows:
/// anything else reports work the user watched happen.
pub fn worth_showing(text: &str, user_asked: bool) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    let lower = t.to_lowercase();
    if t.ends_with('?') || PROBLEM.iter().any(|w| lower.contains(w)) {
        return true;
    }
    user_asked && !WRAP_UP.iter().any(|w| lower.starts_with(w) && t.chars().count() <= 60)
}

/// Does the user's message ask for information (rather than for something to be done)?
pub fn is_question(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    t.ends_with('?') || ASKING.iter().any(|w| t.starts_with(w)) || ASKING_ANYWHERE.iter().any(|w| t.contains(w))
}

/// Openers of a request for information.
/// The agent's message says the task can't go any further (the game ended, nothing is left),
/// or that it needs the user (a problem, a question): "keep going" stops there.
pub fn says_over(text: &str) -> bool {
    let t = text.to_lowercase();
    OVER.iter().any(|p| t.contains(p)) || PROBLEM[..5].iter().any(|p| t.contains(p)) || t.trim_end().ends_with('?')
}

const OVER: &[&str] = &[
    "game over", "game is over", "you win", "you won", "i won", "won the game", "reached 2048", "no moves left", "no more moves",
    "no valid moves", "nothing left to", "all done", "it's over", "it is over",
];

const ASKING: &[&str] = &[
    "what", "what's", "how ", "how's", "when", "where", "who", "which", "why", "is ", "are ", "does ", "do ", "did ", "can you tell", "tell me",
    "find out", "check ", "look up", "how much", "how many",
];

/// Requests for an answer anywhere in a message ("work it out in Calculator, then tell me").
const ASKING_ANYWHERE: &[&str] = &["tell me", "let me know", "show me what", "give me the", "report back", "what's the", "what is the", "how much", "how many"];

/// Openers of messages that only report what the user just saw.
const WRAP_UP: &[&str] = &[
    "done", "all done", "all set", "finished", "ok", "okay", "sure", "got it", "opened", "clicked", "typed", "scrolled", "closed", "switched",
    "i've ", "i have ", "i opened", "i clicked", "i typed", "now ", "here you go", "there you go",
];

/// Words that mean the user needs to know something went wrong.
const PROBLEM: &[&str] = &["couldn't", "could not", "can't", "cannot", "failed", "unable", "error", "not found", "need you", "please "];

#[cfg(test)]
mod tests {
    use super::{is_question, says_over, worth_showing};

    #[test]
    fn asking_for_the_result_mid_sentence_is_a_question() {
        assert!(is_question("Use the Calculator app to work out 4827 times 39, then tell me the result."));
        assert!(is_question("check the weather in Porto and let me know if it rains"));
        assert!(!is_question("Open TextEdit and write a note about the meeting."));
        assert!(!is_question("Move the report to the Trash"));
    }

    #[test]
    fn reports_of_watched_work_stay_quiet() {
        for t in [
            "Done.",
            "Opened Safari.",
            "All set!",
            "I've opened the weather page.",
            "  ",
            "Updated the budget sheet with the March total of $4,120 and saved it.",
            "Switched to Porto and searched again.",
        ] {
            assert!(!worth_showing(t, false), "{t:?} should stay quiet");
        }
    }

    #[test]
    fn questions_back_and_problems_always_show() {
        for t in ["Which account should I use?", "I couldn't find a Porto option in the list.", "The upload failed: the file is too large."] {
            assert!(worth_showing(t, false), "{t:?} should show");
        }
    }

    #[test]
    fn answers_show_only_when_asked() {
        let answer = "The March invoice total is $4,120.";
        assert!(worth_showing(answer, true));
        assert!(!worth_showing(answer, false));
        assert!(!worth_showing("Done.", true), "a wrap-up is not an answer");
    }

    #[test]
    fn tells_questions_from_requests() {
        use super::is_question;
        for q in ["What's the weather in Porto?", "how much was the March invoice", "is it raining", "find out when the store closes"] {
            assert!(is_question(q), "{q:?}");
        }
        for r in ["open Safari", "no, Tuesday", "and a window seat", "reply to Dana first"] {
            assert!(!is_question(r), "{r:?}");
        }
    }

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
