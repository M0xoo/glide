//! Deterministic fast paths for what the user types or says.
//!
//! Stopping, resuming and answering a review must never wait on a model, so they are
//! decided here by plain rules. Everything else is a [`Command::Message`] for the agent,
//! which classifies it with full task context (correction, addition, new task, …).

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Stop,
    /// Done with the task for good: stop it if it's running, and don't wait for "continue".
    Drop,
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

/// Said about the whole task, not something on the screen: "cancel it" (the order?) and "drop it"
/// (the file?) aren't here, nor is a bare "I'm done" (after taking over, that's "go on").
const DROP: &[&str] = &[
    "never mind", "nevermind", "forget it", "forget about it", "forget this task", "forget the task", "forget about this task", "forget about the task",
    "i'm done with this", "i'm done with it", "i'm done with that", "i'm done with this task", "i'm done with that task", "i'm done with the task",
    "im done with this", "im done with this task", "i am done with this", "i am done with this task", "done with this task", "done with the task",
    "drop this task", "drop the task", "drop that task", "cancel this task", "cancel the task", "cancel that task", "end this task", "end the task",
    "abandon this task", "abandon the task", "scrap this task", "scrap the task",
];
/// What people say around it, that asks for nothing.
const AROUND_DROP: &[&str] = &[
    "okay", "ok", "alright", "all right", "yeah", "well", "oh", "hey", "glide", "please", "thanks", "thank you", "now", "actually", "you know what",
    "i don't care", "i dont care", "i don't care anymore", "i don't care about it", "i don't need it", "i don't need it anymore", "that's enough",
    "i'm gonna start a new thing", "i'm going to start a new thing", "i'm gonna start something new", "i'm going to start something new",
    "i'm gonna do something else", "i'm going to do something else", "let's do something else", "let's start something new",
];

/// "Okay, I'm done with this task, I don't care, stop.": nothing but dropping the task, however
/// it's put together (the recognizer may leave the commas out). Anything more is a message.
fn drops(text: &str) -> bool {
    let plain: String = text.to_lowercase().replace('’', "'").chars().map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' }).collect();
    let words: Vec<&str> = plain.split_whitespace().collect();
    let longest = |rest: &[&str], set: &[&str]| {
        set.iter().map(|p| p.split(' ').collect::<Vec<_>>()).filter(|p| rest.starts_with(p)).map(|p| p.len()).max().unwrap_or(0)
    };
    let (mut at, mut dropped) = (0, false);
    while at < words.len() {
        let rest = &words[at..];
        let drop = longest(rest, DROP);
        let step = drop.max(longest(rest, STOP)).max(longest(rest, AROUND_DROP));
        if step == 0 {
            return false;
        }
        dropped |= drop == step;
        at += step;
    }
    dropped
}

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
    if (ctx.busy || ctx.paused) && drops(text) {
        return Command::Drop;
    }
    // Stopped already too: "stop" again isn't a request to set the agent off on.
    if (ctx.busy || ctx.paused) && is(STOP) {
        return Command::Stop;
    }
    if ctx.paused && is(RESUME) {
        return Command::Resume;
    }
    Command::Message(text.trim().to_string())
}

/// "keep going", "finish it", "play until it's over": the user wants the task carried all the
/// way to its end (a game over, the last item), not a few more steps and a question.
pub fn to_the_end(text: &str) -> bool {
    let t = normalize(text).replace('’', "'").replace(',', "");
    let t = t.as_str();
    TO_THE_END.contains(&t) || TO_THE_END_ANYWHERE.iter().any(|p| t.contains(p))
}

const TO_THE_END: &[&str] = &[
    "keep going", "keep playing", "continue", "carry on", "go on", "finish", "finish it", "finish this", "finish the game", "finish the task",
    "finish the job", "keep at it", "play on", "don't stop", "keep it going", "do it all", "do them all", "play it out",
];
const TO_THE_END_ANYWHERE: &[&str] = &[
    "keep going", "keep playing", "finish it", "finish the game", "until the end", "till the end", "to the very end", "until it ends",
    "until it's over", "until it is over", "until game over", "until you win", "until you lose", "until you can't", "whole game",
    "play to the end", "play it to the end", "don't stop", "do not stop", "without stopping", "until it's done", "until it is done", "until done",
];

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
    fn done_with_the_task_drops_it() {
        let paused = IntentContext { paused: true, ..Default::default() };
        for t in ["Never mind.", "forget it", "I’m done with this task", "Okay, I'm done with this task, I don't care, stop. I'm gonna start a new thing.", "okay i'm done with this task stop"] {
            assert_eq!(classify(t, BUSY), Command::Drop, "{t}");
            assert_eq!(classify(t, paused), Command::Drop, "{t}");
            assert_eq!(classify(t, IntentContext::default()), Command::Message(t.into()), "nothing to drop: {t}");
        }
        // More than that, about something on screen, or "I'm done, go on": the agent's.
        for t in ["never mind the subject, just send it", "forget it and open Safari", "I'm done with this task list, close it", "cancel it", "drop it", "I'm done", "okay", "i don't care"] {
            assert_eq!(classify(t, BUSY), Command::Message(t.into()), "{t}");
        }
    }

    #[test]
    fn stop_again_when_stopped_starts_nothing() {
        assert_eq!(classify("stop", IntentContext { paused: true, ..Default::default() }), Command::Stop);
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
    fn keep_going_means_to_the_end() {
        for t in ["Keep going.", "finish it", "Finish the game!", "keep playing until it's over", "Play the whole game", "don't stop", "Continue."] {
            assert!(to_the_end(t), "{t}");
        }
        // Moving through a document is not "until it's over".
        for t in ["open Safari", "continue the email to Sam", "finish the sentence with thanks", "go", "scroll all the way down", "go to the end of the line", "move it to the end", "scroll all the way to the end"] {
            assert!(!to_the_end(t), "{t}");
        }
    }

    #[test]
    fn resume_only_when_paused() {
        let paused = IntentContext { paused: true, ..Default::default() };
        assert_eq!(classify("keep going", paused), Command::Resume);
        assert_eq!(classify("keep going", BUSY), Command::Message("keep going".into()));
    }
}
