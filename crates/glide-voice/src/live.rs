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
/// Codex's words kept for turns to take, at most.
const KEPT_WORDS: usize = 200;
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
    /// The user's voice was in it, not only someone's across the room, from `talk_at` on.
    talking: bool,
    talk_at: u64,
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
    /// Codex's words not yet spoken for (from its whole turns), and when each came.
    heard: VecDeque<(String, u64)>,
    /// Its turn under way, and when it reached each word; the first `taken` are spoken for.
    stream: String,
    stream_at: Vec<u64>,
    taken: usize,
    /// Turns that went out before Codex said all of them (as Apple heard them): its next words
    /// may be theirs.
    behind: String,
    /// About how many of their words it hasn't said: where the next turn's likely start.
    unsaid: usize,
    /// Only the last word or so of a turn that went out on Codex's words: it may have put two of
    /// Apple's in one ("Figma"), and if it ends its turn without more, it owes nothing.
    soft: bool,
    /// When Codex last ended a turn of its own.
    done_at: u64,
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
        Self { call: Call::Off, live: None, pending: None, kept: VecDeque::new(), last_talk: 0, heard: VecDeque::new(), stream: String::new(), stream_at: vec![], taken: 0, behind: String::new(), unsaid: 0, soft: false, done_at: 0, done: false, word_at: 0, failures: 0, why_off: None, out: VecDeque::new() }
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
        self.flush(0);
        self.forget();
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
                // Said again for the same one (Glide asked to start while it listened): it goes on.
                if self.live.as_ref().is_none_or(|t| t.u != u) {
                    self.live = Some(Turn { u, ..Default::default() });
                }
                self.emit(ev);
            }
            VoiceEvent::Level(rms) => {
                if rms > TALKING {
                    self.last_talk = now;
                    if let Some(t) = self.live.as_mut().filter(|t| !t.talking) {
                        (t.talking, t.talk_at) = (true, now);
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
                // A turn settling still goes out (its `Ended` may yet come, after an error).
                self.flush(now);
                self.live = None;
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
        if let Some(t) = self.live.take().filter(|t| t.held) {
            self.spend(&t.text(), t.talk_at, now);
        }
        self.time(now)
    }

    /// More of what Codex is hearing the user say.
    pub fn heard_by_codex(&mut self, more: &str, now: u64) -> Vec<Do> {
        self.stream.push_str(more);
        let n = tokens(&self.stream).len();
        while self.stream_at.len() < n {
            self.stream_at.push(now);
        }
        (self.done, self.word_at) = (false, now);
        self.time(now)
    }

    /// The whole of its turn, once Codex thinks the user is done.
    pub fn codex_done(&mut self, text: &str, now: u64) -> Vec<Do> {
        // Its first `taken` words are spoken for: by number, as it may put them differently now
        // ("set the" / "Set the").
        let at = |i: usize| self.stream_at.get(i).copied().unwrap_or(now);
        let more: Vec<(String, u64)> = tokens(text).into_iter().enumerate().skip(self.taken).map(|(i, w)| (w.to_string(), at(i))).collect();
        if more.is_empty() && self.soft {
            (self.behind, self.unsaid, self.soft) = (String::new(), 0, false);
        }
        self.heard.extend(more);
        // Words no turn took for this long are of none (a video played near the mic).
        while self.heard.len() > KEPT_WORDS {
            self.heard.pop_front();
        }
        (self.stream, self.stream_at, self.taken, self.word_at) = (String::new(), vec![], 0, now);
        (self.done, self.done_at) = (!self.heard.is_empty(), now);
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
        if !self.live.as_ref().is_some_and(|t| t.held) {
            self.live = None;
            return;
        }
        // Only one turn settles at a time; a second one ends the wait for the first (whose words
        // are those Codex said before this one's began).
        self.flush(now);
        let Some(mut t) = self.live.take() else { return };
        t.cut = Some(now);
        self.pending = Some(t);
    }

    /// Codex's words since the last turn went out, and when each came.
    fn codex_words(&self) -> Vec<(String, u64)> {
        let stream = tokens(&self.stream).into_iter().zip(&self.stream_at).skip(self.taken).map(|(w, at)| (w.to_string(), *at));
        self.heard.iter().cloned().chain(stream).collect()
    }

    /// Codex's first word not spoken for is now.
    fn take_word(&mut self) -> bool {
        if self.heard.pop_front().is_some() {
            return true;
        }
        let more = self.taken < tokens(&self.stream).len();
        self.taken += usize::from(more);
        more
    }

    /// Where Apple's sentence (said from `since` on) is among Codex's words: from `i` to `j`.
    ///
    /// - Codex's words may start with the end of a turn gone by: one that went out before Codex
    ///   said all of it (`behind`), or words that came before this turn was said. Those are left
    ///   out, up to Apple's first word. Otherwise Codex's first word is the user's, even one Apple
    ///   missed.
    /// - They may end with the start of the next turn: where Apple's next sentence starts, or the
    ///   first word that came after the user began it.
    /// - Of those, the best starts on Apple's first word, has as many words as Apple's, and leaves
    ///   out the fewest. Only the last few words are looked at: older ones are of turns gone by.
    fn fit(&self, apple: &str, since: u64, heard: &[(String, u64)]) -> Option<(usize, usize)> {
        let bare = |w: &str| w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
        let first = |text: &str| tokens(text).first().map(|w| bare(w));
        let live = self.live.as_ref().filter(|t| t.talking);
        let next = live.map(Turn::text).and_then(|t| first(&t));
        let next_at = live.and_then(|t| heard.iter().position(|(_, at)| *at > t.talk_at));
        let (start, n) = (first(apple), words(apple));
        let last = tokens(apple).last().map(|w| bare(w));
        let before = heard.iter().take_while(|(_, at)| *at < since).count();
        let text = |i: usize, j: usize| heard[i..j].iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>().join(" ");
        // Where the words owed to turns gone by end, as far as is known: after as many as Codex
        // hadn't said, or after the ones that make their sentence.
        let behind = !self.behind.is_empty();
        let owed_end = match self.unsaid {
            _ if !behind => None,
            n if n > 0 => Some(n),
            _ => (1..=heard.len()).filter(|&i| same_sentence(&self.behind, &text(0, i))).min_by_key(|&i| i.abs_diff(words(&self.behind))),
        };
        let mut best = None;
        for i in heard.len().saturating_sub(2 * n + 8)..heard.len() {
            let on_start = Some(bare(&heard[i].0)) == start;
            let after_owed = Some(i) == owed_end;
            if i > 0 && !(on_start && (behind || i <= before) || after_owed) {
                continue;
            }
            let ends_on_last = |j: usize| Some(bare(&heard[j - 1].0)) == last;
            // Only words that came after the user began the next turn can be its.
            // A word Codex is late with may still be this turn's: Apple's next sentence has begun
            // with it, or at least with its sound (a name: "Saoirse" / "Sir Sean").
            let sounds = |j: usize| next.as_ref().is_some_and(|w| bare(&heard[j].0).chars().next() == w.chars().next());
            let past = |j: usize| live.is_some_and(|t| heard[j].1 > t.talk_at) && sounds(j);
            let ends = (i + 1..heard.len()).filter(|&j| past(j) && (next.is_some() && Some(bare(&heard[j].0)) == next || Some(j) == next_at || ends_on_last(j)));
            for j in ends.chain([heard.len()]) {
                if !same_sentence(apple, &text(i, j)) {
                    continue;
                }
                let key = (!on_start && !after_owed, (j - i).abs_diff(n), !ends_on_last(j), j == heard.len(), i, heard.len() - j);
                if best.as_ref().is_none_or(|(k, _)| key < *k) {
                    best = Some((key, (i, j)));
                }
            }
        }
        best.map(|(_, at)| at)
    }

    /// A turn that went out as Apple heard it (or was thrown away): Codex's words for it are
    /// spoken for. Those that fit its sentence, else those that came until a moment after the
    /// next one's talk began. Its words that come later still are left out of the next turn's by
    /// [`Self::fit`].
    fn spend(&mut self, apple: &str, since: u64, now: u64) {
        let heard = self.codex_words();
        let at = self.fit(apple, since, &heard);
        let used = match at {
            Some((_, j)) => j,
            None => {
                let until = self.live.as_ref().filter(|t| t.talking).map_or(now, |t| t.talk_at + SETTLED_MS);
                heard.iter().take_while(|(_, at)| *at <= until).count()
            }
        };
        for _ in 0..used {
            self.take_word();
        }
        // Without its words, Codex may still say them: they'd come before the next turn's. Not
        // once it has ended its turn on what it heard instead.
        if at.is_some() || self.finished() && used > 0 {
            (self.behind, self.unsaid) = (String::new(), 0);
        } else {
            // What was used went to what was owed first.
            let paid = used.min(self.unsaid);
            self.behind = format!("{} {apple}", self.behind).trim().to_string();
            self.unsaid = self.unsaid - paid + words(apple).saturating_sub(used - paid);
        }
        self.soft = false;
        self.done = false;
    }

    /// Codex ended its turn after the user's last sound: it has said all it heard (not only the
    /// part before a breath).
    fn finished(&self) -> bool {
        self.done && self.done_at >= self.last_talk
    }

    /// Another call: nothing of this one counts.
    fn forget(&mut self) {
        self.heard.clear();
        (self.stream, self.stream_at, self.taken, self.behind, self.unsaid, self.soft, self.done) = (String::new(), vec![], 0, String::new(), 0, false, false);
    }

    /// Send the settling turn once both have said all they will.
    fn deliver(&mut self, now: u64) {
        let Some((cut, finalize)) = self.pending.as_ref().and_then(|t| Some((t.cut?, t.ended?))) else { return };
        let waited = now.saturating_sub(cut);
        let Some(t) = &self.pending else { return };
        let apple = if t.finals.is_empty() { t.text() } else { t.settled.trim().to_string() };
        let heard = self.codex_words();
        let at = self.fit(&apple, t.talk_at, &heard);
        let (i, j) = at.unwrap_or((0, heard.len()));
        let codex = heard[i..j].iter().map(|(w, _)| w.as_str()).collect::<Vec<_>>().join(" ");
        let same = at.is_some();
        let short = words(&apple) < MIN_WORDS;
        // All of it: Codex says so, or it has gone quiet with as many words as Apple. With one
        // fewer ("Figma" for "fig my") its last word may still be coming: that waits longer.
        // Codex is on to the next sentence, or has said nothing new for a while.
        let quiet = j < heard.len() || now.saturating_sub(self.word_at) >= SETTLED_MS;
        let (codex_n, apple_n) = (words(&codex), words(&apple));
        let all = same && (self.finished() || quiet && (waited >= SETTLED_MS && codex_n >= apple_n || waited >= 2 * SETTLED_MS && codex_n + 1 >= apple_n));
        let on = matches!(self.call, Call::Dialing | Call::On);
        if !all && !short && on && waited < ANSWER_MS {
            return;
        }
        let Some(t) = self.pending.take() else { return };
        let u = t.u;
        // Out of time with part of the sentence: Apple has all of it.
        if all {
            self.failures = 0;
            // What came before it was of turns gone by.
            for _ in 0..j {
                self.take_word();
            }
            // A word short and Codex's turn not over: its last may yet come.
            let short = if self.finished() { 0 } else { words(&apple).saturating_sub(words(&codex)) };
            (self.behind, self.unsaid, self.soft) = (if short > 0 { apple.clone() } else { String::new() }, short, short > 0);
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
            self.spend(&apple, t.talk_at, now);
        }
        self.done = false;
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
    fn flush(&mut self, now: u64) {
        let Some(t) = self.pending.take() else { return };
        self.spend(&t.text(), t.talk_at, now);
        t.finals.into_iter().for_each(|f| self.emit(f));
        // What Apple still adds to it passes straight through, its `Ended` too.
        if let Some(finalize_ms) = t.ended {
            self.emit(VoiceEvent::Ended { u: t.u, finalize_ms });
        }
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

/// The words of `text`, one by one, as [`words`] counts them.
fn tokens(text: &str) -> Vec<&str> {
    text.split_whitespace().filter(|w| words(w) > 0).collect()
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
