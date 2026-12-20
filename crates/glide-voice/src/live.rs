//! Codex's live voice and Apple's helper, together: who is heard, when there's a call, and whose
//! words go out. Only the decisions, as a state machine without clocks, threads or sockets:
//! [`Live`] takes what happened and answers with what to do ([`Do`]). `codex.rs` runs it.
//!
//! - Apple's helper is always the ear, as with Claude Code ([`crate::relay`]): levels, when a turn
//!   ends, the words as they come.
//! - A call counts against the user's plan by the minute. It's made once Apple has heard words (not
//!   for a noise), and ended soon after the last ones. What was said meanwhile was kept, and goes
//!   first, so no word is missing from its start.
//! - A turn's final words wait a moment for Codex's. No answer in time, or another sentence than
//!   Apple heard: Apple's go out. One or two words ("stop") never wait.

use crate::relay::{same_sentence, words};
use crate::VoiceEvent;
use std::collections::VecDeque;

/// Someone at the mic is this loud (as for the helper's `talkingLevel`).
const TALKING: f32 = 0.012;
/// Sound goes on being sent this long after the last of it: words trail off.
const TAIL_MS: u64 = 700;
/// Packets (20 ms) kept from before the first sound, and at most while waiting for words.
const BEFORE: usize = 25;
const KEPT: usize = 250;
/// Without talk for this long, the call ends.
const HANG_UP_MS: u64 = 20_000;
/// Codex's words come as it hears them; later than this after the turn, Apple's go.
const ANSWER_MS: u64 = 1_200;
/// No new word from Codex for this long after the turn: that was all of them.
const SETTLED_MS: u64 = 300;
/// Fewer words than this (by Apple's count) don't wait.
const MIN_WORDS: usize = 3;
/// This many turns in a row without an answer: leave it for now.
const GIVE_UP_AFTER: u8 = 3;

