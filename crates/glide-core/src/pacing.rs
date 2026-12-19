//! How long this user pauses mid-thought, learned from them as they talk (nothing to set up).
//!
//! Hands-free, a pause ends the turn ([`crate::voice::turn_ends_after_ms`]). The waits it uses
//! fit most people, but people differ: one says "open Safari and… search for flights" with a
//! two-second "and…", another never pauses past half a second and waits on Glide for nothing.
//! So every pause the user went on talking after is noted, by what their words sounded like
//! when they paused (a finished sentence, an open one, one trailing off), and each wait becomes
//! what covers nine in ten of their pauses of that kind, plus a margin. A turn cut off (they go
//! on just after it ended) counts three times: being cut off costs more than waiting a little longer.
//! Waits stay within bounds either way, and only move once enough pauses were seen.

use std::collections::VecDeque;

/// How long a pause ends a hands-free turn, by how finished the words sound (ms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pacing {
    /// After a finished sentence ("Open Safari.").
    pub sentence_ms: u64,
    /// After words that aren't finished or trailing ("open Safari"): the recognizer catching up.
    pub open_ms: u64,
    /// After words that trail off ("open Safari and", "um", a comma).
    pub trailing_ms: u64,
}

impl Default for Pacing {
    fn default() -> Self {
        Pacing { sentence_ms: 1_100, open_ms: 1_700, trailing_ms: 2_800 }
    }
}

impl Pacing {
    pub fn for_kind(&self, kind: PauseKind) -> u64 {
        match kind {
            PauseKind::Sentence => self.sentence_ms,
            PauseKind::Open => self.open_ms,
            PauseKind::Trailing => self.trailing_ms,
        }
    }
}

/// What the words sounded like when the user paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseKind {
    Sentence,
    Open,
    Trailing,
}

impl PauseKind {
    const ALL: [PauseKind; 3] = [PauseKind::Sentence, PauseKind::Open, PauseKind::Trailing];

    fn index(self) -> usize {
        self as usize
    }

    fn name(self) -> &'static str {
        match self {
            PauseKind::Sentence => "sentence",
            PauseKind::Open => "open",
            PauseKind::Trailing => "trailing",
        }
    }

    /// The bounds a learned wait stays in: never so short a breath ends the turn, never so long
    /// Glide feels stuck.
    fn bounds(self) -> (u64, u64) {
        match self {
            PauseKind::Sentence => (900, 1_800),
            PauseKind::Open => (1_400, 3_000),
            PauseKind::Trailing => (2_200, 3_500),
        }
    }
}

/// Gaps shorter than this are between words, not a pause.
pub const PAUSE_MIN_MS: u64 = 350;
/// Gaps longer than this are the user doing something else, not thinking.
const PAUSE_MAX_MS: u64 = 6_000;
/// The pauses kept of each kind (the newest: people's habits change).
const KEPT: usize = 120;
/// Pauses of a kind seen before its wait moves from the default.
const ENOUGH: usize = 12;
/// What part of their pauses a wait covers.
const COVERS: f64 = 0.9;
/// Added to that pause: the turn ends this much after their usual longest pause.
const MARGIN_MS: u64 = 350;
/// New pauses noted before they're worth saving.
const SAVE_EVERY: u32 = 5;

/// The pauses the user went on after, newest last, by kind; and the waits they make.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pauses {
    gaps: [VecDeque<u32>; 3],
    unsaved: u32,
    pacing: Option<Pacing>,
}

impl Pauses {
    /// They paused `gap_ms` with words of `kind` so far, then went on with the same thought.
    pub fn note(&mut self, kind: PauseKind, gap_ms: u64) {
        if !(PAUSE_MIN_MS..=PAUSE_MAX_MS).contains(&gap_ms) {
            return;
        }
        let gaps = &mut self.gaps[kind.index()];
        if gaps.len() == KEPT {
            gaps.pop_front();
        }
        gaps.push_back(gap_ms as u32);
        self.unsaved += 1;
        self.pacing = None;
    }

    /// Their turn ended after `gap_ms` of quiet with words of `kind`, and they went on at once:
    /// a turn cut off. Counts three times: splitting a thought costs more than a slower turn.
    pub fn cut_off(&mut self, kind: PauseKind, gap_ms: u64) {
        for _ in 0..3 {
            self.note(kind, gap_ms);
        }
    }

    /// The waits that fit this user (the defaults until enough of their pauses were seen).
    pub fn pacing(&mut self) -> Pacing {
        *self.pacing.get_or_insert_with(|| {
            let mut p = Pacing::default();
            for kind in PauseKind::ALL {
                if let Some(ms) = learned_wait(&self.gaps[kind.index()], kind) {
                    match kind {
                        PauseKind::Sentence => p.sentence_ms = ms,
                        PauseKind::Open => p.open_ms = ms,
                        PauseKind::Trailing => p.trailing_ms = ms,
                    }
                }
            }
            p
        })
    }

