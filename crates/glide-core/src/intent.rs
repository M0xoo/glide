//! Deterministic fast paths for what the user types or says.
//!
//! Stopping, resuming and answering a review must never wait on a model, so they are
//! decided here by plain rules. Everything else is a [`Command::Message`] for the agent,
//! which classifies it with full task context (correction, addition, new task, …).

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Stop,
    Resume,
    Approve,
    Deny,
    Message(String),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct IntentContext {
    pub review_open: bool,
    pub paused: bool,
    pub busy: bool,
}

const STOP: &[&str] = &["stop", "stop it", "stop now", "halt", "pause", "freeze", "hold on", "cancel that", "abort"];
const RESUME: &[&str] = &["continue", "resume", "go on", "keep going", "carry on", "go ahead", "proceed", "unpause"];
const YES: &[&str] = &["yes", "yes please", "y", "yep", "yeah", "ok", "okay", "do it", "go ahead", "approve", "send it", "confirm", "sure"];
const NO: &[&str] = &["no", "n", "nope", "don't", "dont", "deny", "cancel", "stop", "don't send", "wait"];

fn normalize(text: &str) -> String {
    text.trim()
        .trim_end_matches(['.', '!', '?', ','])
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn classify(text: &str, ctx: IntentContext) -> Command {
    let t = normalize(text);
    let is = |set: &[&str]| set.contains(&t.as_str());
    if ctx.review_open {
        if is(YES) {
            return Command::Approve;
        }
        if is(NO) {
            return Command::Deny;
        }
    }
    if ctx.busy && is(STOP) {
        return Command::Stop;
    }
    if ctx.paused && is(RESUME) {
        return Command::Resume;
    }
    Command::Message(text.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUSY: IntentContext = IntentContext { review_open: false, paused: false, busy: true };

    #[test]
    fn bare_stop_words_stop_a_busy_agent() {
        assert_eq!(classify("Stop!", BUSY), Command::Stop);
        assert_eq!(classify("  hold   on ", BUSY), Command::Stop);
    }

    #[test]
    fn sentences_that_start_with_stop_words_go_to_the_agent() {
        assert_eq!(classify("wait, reply to Slack first", BUSY), Command::Message("wait, reply to Slack first".into()));
        assert_eq!(classify("stop using Chrome, use Safari", BUSY), Command::Message("stop using Chrome, use Safari".into()));
    }

    #[test]
    fn stop_when_idle_is_just_a_message() {
        assert_eq!(classify("stop", IntentContext::default()), Command::Message("stop".into()));
    }

    #[test]
    fn reviews_take_yes_and_no_first() {
        let ctx = IntentContext { review_open: true, ..BUSY };
        assert_eq!(classify("send it", ctx), Command::Approve);
        assert_eq!(classify("stop", ctx), Command::Deny);
        assert_eq!(classify("change the subject first", ctx), Command::Message("change the subject first".into()));
    }

    #[test]
    fn resume_only_when_paused() {
        let paused = IntentContext { paused: true, ..Default::default() };
        assert_eq!(classify("keep going", paused), Command::Resume);
        assert_eq!(classify("keep going", BUSY), Command::Message("keep going".into()));
    }
}
