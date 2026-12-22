//! Voice input as the UI sees it, and the transcript being put together while the user talks.

use crate::pacing::{Pacing, PauseKind};

/// Where voice input is.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum VoiceState {
    /// Not listening (the mic is closed).
    #[default]
    Off,
    /// The mic is open and words are coming in.
    Listening,
    /// The user stopped talking; the last words are being settled before they're sent.
    Finishing,
    /// Voice can't work here (no helper, unsupported Mac, model missing). Shown once, then quiet.
    Unavailable(String),
}

/// What the panel needs to show voice input.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VoiceView {
    pub state: VoiceState,
    /// The user's words so far. Shown in the panel's own input, never echoed on screen.
    pub text: String,
    /// Input level, 0 to 1, to animate the status dot.
    pub level: f32,
    /// The mic is toggled on (each pause sends what was said) rather than held.
    pub hands_free: bool,
    /// macOS refused the microphone.
    pub mic_blocked: bool,
    /// Sound is coming in right now: shown at once, before any words are recognized.
    pub speaking: bool,
    /// Where Glide is already going while they talk ("Wisp"): a place it knows by name, never
    /// their words. Empty: nothing started, or nothing it can name.
    pub going_to: String,
}

impl VoiceView {
    pub fn is_listening(&self) -> bool {
        matches!(self.state, VoiceState::Listening | VoiceState::Finishing)
    }
}

/// Hands-free: how long a pause (ms) ends the user's turn, given what they've said so far.
/// People pause mid-thought ("open Safari and… search for flights"); a fixed short pause cuts
/// them off and Glide acts on half an instruction. So the wait depends on how finished the
/// words sound:
/// - a quick command ("stop", "yes", "continue"): short; it's complete as said;
/// - a finished sentence (ends in . ! ?): fairly short;
/// - trailing off ("and", "to", "the", "um", a comma): long; more is coming;
/// - anything else (no punctuation yet, the recognizer still catching up): in between.
pub fn turn_ends_after_ms(text: &str) -> u64 {
    turn_ends_after_ms_with(text, false)
}

/// [`turn_ends_after_ms`], knowing whether arrow keys are in play (a lone "right" is then a move).
pub fn turn_ends_after_ms_with(text: &str, arrows_in_play: bool) -> u64 {
    turn_ends_after_ms_paced(text, arrows_in_play, &Pacing::default())
}

/// [`turn_ends_after_ms_with`], with the waits that fit this user ([`crate::pacing`]).
pub fn turn_ends_after_ms_paced(text: &str, arrows_in_play: bool, pacing: &Pacing) -> u64 {
    match pause_kind(text, arrows_in_play) {
        Pause::Command => COMMAND_MS,
        Pause::Arrow => ARROW_MS,
        Pause::Learned(kind) => pacing.for_kind(kind),
    }
}

/// What the words sound like at a pause, for how long it takes to end the turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pause {
    /// A quick command ("stop", "yes"): complete as said.
    Command,
    /// "down", "right, arrow": a key to press.
    Arrow,
    /// Words whose wait is learned from how the user pauses.
    Learned(PauseKind),
}

/// How finished `text` sounds (nothing said yet trails: more is coming).
pub fn pause_kind(text: &str, arrows_in_play: bool) -> Pause {
    let text = text.trim();
    let last = text.split_whitespace().last().unwrap_or_default();
    let bare = last.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase();
    if text.is_empty() {
        return Pause::Learned(PauseKind::Trailing);
    }
    let ctx = crate::IntentContext { review_open: true, paused: true, busy: true };
    if !matches!(crate::classify(text, ctx), crate::Command::Message(_)) {
        return Pause::Command;
    }
    // "Close this tab, please": said to the end. "Please…" alone leads into something.
    if bare == "please" {
        let rest = text[..text.len() - last.len()].trim_end().trim_end_matches(',');
        if rest.split_whitespace().count() >= 2 {
            let mark = last.trim_start_matches(char::is_alphanumeric);
            return pause_kind(&format!("{rest}{mark}"), arrows_in_play);
        }
    }
    if text.ends_with([',', ';', ':', '-', '–', '—']) || text.ends_with("...") || text.ends_with('…') || TRAILING.contains(&bare.as_str()) {
        return Pause::Learned(PauseKind::Trailing);
    }
    // "down", "right, arrow": a key to press, complete as said, and in a game every
    // moment counts. Said on, "down… and open Mail", the rest is its own turn.
    if crate::arrows_meant(text, arrows_in_play) {
        return Pause::Arrow;
    }
    if text.ends_with(['.', '!', '?']) {
        return Pause::Learned(PauseKind::Sentence);
    }
    Pause::Learned(PauseKind::Open)
}

const ARROW_MS: u64 = 450;
const COMMAND_MS: u64 = 700;

