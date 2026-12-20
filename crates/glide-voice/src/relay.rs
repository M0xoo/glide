//! Whose words go out: Apple's helper is always the ear (levels, when a turn ends, the words as
//! they come), and Claude Code's dictation, when it's on, has the last word on what was said.
//!
//! This is only the decisions, as a state machine without clocks, threads or processes:
//! [`Relay`] takes what happened and answers with what to do ([`Do`]). `claude.rs` runs it.
//!
//! - Claude's mic opens at the first sound and closes when the turn ends, or when the sound
//!   turns out to have no words in it. A quiet room is never sent anywhere.
//! - A turn's final words wait for Claude's, a moment at most. If they don't come, or don't
//!   look like the same sentence, Apple's go out: nothing said is ever lost.
//! - They're asked for a little before a pause ends the turn ([`Relay::soon`]), so they're there
//!   when it does. If more was said after all, Claude's are missing it: Apple's go out.
//! - A turn of one or two words ("stop", "yes", "open Chrome") goes out as Apple heard it, at
//!   once: Claude Code doesn't submit fewer than three.

use crate::VoiceEvent;
use std::collections::VecDeque;

/// Sound this loud opens Claude's mic: just under what counts as the user talking, so it's
/// open for the first syllable. (A quiet room is 0.0002–0.0006.)
const WAKE: f32 = 0.004;
/// Quiet for this long, and the next sound is a new one.
const QUIET_MS: u64 = 600;
/// A sound older than this can't be caught from its start any more: that turn is Apple's.
const ONSET_MS: u64 = 300;
/// No words in it, and quiet for this long: it wasn't speech.
const NOT_SPEECH_MS: u64 = 1_500;
/// No words in it after this long, however loud: a noisy room.
const NOISE_MS: u64 = 20_000;
/// Claude's words come 220–430 ms after they're asked for; later than this, Apple's go.
const ANSWER_MS: u64 = 1_200;
/// Claude Code leaves a short dictation in its prompt, unsent: Return sends it. By now one it
/// sends by itself is in. (On an empty prompt Return does nothing.)
const RETURN_MS: u64 = 500;
/// This many turns in a row without an answer: leave it for now.
const GIVE_UP_AFTER: u8 = 3;
/// Fewer words than this aren't submitted by Claude Code.
const MIN_WORDS: usize = 3;
/// After a key that empties the prompt, this long before the next recording can start.
const SETTLE_MS: u64 = 150;
/// A Return that crossed Claude Code's own sending sends the text twice, and the second one is
/// put back after the prompt was emptied: empty it again this much later.
const AGAIN_MS: u64 = 500;
/// The prompt comes back once the hook has blocked it; without a sign of that, clear it anyway.
const BLOCK_MS: u64 = 500;
/// Starting, Claude Code has drawn what it will once its screen has been still this long.
const STILL_MS: u64 = 600;
const BOOT_MS: u64 = 20_000;
/// The first recording has to show up on screen within this long.
const PROBE_MS: u64 = 2_500;

/// Claude Code's key to start a recording, and to end it and send.
pub const TAP: &str = " ";
/// Drop the recording.
const ESC: &str = "\x1b";
/// Empty the prompt.
const CLEAR: &str = "\x15";
const DOWN: &str = "\x1b[B";
const ENTER: &str = "\r";

