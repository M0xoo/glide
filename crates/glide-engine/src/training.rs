//! Training Glide to the user's voice, when they ask for it from the menu bar (see
//! `glide_core::training`). While it runs, what they say is a phrase read for it, not a
//! request: it never reaches the agent. Each mishearing goes straight into the words Glide
//! learned, so stopping at any point keeps everything learned until then.

use crate::inner::Inner;
use crate::state::Talk;
use glide_core::training::{self, Training};
use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

/// After a session ends, how long words still being said are taken as its last phrase.
const TAIL_MS: u64 = 4_000;

/// English words (the Mac's word list, read once): a mishearing into one isn't learned.
fn is_word(w: &str) -> bool {
    static WORDS: OnceLock<HashSet<String>> = OnceLock::new();
    WORDS.get_or_init(crate::soundalikes::dictionary).contains(w)
}

/// Start a session: the phrases on the panel, and the mic listening hands-free. Not while the
/// agent works: what the user says then is for it.
pub fn start(inner: &Arc<Inner>) {
    if inner.read(|s| s.phase.is_busy() || s.training.is_some()) {
        return;
    }
    let phrases = training::phrases(&glide_desktop::apps::app_names());
    inner.update(|s| {
        s.reply = None;
        s.training_turned_on_voice = s.talk != Talk::HandsFree;
        s.training = Some(Training::new(phrases));
    });
    crate::voice::listen(inner);
}

/// On to the next phrase (the user clicked Skip).
pub fn skip(inner: &Arc<Inner>) {
    let done = inner.update(|s| match s.training.as_mut() {
        Some(t) => {
            t.skip();
            t.last = None;
            t.done()
        }
        None => false,
    });
    if done {
        finish(inner);
    }
}

/// The user ended the session (Done, Esc, typing): what they were still saying was a phrase.
pub fn stop(inner: &Arc<Inner>) {
    let now = inner.now_ms();
    inner.update_quiet(|s| {
        if s.training.is_some() {
            s.training_tail = crate::voice::turns_in_flight(s);
            s.training_tail_until_ms = now + TAIL_MS;
        }
        false
    });
    finish(inner);
}

/// End the session (Done, Esc, or the last phrase read): say what it learned, and leave the
/// mic as it was before.
pub fn finish(inner: &Arc<Inner>) {
    let Some(turn_off) = inner.update(|s| {
        let t = s.training.take()?;
        let read = t.at.min(t.phrases.len());
        if read > 0 {
            s.show_reply(&summary(&t, read));
        }
        Some(std::mem::take(&mut s.training_turned_on_voice))
    }) else {
        return;
    };
    if turn_off {
        crate::voice::stop_listening(inner);
    }
}

/// "Heard 9 of 12 phrases right. Learned 2 words: …".
fn summary(t: &Training, read: usize) -> String {
    let mut out = format!("Heard **{} of {read}** phrases right.", t.right);
    match t.learned.len() {
        0 => out.push_str(" Nothing to learn: Glide already hears you well."),
        n => {
            let words = if n == 1 { "1 word".to_string() } else { format!("{n} words") };
            out.push_str(&format!(" Learned {words}:\n"));
            for (heard, meant) in &t.learned {
                out.push_str(&format!("\n- “{heard}” → **{meant}**"));
            }
        }
    }
    out
}

/// What the user said while training (the recognizer's readings, best first): the current
/// phrase read aloud. Returns whether a session took it (then it goes nowhere else).
pub fn heard(inner: &Arc<Inner>, readings: &[String]) -> bool {
    let now = inner.now_ms();
    // A question from the agent is open (it was working when training started): the words
    // answer it.
    if inner.read(|s| s.review.is_some()) {
        return false;
    }
    // A phrase being read as the user ended the session is still the session's.
    let tail = inner.update_quiet(|s| {
        let tail = s.training.is_none() && s.training_tail > 0 && now < s.training_tail_until_ms;
        if tail {
            s.training_tail -= 1;
        }
        tail
    });
    if tail {
        return true;
    }
    let Some(best) = readings.first().filter(|r| !r.trim().is_empty()) else {
        return inner.read(|s| s.training.is_some());
    };
    let Some((learn, done)) = inner.update(|s| {
        let t = s.training.as_mut()?;
        let learn = t.heard(best, is_word);
        Some((learn, t.done()))
    }) else {
        return false;
    };
    if let Some(t) = &inner.trace {
        t.voice("training", Some(&format!("{best} → {learn:?}")), None);
    }
    crate::learning::learn_pairs(inner, &learn);
    if done {
        finish(inner);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_learns_reports_and_never_reaches_the_agent() {
        let dir = std::env::temp_dir().join(format!("glide-train-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let inner = Arc::new(Inner::new(Arc::new(crate::testing::NoScreen), Default::default(), dir.clone()));
        inner.update(|s| s.training = Some(Training::new(vec!["Open Chrome".into(), "Scroll down".into()])));
        assert!(heard(&inner, &["Open Chronodan.".into()]));
        assert_eq!(inner.read(|s| s.training.as_ref().map(|t| t.at)), Some(1));
        let learned = std::fs::read_to_string(dir.join("learned-words.tsv")).unwrap();
        assert!(learned.starts_with("Chronodan\tChrome"), "{learned}");
        // The last phrase: the session ends and says what it learned.
        assert!(heard(&inner, &["Scroll down.".into()]));
        assert!(inner.read(|s| s.training.is_none()));
        let reply = inner.read(|s| s.reply.clone()).unwrap().text;
        assert!(reply.contains("1 of 2") && reply.contains("“Chronodan” → **Chrome**"), "{reply}");
        // Ended by its last phrase: what the user says next is a request.
        assert!(!heard(&inner, &["Open Mail.".into()]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn session() -> (Arc<Inner>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("glide-train-stop-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let inner = Arc::new(Inner::new(Arc::new(crate::testing::NoScreen), Default::default(), dir.clone()));
        inner.update(|s| s.training = Some(Training::new(vec!["Open Chrome".into(), "Quit Slack".into(), "Scroll down".into()])));
        (inner, dir)
    }

    #[test]
    fn a_phrase_read_in_two_parts_as_the_user_stops_stays_out_of_the_agent() {
        let (inner, dir) = session();
        // "Quit" settled, "Slack" still being said, then Done.
        inner.update(|s| {
            s.closing.settle("Quit");
            s.transcript.settle("Slack");
        });
        stop(&inner);
        assert!(heard(&inner, &["Quit".into()]));
        assert!(heard(&inner, &["Slack".into()]));
        assert!(!heard(&inner, &["Open Mail.".into()]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_request_after_done_reaches_the_agent() {
        let (inner, dir) = session();
        // A noisy room: loud just now, no words.
        let now = inner.now_ms();
        inner.update(|s| s.last_loud_ms = now.max(1));
        stop(&inner);
        assert!(inner.read(|s| s.training.is_none()));
        assert!(!heard(&inner, &["Open Mail.".into()]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_spoken_answer_to_an_open_question_is_not_a_phrase() {
        let (inner, dir) = session();
        let (reply, _verdict) = std::sync::mpsc::channel();
        let review = glide_core::review::Review {
            id: 1,
            kind: glide_core::review::ReviewKind::Ask { options: vec!["Yes".into(), "No".into()] },
            prompt: "Send it?".into(),
            detail: None,
        };
        inner.update(|s| s.review = Some(crate::state::PendingReview { review, reply }));
        assert!(!heard(&inner, &["Yes.".into()]));
        assert_eq!(inner.read(|s| s.training.as_ref().map(|t| t.at)), Some(0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
