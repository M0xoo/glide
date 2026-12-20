//! What a watch hands the agent instead of frames: one timeline of what appeared on screen
//! (each line of text once, when it first showed) and what was said, with a picture kept for
//! each new scene that has too little text to go by.
//!
//! Video text is mostly repetition: a title revealed a word at a time reads as “values or
//! objects”, then “values or objects with an unknown”, then “… size”; captions say again what
//! the transcript has. A line that grows is kept once, whole; a caption already in what was
//! said is left out.
//!
//! A line of the timeline: `[0:21] 86.1% | 66.7%` (text that showed), `[0:26] new scene
//! (picture 29): Think different.`, `[0:16–0:25] said: …`.

use crate::event::Why;
use std::collections::HashSet;

/// A new scene with fewer new characters than this is offered as a picture.
const TEXT_ENOUGH: usize = 40;
/// A line that grows into a longer one within this long replaces it.
const GROWS_MS: u64 = 8_000;
/// A line on screen this close to speech that says it is a caption.
const CAPTION_MS: u64 = 10_000;
/// Words a line needs before it can count as a caption (“OK” said and shown is not one).
const CAPTION_WORDS: usize = 3;
/// Share of a line's words said nearby for it to count as a caption (OCR misreads the rest).
const CAPTION_SHARE: f64 = 0.7;
/// Lines this alike (edits per character) are one line read twice: a URL or a blurred
/// thumbnail's title read a little differently in each frame.
const ALIKE: f64 = 0.25;
/// Lines shorter than this are compared exactly.
const ALIKE_MIN_CHARS: usize = 8;

/// One moment of the timeline.
#[derive(Clone, Debug, PartialEq)]
enum Entry {
    /// A kept frame: its number, why, and the lines that first showed in it.
    Screen { t: u64, frame: usize, scene: bool, new: Vec<String> },
    Said { t: u64, end: u64, text: String },
}

#[derive(Debug, Default)]
pub struct Digest {
    entries: Vec<Entry>,
    seen: HashSet<String>,
    /// Lines shown lately: (entry, normalized line, when), to replace with a longer one.
    recent: Vec<(usize, String, u64)>,
    shots: usize,
    /// Frames offered as pictures (by number).
    pictures: Vec<usize>,
    /// Frames worth keeping (pictures, and ones that brought new text).
    kept: Vec<usize>,
}

impl Digest {
    /// A kept frame, numbered from 1 in the order they came (the helper's `shot-0000N.jpg`).
    pub fn shot(&mut self, t: u64, why: Why, lines: &[String]) {
        self.shots += 1;
        let frame = self.shots;
        let mut new = Vec::new();
        self.recent.retain(|(_, _, at)| t.saturating_sub(*at) <= GROWS_MS);
        for l in lines {
            let key = crate::until::normalize(l);
            // OCR noise ("|", "•") and lines seen before (a page's menus, a caption held on).
            if key.chars().count() < 2 || self.seen.contains(&key) {
                continue;
            }
            // Part of a line shown just before (read while it was half covered).
            if self.recent.iter().any(|(_, k, _)| contains(k, &key)) {
                continue;
            }
            // A line that grew: its shorter self goes.
            let (grown, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.recent).into_iter().partition(|(_, k, _)| contains(&key, k));
            self.recent = kept;
            let grew = !grown.is_empty();
            for (entry, k, _) in grown {
                if let Some(Entry::Screen { new, .. }) = self.entries.get_mut(entry) {
                    new.retain(|l| crate::until::normalize(l) != k);
                }
            }
            // The same line read a little differently.
            if !grew && self.seen.iter().any(|k| alike(k, &key)) {
                continue;
            }
            self.seen.insert(key.clone());
            self.recent.push((self.entries.len(), key, t));
            new.push(l.trim().to_string());
        }
        let scene = why != Why::Changed;
        if scene && new.iter().map(String::len).sum::<usize>() < TEXT_ENOUGH {
            self.pictures.push(frame);
        }
        if !new.is_empty() || self.pictures.last() == Some(&frame) {
            self.kept.push(frame);
        }
        if !new.is_empty() || scene {
            self.entries.push(Entry::Screen { t, frame, scene, new });
        }
    }

    pub fn said(&mut self, start_s: f64, end_s: f64, text: &str) {
        let (t, end) = ((start_s * 1000.0) as u64, (end_s * 1000.0) as u64);
        self.entries.push(Entry::Said { t, end, text: text.trim().to_string() });
    }

    /// Keeps frame `n` (one a condition was seen in) for the agent to look at.
    pub fn keep(&mut self, n: usize) {
        if !self.kept.contains(&n) {
            self.kept.push(n);
        }
    }

    /// Frames kept for the agent to look at, or that brought text: the rest can go.
    pub fn kept(&self) -> &[usize] {
        &self.kept
    }