#[derive(Debug, PartialEq)]
pub enum Do {
    Emit(VoiceEvent),
    /// Type this into Claude Code.
    Keys(&'static str),
    /// Claude's dictation doesn't work here now: end its process.
    GiveUp(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Rec {
    /// No Claude Code: every turn is Apple's.
    Off,
    Boot { since: u64 },
    /// Up; the first recording is tried for real, as soon as the mic is wanted.
    Up,
    Probe { since: u64 },
    Idle,
    /// `on`: Claude Code showed that it's recording. With text left in its prompt it doesn't
    /// (Space is a space then), and what it would send is something said before.
    Recording { since: u64, on: bool },
    /// Asked for the words. `returned`: Return was pressed for them too.
    Sending { since: u64, returned: bool },
    /// The words came; the blocked prompt is about to be put back.
    Blocked { since: u64, returned: bool },
    /// A recording was dropped: its prompt is emptied at `at`.
    Dropped { at: u64 },
    Settling { until: u64 },
}

/// One utterance as Apple hears it.
#[derive(Debug, Default)]
struct Turn {
    u: u64,
    /// Claude has recorded it from its first sound, so its final words are held for Claude's.
    held: bool,
    finals: Vec<VoiceEvent>,
    settled: String,
    guess: String,
    any_words: bool,
    ask: Ask,
    /// Claude's recording ended `.0` words into it: more than that said, and it's missing some.
    asked_at: Option<(usize, u64)>,
}

/// Claude's words for a turn.
#[derive(Debug, Default, PartialEq)]
enum Ask {
    /// Not asked for, or there won't be any.
    #[default]
    No,
    Waiting,
    /// Claude Code never started recording.
    NotRecorded,
    Got(String),
}

impl Turn {
    fn text(&self) -> String {
        [self.settled.trim(), self.guess.trim()].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join(" ")
    }
}

#[derive(Debug)]
struct Pending {
    turn: Turn,
    asked: u64,
    /// Apple has delivered everything.
    ended: Option<u64>,
}

#[derive(Debug)]
pub struct Relay {
    rec: Rec,
    live: Option<Turn>,
    pending: Option<Pending>,
    last_loud: u64,
    loud_since: u64,
    /// What Claude Code drew since the last key, without blanks.
    screen: String,
    drawn_at: u64,
    failures: u8,
    out: VecDeque<Do>,
}

impl Default for Relay {
    fn default() -> Self {
        Self { rec: Rec::Off, live: None, pending: None, last_loud: 0, loud_since: 0, screen: String::new(), drawn_at: 0, failures: 0, out: VecDeque::new() }
    }
}

impl Relay {
    pub fn is_off(&self) -> bool {
        self.rec == Rec::Off
    }

    /// The mic is open (an utterance is taking the audio).
    pub fn listening(&self) -> bool {
        self.live.is_some()
    }

    /// Nothing to do until something happens: no need to wake up for the time.
    pub fn waits(&self) -> bool {
        self.pending.is_none() && matches!(self.rec, Rec::Off | Rec::Idle) || self.rec == Rec::Up && !self.listening()
    }

    /// Claude Code was started.
    pub fn started(&mut self, now: u64) {
        self.screen.clear();
        self.drawn_at = now;
        self.failures = 0;
        self.rec = Rec::Boot { since: now };
    }

    /// Claude Code is gone (it ended, or another provider was picked).
    pub fn gone(&mut self, now: u64) -> Vec<Do> {
        self.rec = Rec::Off;
        self.answer(None, now);
        self.take()
    }

    /// Something else hears the user from now on: what was held goes out as Apple heard it.
    pub fn let_go(&mut self) -> Vec<Do> {
        self.rec = Rec::Off;
        self.flush();
        if let Some(t) = self.live.take() {
            t.finals.into_iter().for_each(|f| self.emit(f));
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
                self.emit(VoiceEvent::Listening { u });
            }
            VoiceEvent::Level(rms) => {
                self.emit(VoiceEvent::Level(rms));
                if rms > WAKE {
                    if now.saturating_sub(self.last_loud) > QUIET_MS {
                        self.loud_since = now;
                    }
                    self.last_loud = now;
                }
            }
            VoiceEvent::Partial { u, ref text, loudness } => match self.turn(u) {
                Some(t) => {
                    t.guess = text.clone();
                    t.any_words |= words(text) > 0;
                    if !t.held {
                        self.emit(ev);
                    } else if self.is_live(u) {
                        self.show(loudness);
                    }
                }
                None => self.emit(ev),
            },
            VoiceEvent::Final { u, ref text, loudness, .. } => match self.turn(u) {
                Some(t) => {
                    // Settled words come in pieces, all at once, in the pause that ends a turn. The
                    // rest of the guess stays until they're all in: words that went away and came
                    // back would read as the user still talking, and the pause would start over.
                    let rest = t.guess.split_whitespace().skip(text.split_whitespace().count()).collect::<Vec<_>>().join(" ");
                    t.settled = format!("{} {}", t.settled.trim(), text.trim());
                    t.guess = if t.held { rest } else { String::new() };
                    t.any_words |= words(text) > 0;
                    if !t.held {
                        self.emit(ev);
                    } else {
                        t.finals.push(ev);
                        if self.is_live(u) {
                            self.show(loudness);
                        }
                    }
                }
                None => self.emit(ev),
            },
            VoiceEvent::Ended { u, finalize_ms } => {
                if let Some(p) = self.pending.as_mut().filter(|p| p.turn.u == u) {
                    p.ended = Some(finalize_ms);
                    self.deliver(now);
                } else if self.is_live(u) {
                    // Ended without being asked to: there's nobody to wait for.
                    self.close_live(false, now);
                    if let Some(p) = &mut self.pending {
                        p.ended = Some(finalize_ms);
                    }
                    if self.pending.is_some() {
                        self.deliver(now);
                    } else {
                        self.emit(VoiceEvent::Ended { u, finalize_ms });
                    }
                } else {
                    self.emit(VoiceEvent::Ended { u, finalize_ms });
                }
            }
            VoiceEvent::Cancelled { .. } | VoiceEvent::Error { .. } | VoiceEvent::Exited => {
                self.live = None;
                // A turn settling still goes out as Apple heard it (its `Ended` may yet come).
                if !matches!(ev, VoiceEvent::Cancelled { .. }) {
                    self.flush();
                }
                self.drop_recording(now);
                self.emit(ev);
            }
            other => self.emit(other),
        }
        self.time(now)
    }

    /// Unless more is said right now, Glide is about to end the utterance.
    pub fn soon(&mut self, now: u64) -> Vec<Do> {
        self.ask(now);
        self.time(now)
    }

    /// Glide ends the utterance (its words are wanted).
    pub fn cut(&mut self, now: u64) -> Vec<Do> {
        self.close_live(true, now);
        self.time(now)
    }

    /// Glide throws the utterance away.
    pub fn cancelled(&mut self, now: u64) -> Vec<Do> {
        self.live = None;
        self.drop_recording(now);
        self.time(now)
    }

    /// The words Claude Code was about to send.
    pub fn heard_by_claude(&mut self, text: &str, now: u64) -> Vec<Do> {
        // Not asked for (any more): too late, or it stopped by itself. Its prompt still has to
        // be emptied.
        let returned = match self.rec {
            Rec::Sending { returned, .. } => returned,
            // One nobody asked for may be a second sending.
            _ => true,
        };
        if matches!(self.rec, Rec::Sending { .. }) {
            self.failures = 0;
            self.answer(Some(text.trim().to_string()), now);
        }
        if self.rec != Rec::Off {
            self.rec = Rec::Blocked { since: now, returned };
        }
        self.time(now)
    }

    /// Claude Code drew this (plain text).
    pub fn drew(&mut self, text: &str, now: u64) -> Vec<Do> {
        self.screen.extend(text.chars().filter(|c| !c.is_whitespace()));
        if self.screen.len() > 8_000 {
            let cut = self.screen.char_indices().map(|(i, _)| i).find(|i| *i >= self.screen.len() - 4_000).unwrap_or(0);
            self.screen.drain(..cut);
        }
        self.drawn_at = now;
        if let Rec::Recording { on, .. } = &mut self.rec {
            *on |= self.screen.contains("REC");
        }
        self.time(now)
    }

    /// Time passed.
    pub fn time(&mut self, now: u64) -> Vec<Do> {
        let wordless = self.live.as_ref().is_none_or(|t| !t.any_words);
        match self.rec {
            Rec::Off => {}
            Rec::Boot { since } => self.boot(since, now),
            Rec::Up if self.listening() => {
                self.keys(TAP);
                self.rec = Rec::Probe { since: now };
            }
            Rec::Probe { since } => {
                if self.screen.contains("REC") {
                    self.drop_keys(now);
                } else if now.saturating_sub(since) > PROBE_MS {
                    self.give_up("Claude Code's dictation isn't available on this account");
                }
            }
            Rec::Idle => {
                let fresh = now.saturating_sub(self.loud_since) <= ONSET_MS && now.saturating_sub(self.last_loud) <= ONSET_MS && self.last_loud != 0;
                if fresh && wordless {
                    if let Some(t) = &mut self.live {
                        t.held = true;
                        self.keys(TAP);
                        self.rec = Rec::Recording { since: now, on: false };
                    }
                }
            }
            Rec::Recording { since, .. } => {
                let quiet = now.saturating_sub(self.last_loud) > NOT_SPEECH_MS;
                if wordless && (quiet || now.saturating_sub(since) > NOISE_MS) {
                    if let Some(t) = &mut self.live {
                        t.held = false;
                    }
                    self.drop_keys(now);
                }
            }
            Rec::Sending { since, .. } if now.saturating_sub(since) > ANSWER_MS => {
                self.failures += 1;
                self.answer(None, now);
                if self.failures >= GIVE_UP_AFTER {
                    self.give_up("Claude Code's dictation stopped answering");
                } else {
                    self.drop_keys(now);
                }
            }
            Rec::Sending { since, returned: false } if now.saturating_sub(since) > RETURN_MS => {
                self.keys(ENTER);
                self.rec = Rec::Sending { since, returned: true };
            }
            Rec::Blocked { since, returned } if self.screen.contains("blocked") || now.saturating_sub(since) > BLOCK_MS => {
                self.keys(CLEAR);
                self.rec = if returned { Rec::Dropped { at: now + AGAIN_MS } } else { Rec::Settling { until: now + SETTLE_MS } };
            }
            Rec::Dropped { at } if now >= at => {
                self.keys(CLEAR);
                self.rec = Rec::Settling { until: now + SETTLE_MS };
            }
            Rec::Settling { until } if now >= until => self.rec = Rec::Idle,
            _ => {}
        }
        self.take()
    }

    /// Get past the folder-trust question (the folder is Glide's own, and empty) to the prompt.
    /// Only once the screen is still: a key pressed while it's being drawn gets lost. Return is
    /// pressed on "Yes" alone.
    fn boot(&mut self, since: u64, now: u64) {
        if now.saturating_sub(self.drawn_at) > STILL_MS {
            if let Some((_, at)) = self.screen.rsplit_once('❯') {
                if at.starts_with("Yes,Itrust") {
                    self.keys(ENTER);
                } else if at.contains("Yes,Itrust") || at.starts_with("No,exit") {
                    self.keys(DOWN);
                } else {
                    self.rec = Rec::Up;
                    return;
                }
            }
        }
        if now.saturating_sub(since) > BOOT_MS {
            self.give_up("Claude Code didn't start");
        }
    }

    /// The live turn is over. `ask`: for Claude's words, if it has them.
    fn close_live(&mut self, ask: bool, now: u64) {
        let Some(turn) = self.live.take() else { return };
        if !turn.held {
            self.drop_recording(now);
            return;
        }
        // Only one turn settles at a time; a second one ends the wait for the first.
        if self.pending.is_some() {
            self.answer(None, now);
            self.flush();
        }
        self.live = Some(turn);
        if ask {
            self.ask(now);
        }
        self.drop_recording(now);
        let Some(mut turn) = self.live.take() else { return };
        // More was said after the recording ended. (A recount of the same words isn't more: there
        // was no sound.)
        if turn.asked_at.is_some_and(|(n, at)| words(&turn.text()) > n && self.last_loud > at) {
            turn.ask = Ask::No;
        }
        self.pending = Some(Pending { turn, asked: now, ended: None });
    }

    /// End Claude's recording of the live turn and ask for its words, if it's worth it.
    fn ask(&mut self, now: u64) {
        let Rec::Recording { on, .. } = self.rec else { return };
        let Some(t) = self.live.as_mut().filter(|t| t.held) else { return };
        let said = words(&t.text());
        if said < MIN_WORDS {
            return;
        }
        if !on {
            t.ask = Ask::NotRecorded;
            self.failures += 1;
            if self.failures >= GIVE_UP_AFTER {
                self.give_up("Claude Code's dictation stopped recording");
            } else {
                // Empties the prompt too, so the next turn is recorded.
                self.drop_keys(now);
            }
            return;
        }
        (t.ask, t.asked_at) = (Ask::Waiting, Some((said, now)));
        self.keys(TAP);
        self.rec = Rec::Sending { since: now, returned: false };
    }

    /// Claude's answer (`None`: there won't be one), for the turn that waits for it.
    fn answer(&mut self, text: Option<String>, now: u64) {
        let turns = self.pending.as_mut().map(|p| &mut p.turn).into_iter().chain(self.live.as_mut());
        if let Some(t) = turns.into_iter().find(|t| t.ask == Ask::Waiting) {
            t.ask = text.map_or(Ask::No, Ask::Got);
        }
        self.deliver(now);
    }

    /// Send the settling turn once both have said all they will.
    fn deliver(&mut self, now: u64) {
        let ready = self.pending.as_ref().is_some_and(|p| p.turn.ask != Ask::Waiting && p.ended.is_some());
        if !ready {
            return;
        }
        let Some(p) = self.pending.take() else { return };
        // Everything is settled by now (what's left of a guess was counted differently).
        let (u, apple) = (p.turn.u, if p.turn.finals.is_empty() { p.turn.text() } else { p.turn.settled.trim().to_string() });
        match p.turn.ask {
            Ask::Got(text) if same_sentence(&apple, &text) => {
                let text = with_its_start(&apple, text);
                let ms = now.saturating_sub(p.asked);
                self.emit(VoiceEvent::Source(format!("claude, {ms} ms")));
                // Apple's readings stay on as the others: one may have a name Glide knows.
                let mut alts = vec![apple];
                if let [VoiceEvent::Final { alts: more, .. }] = p.turn.finals.as_slice() {
                    alts.extend(more.iter().cloned());
                }
                alts.retain(|a| !a.is_empty() && *a != text);
                self.emit(VoiceEvent::Final { u, text, loudness: None, alts, words: vec![] });
            }
            ask => {
                let why = match (ask, p.turn.asked_at) {
                    (Ask::Got(_), _) => "Claude heard something else",
                    (Ask::NotRecorded, _) => "Claude wasn't recording",
                    (_, Some(_)) => "no answer from Claude",
                    _ => "too short for Claude",
                };
                self.emit(VoiceEvent::Source(format!("apple: {why}")));
                p.turn.finals.into_iter().for_each(|f| self.emit(f));
            }
        }
        self.emit(VoiceEvent::Ended { u, finalize_ms: now.saturating_sub(p.asked).max(p.ended.unwrap_or(0)) });
    }

    /// Send the settling turn now, whatever is still missing (another one is coming).
    fn flush(&mut self) {
        let Some(p) = self.pending.take() else { return };
        let u = p.turn.u;
        p.turn.finals.into_iter().for_each(|f| self.emit(f));
        // What Apple still adds to it passes straight through, its `Ended` too.
        if let Some(finalize_ms) = p.ended {
            self.emit(VoiceEvent::Ended { u, finalize_ms });
        }
    }

    fn drop_recording(&mut self, now: u64) {
        if matches!(self.rec, Rec::Recording { .. }) {
            self.drop_keys(now);
        }
    }

    fn drop_keys(&mut self, now: u64) {
        self.keys(ESC);
        // Apart from the next key, or a terminal reads the two as one (⌥-key).
        self.rec = Rec::Dropped { at: now + SETTLE_MS };
    }

    fn give_up(&mut self, why: &'static str) {
        self.rec = Rec::Off;
        self.out.push_back(Do::GiveUp(why));
    }

    /// The held live turn's words so far, as one guess.
    fn show(&mut self, loudness: Option<crate::Loudness>) {
        if let Some((u, text)) = self.live.as_ref().map(|t| (t.u, t.text())) {
            self.emit(VoiceEvent::Partial { u, text, loudness });
        }
    }

    fn is_live(&self, u: u64) -> bool {
        self.live.as_ref().is_some_and(|t| t.u == u)
    }

    fn turn(&mut self, u: u64) -> Option<&mut Turn> {
        let pending = self.pending.as_mut().map(|p| &mut p.turn);
        self.live.as_mut().into_iter().chain(pending).find(|t| t.u == u)
    }

    fn emit(&mut self, ev: VoiceEvent) {
        self.out.push_back(Do::Emit(ev));
    }

    fn keys(&mut self, k: &'static str) {
        self.screen.clear();
        self.out.push_back(Do::Keys(k));
    }

    fn take(&mut self) -> Vec<Do> {
        self.out.drain(..).collect()
    }
}

pub(crate) fn words(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// Whether the two heard the same thing said. Not when Claude's has much more in it (it hears
/// what the Mac itself plays; Apple's has that taken out) or is missing its start or a good part.
pub(crate) fn same_sentence(apple: &str, claude: &str) -> bool {
    let norm = |t: &str| -> Vec<String> {
        t.split_whitespace().map(|w| w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>()).filter(|w| !w.is_empty()).collect()
    };
    let (a, c) = (norm(apple), norm(claude));
    if a.is_empty() || c.is_empty() {
        return false;
    }
    if c.len() < a.len() && a.ends_with(&c) {
        return false;
    }
    let room = (a.len() * 35 / 100).max(2);
    a.len().abs_diff(c.len()) <= room && in_common(&a, &c) * 3 >= a.len().min(c.len())
}

/// Claude's words, with the first word back if its mic opened just after it: Apple's second and
/// third are Claude's first two ("Go to my…" / "to my…"). A lost "don't" would turn it around.
fn with_its_start(apple: &str, claude: String) -> String {
    let norm = |w: &str| w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let mut a = apple.split_whitespace();
    let (first, next) = (a.next(), [a.next(), a.next()].map(|w| w.map(norm)));
    let mut c = claude.split_whitespace();
    let start = [c.next(), c.next()].map(|w| w.map(norm));
    match first {
        Some(first) if next == start && start.iter().all(Option::is_some) && Some(norm(first)) != start[0] => format!("{first} {claude}"),
        _ => claude,
    }
}

/// Words in both, in the same order (longest common subsequence).
fn in_common(a: &[String], b: &[String]) -> usize {
    let mut row = vec![0; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y { diagonal + 1 } else { above.max(row[j]) };
            diagonal = above;
        }
    }
    row[b.len()]
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