/// Pieces joined by spaces, punctuation a piece opens with kept on the words before it. Asked to
/// settle at a pause the user then talks on from, the recognizer ends the piece ("look up the.")
/// and opens the next with the same stop (". Weather in Lisbon."): one stop, not two.
fn join_pieces(parts: &[&str]) -> String {
    const MARKS: [char; 7] = ['.', ',', ';', ':', '!', '?', '…'];
    let mut out = String::new();
    for part in parts {
        let words = part.trim_start_matches(MARKS);
        let marks = &part[..part.len() - words.len()];
        if !marks.is_empty() && !out.is_empty() && !out.ends_with(MARKS) {
            out.push_str(marks);
        }
        let words = words.trim_start();
        if words.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(words);
    }
    out
}

/// Words a thought doesn't end on: joins, prepositions, articles, fillers, lead-ins.
const TRAILING: &[&str] = &[
    "and", "but", "or", "so", "then", "also", "plus", "because", "cause", "if", "when", "while", "that", "which", "who", "where", "to", "the",
    "a", "an", "of", "for", "with", "in", "on", "at", "from", "into", "about", "by", "my", "your", "our", "their", "his", "her", "its", "this",
    "these", "those", "some", "um", "uh", "uhm", "er", "erm", "hmm", "like", "actually", "basically", "maybe", "please", "okay", "ok",
    "well", "hey", "glide", "i", "i'm", "we", "you", "it's", "is", "are", "was", "be", "can", "could", "should", "would", "will", "want",
    "need", "let's", "just", "than", "as", "not",
];

/// Settled words plus the volatile tail the recognizer may still revise. Each settled piece
/// keeps the recognizer's other readings of it, for [`crate::vocab::correct`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transcript {
    /// Settled pieces in order, each as its readings (the recognizer's choice first).
    settled: Vec<Vec<String>>,
    volatile: String,
}

impl Transcript {
    /// The recognizer's current guess for the words after the settled ones (replaces the last).
    pub fn guess(&mut self, text: &str) {
        self.volatile = text.trim().to_string();
    }

    /// Words the recognizer won't change any more.
    pub fn settle(&mut self, text: &str) {
        self.settle_with(text, &[]);
    }