    pub fn pictures(&self) -> &[usize] {
        &self.pictures
    }

    pub fn scenes(&self) -> usize {
        self.entries.iter().filter(|e| matches!(e, Entry::Screen { scene: true, .. })).count()
    }

    pub fn phrases(&self) -> usize {
        self.entries.iter().filter(|e| matches!(e, Entry::Said { .. })).count()
    }

    /// The timeline as text (format in the module's doc), oldest first, at most `max_chars` (the latest part kept when
    /// it's longer: what led up to the end matters most).
    pub fn text(&self, max_chars: usize) -> String {
        let mut entries = self.entries.clone();
        entries.sort_by_key(|e| match e {
            Entry::Screen { t, .. } | Entry::Said { t, .. } => *t,
        });
        // What was said, normalized, with when.
        let speech: Vec<(u64, u64, String)> = entries
            .iter()
            .filter_map(|e| match e {
                Entry::Said { t, end, text } => Some((*t, *end, crate::until::normalize(text))),
                Entry::Screen { .. } => None,
            })
            .collect();
        let caption = |t: u64, line: &str| {
            let key = crate::until::normalize(line);
            let words: Vec<&str> = key.split(' ').collect();
            if words.len() < CAPTION_WORDS {
                return false;
            }
            let near: HashSet<&str> = speech
                .iter()
                .filter(|(from, to, _)| t + CAPTION_MS >= *from && *to + CAPTION_MS >= t)
                .flat_map(|(_, _, said)| said.split(' '))
                .collect();
            let said = words.iter().filter(|w| near.contains(*w)).count();
            said as f64 >= words.len() as f64 * CAPTION_SHARE
        };
        let mut out = String::new();
        for e in &entries {
            match e {
                Entry::Screen { t, frame, scene, new } => {
                    let new: Vec<&String> = new.iter().filter(|l| !caption(*t, l)).collect();
                    let pictured = self.pictures.contains(frame);
                    if new.is_empty() && !pictured {
                        continue;
                    }
                    // One line a moment: “[0:21] new scene: 86.1% | 66.7%”.
                    let picture = if pictured { format!(" (picture {frame})") } else { String::new() };
                    let head = if *scene { format!(" new scene{picture}") } else { picture };
                    let lines: Vec<&str> = new.iter().map(|l| l.as_str()).collect();
                    let sep = if lines.is_empty() { "" } else if head.is_empty() { " " } else { ": " };
                    out.push_str(&format!("[{}]{head}{sep}{}\n", clock(*t), lines.join(" | ")));
                }
                Entry::Said { t, end, text } => out.push_str(&format!("[{}–{}] said: {text}\n", clock(*t), clock(*end))),
            }
        }
        if out.chars().count() <= max_chars {
            return out;
        }
        let skip = out.chars().count() - max_chars;
        let cut: String = out.chars().skip(skip).collect();
        // From the next whole entry.
        let from = cut.find("\n[").map_or(0, |i| i + 1);
        format!("(the first part is left out)\n{}", &cut[from..])
    }
}

/// Whether two normalized lines are one line read twice.
fn alike(a: &str, b: &str) -> bool {
    let (la, lb) = (a.chars().count(), b.chars().count());
    // A number that changed is news (“Score 1-0”, then “Score 2-1”), not a misreading.
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    if la.min(lb) < ALIKE_MIN_CHARS || digits(a) != digits(b) {
        return false;
    }
    let allowed = (la.max(lb) as f64 * ALIKE) as usize;
    la.abs_diff(lb) <= allowed && edits(a, b, allowed) <= allowed
}

/// Levenshtein distance, giving up (returning `limit + 1`) once it's over `limit`.
fn edits(a: &str, b: &str, limit: usize) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        let mut best = row[0];
        for (j, cb) in b.iter().enumerate() {
            let next = (row[j + 1] + 1).min(row[j] + 1).min(prev + usize::from(ca != cb));
            prev = row[j + 1];
            row[j + 1] = next;
            best = best.min(next);
        }
        if best > limit {
            return limit + 1;
        }
    }
    row[b.len()]
}

/// Whether normalized `hay` has normalized `needle` as whole words.
fn contains(hay: &str, needle: &str) -> bool {
    !needle.is_empty() && format!(" {hay} ").contains(&format!(" {needle} "))
}