    /// How many pauses were seen of each kind (sentence, open, trailing).
    pub fn seen(&self) -> [usize; 3] {
        [self.gaps[0].len(), self.gaps[1].len(), self.gaps[2].len()]
    }

    /// The pauses as text to save, once enough new ones came in since the last save.
    pub fn take_unsaved(&mut self) -> Option<String> {
        (self.unsaved >= SAVE_EVERY).then(|| {
            self.unsaved = 0;
            self.to_text()
        })
    }

    /// One `kind<TAB>ms` line per pause, oldest first.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for kind in PauseKind::ALL {
            for ms in &self.gaps[kind.index()] {
                out.push_str(&format!("{}\t{ms}\n", kind.name()));
            }
        }
        out
    }

    pub fn from_text(text: &str) -> Pauses {
        let mut p = Pauses::default();
        for line in text.lines() {
            let mut cols = line.split('\t');
            let name = cols.next();
            let kind = PauseKind::ALL.into_iter().find(|k| Some(k.name()) == name);
            if let (Some(kind), Some(Ok(ms))) = (kind, cols.next().map(|c| c.trim().parse::<u64>())) {
                p.note(kind, ms);
            }
        }
        p.unsaved = 0;
        p
    }
}

/// The wait that covers most of these pauses, within the kind's bounds (None: too few seen).
fn learned_wait(gaps: &VecDeque<u32>, kind: PauseKind) -> Option<u64> {
    if gaps.len() < ENOUGH {
        return None;
    }
    let mut sorted: Vec<u32> = gaps.iter().copied().collect();
    sorted.sort_unstable();
    let at = ((sorted.len() as f64 * COVERS).ceil() as usize).clamp(1, sorted.len()) - 1;
    let (lo, hi) = kind.bounds();
    Some((sorted[at] as u64 + MARGIN_MS).clamp(lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_hold_until_enough_pauses_were_seen() {
        let mut p = Pauses::default();
        for _ in 0..ENOUGH - 1 {
            p.note(PauseKind::Open, 500);
        }
        assert_eq!(p.pacing(), Pacing::default());
        p.note(PauseKind::Open, 500);
        assert_eq!(p.pacing().open_ms, 1_400, "a quick talker: the shortest wait allowed");
        assert_eq!(p.pacing().trailing_ms, Pacing::default().trailing_ms, "other kinds keep theirs");
    }

    #[test]
    fn a_long_pauser_gets_more_time_but_not_forever() {
        let mut p = Pauses::default();
        for i in 0..40 {
            p.note(PauseKind::Trailing, 1_500 + i * 25); // 1.5 to 2.5 s
        }
        let t = p.pacing().trailing_ms;
        assert!((2_600..=2_850).contains(&t), "covers nine in ten of their pauses: {t}");
        for _ in 0..KEPT {
            p.note(PauseKind::Trailing, 5_500);
        }
        assert_eq!(p.pacing().trailing_ms, 3_500, "never longer than the bound");
    }

    #[test]
    fn breaths_and_walking_away_are_not_pauses() {
        let mut p = Pauses::default();
        p.note(PauseKind::Open, 120);
        p.note(PauseKind::Open, 60_000);
        assert_eq!(p.seen(), [0, 0, 0]);
    }

    #[test]
    fn a_cut_off_counts_three_times_and_pushes_the_wait_up() {
        let mut p = Pauses::default();
        for _ in 0..20 {
            p.note(PauseKind::Open, 600);
        }
        let before = p.pacing().open_ms;
        for _ in 0..3 {
            p.cut_off(PauseKind::Open, 2_200);
        }
        assert_eq!(p.seen()[1], 29);
        assert!(p.pacing().open_ms > before, "{} > {before}", p.pacing().open_ms);
    }

    #[test]
    fn only_the_newest_pauses_count() {
        let mut p = Pauses::default();
        for _ in 0..KEPT {
            p.note(PauseKind::Sentence, 1_400);
        }
        for _ in 0..KEPT {
            p.note(PauseKind::Sentence, 400);
        }
        assert_eq!(p.seen()[0], KEPT);
        assert_eq!(p.pacing().sentence_ms, 900);
    }

    #[test]
    fn saved_and_read_back() {
        let mut p = Pauses::default();
        for i in 0..14 {
            p.note(PauseKind::Open, 700 + i * 10);
            p.note(PauseKind::Trailing, 2_000);
        }
        let text = p.take_unsaved().expect("enough to save");
        assert!(p.take_unsaved().is_none(), "saved once");
        let mut back = Pauses::from_text(&format!("{text}junk line\nopen\tx\n"));
        assert_eq!(back.seen(), p.seen());
        assert_eq!(back.pacing(), p.pacing());
        assert!(back.take_unsaved().is_none(), "what was read isn't new");
    }
}
