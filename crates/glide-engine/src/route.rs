//! Where what the user says goes, typed or spoken: the quick commands (stop, continue, yes,
//! no) are decided here by rules; everything else goes to the agent, as an interjection if it
//! is working.

use crate::foreground;
use crate::inner::Inner;
use crate::engine::pause;
use crate::prompts;
use glide_core::{classify, quiet, Command, FeedKind, IntentContext, Phase, ReviewKind, Verdict};
use std::sync::Arc;

pub fn submit(inner: &Arc<Inner>, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    if let Some(t) = &inner.trace {
        t.submit(text);
    }
    let ctx = inner.read(|s| IntentContext { review_open: s.review.is_some(), paused: s.is_paused(), busy: s.phase.is_busy() });
    match classify(text, ctx) {
        Command::Stop => pause(inner, false),
        Command::Resume => resume(inner),
        Command::Approve => answer(inner, Verdict::Approved),
        Command::Deny => answer(inner, Verdict::Denied),
        Command::Message(t) => message(inner, &t),
    }
}

fn message(inner: &Arc<Inner>, text: &str) {
    // An open question takes the text as its answer; an open confirmation is declined
    // and the text goes to the agent as new instructions.
    let answered = inner.update(|s| {
        s.feed.push(FeedKind::User, text);
        s.asked = quiet::is_question(text);
        // The user has moved on: the last answer makes way.
        s.reply = None;
        match s.review.as_ref().map(|r| &r.review.kind) {
            Some(ReviewKind::Ask { .. }) => {
                s.close_review(Verdict::Answer(text.into()));
                true
            }
            Some(ReviewKind::Confirm { .. }) => {
                s.close_review(Verdict::Denied);
                false
            }
            None => false,
        }
    });
    if answered {
        return;
    }
    let was = inner.read(|s| s.phase.clone());
    if !foreground::ensure(inner) {
        return;
    }
    let Some(session) = inner.session() else { return };
    let outgoing = inner.update(|s| match was {
        ref p if p.is_busy() => {
            s.gate.note(text);
            // A reply to a question ("what are you doing?") may be worth showing; to a
            // correction, the change on screen is the reply.
            s.reply_due = s.asked;
            s.feed.push(FeedKind::Route, "Heard you mid-task. Glide will adjust before its next action.");
            prompts::interjection(text)
        }
        Phase::Paused { .. } => {
            s.gate.reset();
            s.phase = Phase::Thinking;
            format!("{text}\n\n(You were paused; the screen may have changed. Observe before acting.)")
        }
        _ => {
            s.gate.reset();
            s.phase = Phase::Thinking;
            text.to_string()
        }
    });
    session.send(&outgoing);
}

pub fn resume(inner: &Arc<Inner>) {
    let resumed = inner.update(|s| {
        if !s.is_paused() {
            return false;
        }
        s.phase = Phase::Thinking;
        s.feed.push(FeedKind::Route, "Continuing.");
        true
    });
    if resumed && foreground::ensure(inner) {
        if let Some(session) = inner.session() {
            session.send(prompts::RESUME);
        }
    }
}

pub fn answer(inner: &Inner, verdict: Verdict) {
    inner.update(|s| s.close_review(verdict));
}