/// `m:ss`.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn each_line_once_when_it_first_showed() {
        let mut d = Digest::default();
        d.shot(0, Why::First, &l(&["YouTube", "Sourdough basics: a beginner's guide", "Score 0-0"]));
        d.shot(8_000, Why::Changed, &l(&["YouTube", "Feeding the starter", "Score 0-0"]));
        d.shot(9_000, Why::Changed, &l(&["YouTube", "Feeding the starter", "Score 0-0"]));
        d.said(1.7, 9.4, "You need flour, water and salt.");
        let text = d.text(10_000);
        assert_eq!(
            text,
            "[0:00] new scene: YouTube | Sourdough basics: a beginner's guide | Score 0-0\n[0:01–0:09] said: You need flour, water and salt.\n[0:08] Feeding the starter\n"
        );
        assert_eq!(d.kept(), &[1, 2], "frame 3 brought nothing new");
        assert_eq!((d.scenes(), d.phrases()), (1, 1));
    }

    #[test]
    fn a_scene_without_much_text_is_offered_as_a_picture() {
        let mut d = Digest::default();
        d.shot(0, Why::First, &l(&["A long title that tells what the video is about"]));
        d.shot(5_000, Why::Scene, &l(&["•", "OK"]));
        assert_eq!(d.pictures(), &[2]);
        assert!(d.text(10_000).contains("[0:05] new scene (picture 2): OK\n"));
        assert_eq!(d.kept(), &[1, 2]);
    }

    #[test]
    fn a_line_revealed_word_by_word_is_kept_once_whole() {
        // As read in Fireship's “Rust in 100 Seconds”, a second apart.
        let mut d = Digest::default();
        d.shot(59_000, Why::Changed, &l(&["let mut hello = \"hi mom\";", "values or objects"]));
        d.shot(60_000, Why::Changed, &l(&["OBJECT", "HEAP", "values or objects with an unknown"]));
        d.shot(61_000, Why::Changed, &l(&["values or objects with an unknown size", "at compile"]));
        d.shot(62_000, Why::Changed, &l(&["at compile time are stored in", "with an unknown"]));
        assert_eq!(
            d.text(10_000),
            "[0:59] let mut hello = \"hi mom\";\n[1:00] OBJECT | HEAP\n[1:01] values or objects with an unknown size\n[1:02] at compile time are stored in\n"
        );
    }

    #[test]
    fn captions_of_what_was_said_are_left_out() {
        let mut d = Digest::default();
        d.shot(61_000, Why::Changed, &l(&["values or objects with an unknown size", "HEAP", "OK go"]));
        d.said(60.5, 64.0, "Values or objects with an unknown size at compile time are stored in the heap. OK go.");
        d.shot(200_000, Why::Changed, &l(&["are stored in the heap"]));
        let text = d.text(10_000);
        assert!(!text.contains("[1:01] values"), "{text}");
        assert!(text.contains("[1:01] HEAP | OK go\n"), "short lines stay: {text}");
        assert!(text.contains("[3:20] are stored in the heap"), "long after it was said, it isn't a caption: {text}");
    }

    #[test]
    fn a_line_read_a_little_differently_is_the_same_line() {
        let mut d = Digest::default();
        d.shot(0, Why::First, &l(&["youtube.com/watch?v=5C_HPTJg5ek", "VIAC DRENIRTEN", "Score 1-0"]));
        d.shot(9_000, Why::Changed, &l(&["°= youtube.com/watch?v=5C_HPTg5ek", "AC DDENIRTEN", "Score 2-1"]));
        assert_eq!(d.text(1_000), "[0:00] new scene: youtube.com/watch?v=5C_HPTJg5ek | VIAC DRENIRTEN | Score 1-0\n[0:09] Score 2-1\n");
        assert_eq!(edits("kitten", "sitting", 10), 3);
        assert_eq!(edits("kitten", "sitting", 1), 2, "gives up past the limit");
    }

    #[test]
    fn a_caption_misread_by_ocr_is_still_a_caption() {
        let mut d = Digest::default();
        d.said(16.0, 25.0, "It was sponsored by Mozilla in 2009 and has been ranked the most loved programming language");
        d.shot(18_000, Why::Changed, &l(&["fungus it was sponsored by Mozilla in", "2009 and has been ranked the most Lov", "moz://a", "MOST LOVED LANGUAGE 86.1%"]));
        let text = d.text(1_000);
        assert!(!text.contains("fungus") && !text.contains("most Lov"), "{text}");
        assert!(text.contains("moz://a"), "too short to tell: kept: {text}");
        assert!(text.contains("MOST LOVED LANGUAGE 86.1%"), "a quarter not said: kept: {text}");
    }

    #[test]
    fn a_long_timeline_keeps_its_end() {
        let mut d = Digest::default();
        for i in 0..50 {
            d.said(i as f64, i as f64 + 0.5, &format!("phrase number {i}"));
        }
        let text = d.text(200);
        assert!(text.starts_with("(the first part is left out)\n[0:"), "{text}");
        assert!(text.ends_with("said: phrase number 49\n"));
        assert!(text.chars().count() < 240);
    }

    #[test]
    fn clock_reads_minutes_and_seconds() {
        assert_eq!(clock(41_000), "0:41");
        assert_eq!(clock(3_725_000), "62:05");
    }
}