    /// Settled words and the recognizer's other readings of them.
    pub fn settle_with(&mut self, text: &str, alternatives: &[String]) {
        let text = text.trim();
        if !text.is_empty() {
            let mut readings = vec![text.to_string()];
            readings.extend(alternatives.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty() && a != text));
            self.settled.push(readings);
        }
        self.volatile.clear();
    }

    pub fn text(&self) -> String {
        self.reading(None)
    }

    /// The whole text, best readings first: as recognized, then with each settled piece read
    /// its other ways in turn.
    pub fn readings(&self) -> Vec<String> {
        let mut out = vec![self.text()];
        for (i, piece) in self.settled.iter().enumerate() {
            for alt in 1..piece.len() {
                out.push(self.reading(Some((i, alt))));
            }
        }
        out
    }

    /// The text with piece `swap.0` read its `swap.1`-th way.
    fn reading(&self, swap: Option<(usize, usize)>) -> String {
        let mut parts: Vec<&str> = self.settled.iter().enumerate().map(|(i, p)| match swap {
            Some((j, alt)) if j == i => p[alt].as_str(),
            _ => p[0].as_str(),
        }).collect();
        if !self.volatile.is_empty() {
            parts.push(&self.volatile);
        }
        join_pieces(&parts)
    }

    /// How many settled pieces there are.
    pub fn pieces(&self) -> usize {
        self.settled.len()
    }

    /// What came after the first `n` settled pieces: the words not yet accounted for.
    pub fn after(&self, n: usize) -> Transcript {
        self.except(std::slice::from_ref(&(0..n)))
    }

    /// The words without the settled pieces in `covered` (ranges of piece indexes).
    pub fn except(&self, covered: &[std::ops::Range<usize>]) -> Transcript {
        let settled = self.settled.iter().enumerate().filter(|(i, _)| !covered.iter().any(|r| r.contains(i))).map(|(_, p)| p.clone()).collect();
        Transcript { settled, volatile: self.volatile.clone() }
    }

    /// `other`'s words after these, its pieces kept as they are (its unsettled tail as one more).
    pub fn append(&mut self, other: Transcript) {
        self.volatile.clear();
        self.settled.extend(other.settled);
        if !other.volatile.is_empty() {
            self.settled.push(vec![other.volatile]);
        }
    }

    /// Words, all of them settled (nothing the recognizer may still revise).
    pub fn is_settled(&self) -> bool {
        !self.settled.is_empty() && self.volatile.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.settled.is_empty() && self.volatile.is_empty()
    }

    /// Everything said, leaving the transcript empty for the next utterance.
    pub fn take(&mut self) -> String {
        let t = self.text();
        *self = Self::default();
        t
    }

    /// Every reading of everything said (see [`Transcript::readings`]), leaving it empty.
    pub fn take_readings(&mut self) -> Vec<String> {
        let r = self.readings();
        *self = Self::default();
        r
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_stop_the_recognizer_opens_the_next_piece_with_is_said_once() {
        let mut t = Transcript::default();
        for piece in ["Open Safari and look up the.", ". Weather", " in", " Lisbon."] {
            t.settle(piece);
        }
        assert_eq!(t.text(), "Open Safari and look up the. Weather in Lisbon.");
        let mut t = Transcript::default();
        t.settle("look up the");
        t.settle(", weather");
        t.guess("...");
        assert_eq!(t.text(), "look up the, weather...", "a trailing guess stays on the words: more is coming");
    }

    use super::*;

    #[test]
    fn guesses_replace_each_other_and_settled_words_stay() {
        let mut t = Transcript::default();
        t.guess("open");
        t.guess("open safari");
        assert_eq!(t.text(), "open safari");
        t.settle("Open Safari.");
        t.guess("and search");
        assert_eq!(t.text(), "Open Safari. and search");
        t.settle("And search for Porto.");
        assert_eq!(t.take(), "Open Safari. And search for Porto.");
        assert!(t.is_empty());
    }

    #[test]
    fn what_came_after_some_pieces_keeps_its_own_readings() {
        let mut t = Transcript::default();
        t.settle_with("Open Mail.", &["Open the mule.".into()]);
        t.settle_with("Click Pull requests.", &["Click pull request.".into()]);
        t.guess("then");
        let rest = t.after(1);
        assert_eq!(rest.readings(), vec!["Click Pull requests. then", "Click pull request. then"]);
        assert_eq!(t.after(5).text(), "then", "past the settled pieces: only the tail");
        let mut closing = Transcript::default();
        closing.settle("Stop.");
        closing.append(t);
        assert_eq!(closing.pieces(), 4, "the tail joins as a piece of its own");
        assert_eq!(closing.after(2).text(), "Click Pull requests. then");
        assert_eq!(closing.except(&[0..1, 2..3]).text(), "Open Mail. then", "two sentences that went early");
    }

    #[test]
    fn readings_swap_one_piece_at_a_time() {
        let mut t = Transcript::default();
        t.settle_with("Launch Sigma.", &["Launch Figma.".into(), "Launch Sigma.".into()]);
        t.settle_with("Then the inbox.", &[]);
        assert_eq!(t.readings(), ["Launch Sigma. Then the inbox.", "Launch Figma. Then the inbox."]);
        assert_eq!(t.take_readings().len(), 2);
        assert!(t.is_empty());
    }

    #[test]
    fn blank_results_add_nothing() {
        let mut t = Transcript::default();
        t.settle("  ");
        t.guess("");
        assert!(t.is_empty());
        assert_eq!(t.take(), "");
    }
}

#[cfg(test)]
mod turn_tests {
    use super::turn_ends_after_ms as wait;

    #[test]
    fn trailing_off_waits_longest() {
        for t in ["Open Safari and", "search for flights to", "um", "Book the,", "send it to my", "okay so", "Hey Glide", "I want to…"] {
            assert_eq!(wait(t), 2_800, "{t}");
        }
    }

    #[test]
    fn finished_sentences_and_commands_end_sooner() {
        assert_eq!(wait("stop"), 700);
        assert_eq!(wait("Yes."), 700);
        assert_eq!(wait("Okay."), 700, "a yes-word, not a lead-in");
        assert_eq!(wait("Yes please."), 700);
        assert_eq!(wait("Close this tab, please."), 1_100, "please ends it");
        assert_eq!(wait("open the second note please"), 1_700);
        assert_eq!(wait("Remove, please"), 2_800, "or leads into the rest");
        assert_eq!(wait("open Safari and please"), 2_800);
        assert_eq!(wait("Open Safari and search for the weather."), 1_100);
        assert_eq!(wait("What's on my calendar today?"), 1_100);
        assert_eq!(wait("open safari"), 1_700, "no punctuation yet: the recognizer may still be catching up");
        assert_eq!(wait("down"), 450, "an arrow key");
        assert_eq!(wait("Right, arrow"), 450);
        assert_eq!(wait("down and"), 2_800, "more is coming");
        assert_eq!(wait("Right."), 1_100, "also agreement, or \u{201c}Right, so…\u{201d}: no hurry");
    }

    #[test]
    fn longer_waits_for_less_finished_words() {
        assert!(wait("stop") < wait("Open Safari.") && wait("Open Safari.") < wait("open safari") && wait("open safari") < wait("open safari and"));
    }
}