#[derive(Debug, PartialEq)]
pub enum Do {
    Emit(VoiceEvent),
    /// Make the call.
    Dial,
    /// Into the call (or first in line, while it's being made).
    Send(Vec<u8>),
    HangUp,
    /// It doesn't work here now: end its process.
    GiveUp(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Call {
    /// No Codex: every turn is Apple's.
    Off,
    /// Codex is there, no call.
    Ready,
    Dialing,
    On,
}

#[derive(Debug, Default)]
struct Turn {
    u: u64,
    /// Codex hears it too, so its final words are held for Codex's.
    held: bool,
    /// Some of it already went out as Apple heard it: the rest does too.
    passed: bool,
    /// The user's voice was in it, not only someone's across the room.
    talking: bool,
    finals: Vec<VoiceEvent>,
    settled: String,
    guess: String,
    /// When Glide ended it, and when Apple had delivered all of it (and how long that took).
    cut: Option<u64>,
    ended: Option<u64>,
}

impl Turn {
    fn text(&self) -> String {
        format!("{} {}", self.settled.trim(), self.guess.trim()).trim().to_string()
    }
}

#[derive(Debug)]
pub struct Live {
    call: Call,
    live: Option<Turn>,
    pending: Option<Turn>,
    kept: VecDeque<Vec<u8>>,
    last_talk: u64,
    /// Codex's words for what's being said: whole turns of its own, then the one under way, of
    /// which the first `used` bytes belong to what went out before.
    said: String,
    part: String,
    used: usize,
    /// Codex ended a turn of its own, and when its last word came.
    done: bool,
    word_at: u64,
    failures: u8,
    /// Why Codex doesn't hear the user, for the log.
    why_off: Option<String>,
    out: VecDeque<Do>,
}

impl Default for Live {
    fn default() -> Self {
        Self { call: Call::Off, live: None, pending: None, kept: VecDeque::new(), last_talk: 0, said: String::new(), part: String::new(), used: 0, done: false, word_at: 0, failures: 0, why_off: None, out: VecDeque::new() }
    }
}

impl Live {
    pub fn is_off(&self) -> bool {
        self.call == Call::Off
    }

    /// The mic is open (an utterance is taking the audio).
    pub fn listening(&self) -> bool {
        self.live.is_some()
    }

    /// Nothing to do until something happens: no need to wake up for the time.
    pub fn waits(&self) -> bool {
        self.pending.is_none() && matches!(self.call, Call::Off | Call::Ready)
    }

    /// Codex is up and can be called.
    pub fn ready(&mut self) {
        self.why_off = None;
        self.call = Call::Ready;
        self.failures = 0;
    }

    /// The call was answered.
    pub fn answered(&mut self) {
        if self.call == Call::Dialing {
            self.call = Call::On;
        }
    }

    /// The call ended by itself: the next words make another.
    pub fn dropped(&mut self, now: u64) -> Vec<Do> {
        if matches!(self.call, Call::Dialing | Call::On) {
            self.call = Call::Ready;
            self.forget();
            self.failed("Codex's live voice keeps ending the call");
        }
        self.time(now)
    }

    /// Codex is gone (and why), or something else hears the user from now on (`None`): what was
    /// held goes out.
    pub fn gone(&mut self, why: Option<String>) -> Vec<Do> {
        self.why_off = why;
        self.call = Call::Off;
        self.kept.clear();
        self.forget();
        self.flush();
        if let Some(t) = self.live.take() {
            t.finals.into_iter().for_each(|f| self.emit(f));
        }
        self.take()
    }

    /// 20 ms of what the mic hears.
    pub fn audio(&mut self, packet: Vec<u8>, now: u64) -> Vec<Do> {
        if self.is_off() {
            return vec![];
        }
        let talking = now.saturating_sub(self.last_talk) <= TAIL_MS && self.last_talk != 0;
        if matches!(self.call, Call::Dialing | Call::On) && talking {
            self.out.extend(self.kept.drain(..).map(Do::Send));
            self.out.push_back(Do::Send(packet));
        } else {
            self.kept.push_back(packet);
            let most = if talking { KEPT } else { BEFORE };
            while self.kept.len() > most {
                self.kept.pop_front();
            }
        }
        self.take()
    }

    /// Something from Apple's helper.
    pub fn heard_by_apple(&mut self, ev: VoiceEvent, now: u64) -> Vec<Do> {
        match ev {
            VoiceEvent::Listening { u } => {
                self.live = Some(Turn { u, ..Default::default() });
                self.emit(ev);
            }
            VoiceEvent::Level(rms) => {
                if rms > TALKING {
                    self.last_talk = now;
                    if let Some(t) = &mut self.live {
                        t.talking = true;
                    }
                }
                self.emit(ev);
            }
            VoiceEvent::Partial { u, ref text, loudness } => {
                self.hold(u, text);
                match self.turn(u).filter(|t| t.held) {
                    Some(t) => {
                        t.guess = text.clone();
                        self.show(u, loudness);
                    }
                    None => self.emit(ev),
                }
            }
            VoiceEvent::Final { u, ref text, loudness, .. } => {
                self.hold(u, text);
                match self.turn(u).filter(|t| t.held) {
                    Some(t) => {
                        // Settled words come in pieces: the rest of the guess stays until they're
                        // all in, or it would look like the user still talking (see `relay.rs`).
                        t.guess = t.guess.split_whitespace().skip(text.split_whitespace().count()).collect::<Vec<_>>().join(" ");
                        t.settled = format!("{} {}", t.settled.trim(), text.trim());
                        t.finals.push(ev);
                        self.show(u, loudness);
                    }
                    None => {
                        if let Some(why) = self.why_off.clone() {
                            self.emit(VoiceEvent::Source(format!("apple: {why}")));
                        }
                        self.emit(ev);
                    }
                }
            }
            VoiceEvent::Ended { u, finalize_ms } => {
                if self.live.as_ref().is_some_and(|t| t.u == u) {
                    self.close(now);
                }
                match self.pending.as_mut().filter(|t| t.u == u) {
                    Some(t) => t.ended = Some(finalize_ms),
                    None => self.emit(ev),
                }
            }
            VoiceEvent::Cancelled { .. } => {
                self.live = None;
                self.emit(ev);
            }
            VoiceEvent::Error { .. } | VoiceEvent::Exited => {
                (self.live, self.pending) = (None, None);
                self.emit(ev);
            }
            other => self.emit(other),
        }
        self.time(now)
    }

    /// Glide ends the utterance (its words are wanted).
    pub fn cut(&mut self, now: u64) -> Vec<Do> {
        self.close(now);
        self.time(now)
    }

    /// Glide throws the utterance away.
    pub fn cancelled(&mut self, now: u64) -> Vec<Do> {
        self.live = None;
        self.use_up();
        self.time(now)
    }

    /// More of what Codex is hearing the user say.
    pub fn heard_by_codex(&mut self, more: &str, now: u64) -> Vec<Do> {
        self.part.push_str(more);
        (self.done, self.word_at) = (false, now);
        self.time(now)
    }

    /// The whole of it, once Codex thinks the user is done.
    pub fn codex_done(&mut self, text: &str, now: u64) -> Vec<Do> {
        // Some of it may have gone out already. It can be put differently now ("set the" / "Set
        // the"), so that much is left out by its number of words.
        let used = words(&self.part[..self.used]);
        let rest = text.split_whitespace().scan(0, |n, w| {
            let before = *n;
            *n += words(w);
            Some((before, w))
        });
        let rest: Vec<&str> = rest.filter(|(before, _)| *before >= used).map(|(_, w)| w).collect();
        self.said = format!("{} {}", self.said, rest.join(" ")).trim().to_string();
        self.part.clear();
        (self.used, self.done, self.word_at) = (0, !rest.is_empty(), now);
        self.time(now)
    }

    /// Time passed.
    pub fn time(&mut self, now: u64) -> Vec<Do> {
        self.deliver(now);
        if matches!(self.call, Call::Dialing | Call::On) && self.pending.is_none() && now.saturating_sub(self.last_talk) > HANG_UP_MS {
            self.call = Call::Ready;
            self.forget();
            self.out.push_back(Do::HangUp);
        }
        self.take()
    }

    /// Apple has heard words in turn `u`: from the first ones on, Codex is to hear it too.
    fn hold(&mut self, u: u64, text: &str) {
        let call = self.call;
        let Some(t) = self.live.as_mut().filter(|t| t.u == u && !t.held && !t.passed) else { return };
        if words(text) == 0 {
            return;
        }
        if call == Call::Off || !t.talking {
            t.passed = true;
            return;
        }
        t.held = true;
        if call == Call::Ready {
            self.call = Call::Dialing;
            self.out.push_back(Do::Dial);
            self.out.extend(self.kept.drain(..).map(Do::Send));
        }
    }

    /// The live turn is over.
    fn close(&mut self, now: u64) {
        let Some(mut t) = self.live.take() else { return };
        if !t.held {
            return;
        }
        // Only one turn settles at a time; a second one ends the wait for the first.
        self.flush();
        t.cut = Some(now);
        self.pending = Some(t);
    }

    /// Codex's words since the last turn went out.
    fn words(&self) -> String {
        format!("{} {}", self.said, self.part[self.used..].trim()).trim().to_string()
    }

    /// What Codex has said so far is spoken for.
    fn use_up(&mut self) {
        self.said.clear();
        self.used = self.part.len();
        self.done = false;
    }

    /// Another call: nothing of this one counts.
    fn forget(&mut self) {
        self.said.clear();
        self.part.clear();
        (self.used, self.done) = (0, false);
    }

    /// Send the settling turn once both have said all they will.
    fn deliver(&mut self, now: u64) {
        let Some((cut, finalize)) = self.pending.as_ref().and_then(|t| Some((t.cut?, t.ended?))) else { return };
        let codex = self.words();
        let waited = now.saturating_sub(cut);
        let Some(t) = &self.pending else { return };
        let apple = if t.finals.is_empty() { t.text() } else { t.settled.trim().to_string() };
        let same = same_sentence(&apple, &codex);
        let short = words(&apple) < MIN_WORDS;
        // All of it: Codex says so, or it has gone quiet with about as many words as Apple.
        let all = same && (self.done || waited >= SETTLED_MS && now.saturating_sub(self.word_at) >= SETTLED_MS && words(&codex) + 1 >= words(&apple));
        let on = matches!(self.call, Call::Dialing | Call::On);
        if !all && !short && on && waited < ANSWER_MS {
            return;
        }
        let Some(t) = self.pending.take() else { return };
        let u = t.u;
        // Out of time with part of the sentence: Apple has all of it.
        if all {
            self.failures = 0;
            self.emit(VoiceEvent::Source(format!("codex, {waited} ms")));
            // Apple's readings stay on as the others: one may have a name Glide knows.
            let mut alts = vec![apple];
            if let [VoiceEvent::Final { alts: more, .. }] = t.finals.as_slice() {
                alts.extend(more.iter().cloned());
            }
            alts.retain(|a| !a.is_empty() && *a != codex);
            self.emit(VoiceEvent::Final { u, text: codex, loudness: None, alts, words: vec![] });
        } else {
            let why = match (short, codex.is_empty()) {
                (true, _) => "too short to wait for Codex",
                (_, true) if self.call == Call::Dialing => "still calling Codex",
                (_, true) if on => "no answer from Codex",
                (_, true) => "no call to Codex",
                _ => "Codex heard something else",
            };
            self.emit(VoiceEvent::Source(format!("apple: {why}")));
            t.finals.into_iter().for_each(|f| self.emit(f));
            if !short && codex.is_empty() && self.call == Call::On {
                self.failed("Codex's live voice stopped answering");
            }
        }
        self.use_up();
        self.emit(VoiceEvent::Ended { u, finalize_ms: waited.max(finalize) });
    }

    fn failed(&mut self, why: &str) {
        self.failures += 1;
        if self.failures >= GIVE_UP_AFTER {
            self.call = Call::Off;
            self.why_off = Some(why.into());
            self.out.push_back(Do::GiveUp(why.into()));
        }
    }

    /// Send the settling turn now, whatever is still missing (another one is coming).
    fn flush(&mut self) {
        let Some(t) = self.pending.take() else { return };
        t.finals.into_iter().for_each(|f| self.emit(f));
        // What Apple still adds to it passes straight through, its `Ended` too.
        if let Some(finalize_ms) = t.ended {
            self.emit(VoiceEvent::Ended { u: t.u, finalize_ms });
        }
        self.use_up();
    }

    /// The held live turn's words so far, as one guess.
    fn show(&mut self, u: u64, loudness: Option<crate::Loudness>) {
        if let Some(text) = self.live.as_ref().filter(|t| t.u == u).map(Turn::text) {
            self.emit(VoiceEvent::Partial { u, text, loudness });
        }
    }

    fn turn(&mut self, u: u64) -> Option<&mut Turn> {
        self.live.as_mut().into_iter().chain(self.pending.as_mut()).find(|t| t.u == u)
    }

    fn emit(&mut self, ev: VoiceEvent) {
        self.out.push_back(Do::Emit(ev));
    }

    fn take(&mut self) -> Vec<Do> {
        self.out.drain(..).collect()
    }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
