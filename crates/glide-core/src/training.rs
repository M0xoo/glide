//! Training Glide to the user's voice, when they ask for it (menu bar: "Train Glide to your
//! voice…"): Glide shows phrases people say to it, one at a time, built from this Mac's apps and
//! Glide's own commands; the user reads each aloud. Glide knows what was said, so whatever the
//! recognizer heard differently is a mishearing of exactly that ("Chronodan" for "Chrome"), and
//! goes to the words Glide learned (`glide_core::learn`), as a "no, I said Chrome" would. Only
//! when what was heard isn't English: "town" for "down" is a real word, and learning it would
//! turn every "town" the user says into "down". They can stop after any phrase: what was
//! learned so far stays.

use crate::vocab::letters_of;

/// Phrases in a session at most: a few minutes of reading.
pub const MAX_PHRASES: usize = 24;

/// Apps most people talk to Glide about, in the order they're asked for (those installed are used).
const COMMON_APPS: &[&str] = &[
    "Google Chrome", "Safari", "Notes", "Mail", "Messages", "Finder", "Calendar", "Slack", "WhatsApp", "Spotify", "Notion", "Xcode",
    "TextEdit", "Terminal", "System Settings", "Visual Studio Code", "Figma", "Microsoft Word", "Microsoft Excel", "Zoom", "Discord",
    "Photos", "Music", "Reminders", "Preview", "Numbers", "Pages", "Keynote", "FaceTime", "Arc", "Firefox", "Telegram",
];

/// What people say to Glide about an app, `{}` for its name.
const APP_PHRASES: &[&str] = &["Open {}", "Switch to {}", "Close {}", "Quit {}"];

/// What people say to Glide whatever app is in front: its commands, keys and everyday requests.
const SAID_TO_GLIDE: &[&str] = &[
    "Scroll down",
    "Remove the content of this note",
    "Delete the last word",
    "New line",
    "Press escape",
    "Keep going",
    "Select all and copy",
    "Go back",
    "Click reply all",
    "Explain this post to me",
    "Type what I say",
    "Close this tab",
    "Go to my profile",
    "Down arrow",
    "Zoom in",
    "Search for the weather tomorrow",
];

/// The phrases for a session: the user's apps, by their names as said ("Chrome", not "Google
/// Chrome"), each in two phrases so a mishearing seen twice is learned for anywhere, mixed with
/// what they say to Glide.
pub fn phrases(installed: &[String]) -> Vec<String> {
    let has = |a: &str| installed.iter().any(|i| i.eq_ignore_ascii_case(a));
    let apps: Vec<&str> = COMMON_APPS.iter().copied().filter(|a| has(a)).take(6).map(said_as).collect();
    let mut app_lines = vec![];
    for (i, app) in apps.iter().enumerate() {
        for k in 0..2 {
            app_lines.push(APP_PHRASES[(i + k * 2) % APP_PHRASES.len()].replace("{}", app));
        }
    }
    // App phrases and the rest in turn, so no two in a row are alike.
    let mut out = vec![];
    let (mut a, mut b) = (app_lines.into_iter(), SAID_TO_GLIDE.iter().map(|s| s.to_string()));
    loop {
        let (x, y) = (a.next(), b.next());
        if x.is_none() && y.is_none() {
            break;
        }
        out.extend(x);
        out.extend(y);
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(letters_of(p)));
    out.truncate(MAX_PHRASES);
    out
}

/// An app's name as people say it: without its maker ("Chrome", "Word").
fn said_as(app: &str) -> &str {
    crate::vocab::short_name(app).unwrap_or(app)
}

/// What a phrase read aloud tells Glide.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// Heard as said.
    Right,
    /// Heard mostly right, with these mishearings to learn: (heard, meant).
    Misheard(Vec<(String, String)>),
    /// Heard as other real words ("town" for "down"): not learned, or every "town" would change.
    AsOtherWords(Vec<(String, String)>),
    /// Not the phrase (they said something else, or most of it was lost): nothing to learn.
    Other,
}

/// Compare what was `said` (the phrase shown) with what the recognizer `heard`; `is_word`
/// tells English words (lowercase) from the rest.
pub fn compare(said: &str, heard: &str, is_word: impl Fn(&str) -> bool) -> Heard {
    let (s, h) = (words(said), words(heard));
    if s.is_empty() || h.is_empty() {
        return Heard::Other;
    }
    let lower = |w: &[String]| w.iter().map(|x| x.to_lowercase()).collect::<Vec<_>>();
    let ops = align(&lower(&s), &lower(&h));
    let same = ops.iter().filter(|o| matches!(o, Op::Same)).count();
    if same == s.len() && h.len() == s.len() {
        return Heard::Right;
    }
    // Less than half of the phrase came through, or much more was said: not the phrase read.
    if same * 2 < s.len() || h.len() > s.len() * 2 + 1 {
        return Heard::Other;
    }
    // Runs of differences, as (heard words, said words).
    let mut pairs = vec![];
    // A run that doesn't sound like what was shown: another word said, not a mishearing.
    let mut other_word = false;
    let (mut si, mut hi) = (0, 0);
    let mut run: Option<Run> = None;
    let mut close = |run: &mut Option<Run>, pairs: &mut Vec<(String, String)>| {
        if let Some(((h0, h1), (s0, s1))) = run.take() {
            // A word lost or added: nothing heard *as* something else.
            if h1 > h0 && s1 > s0 && h1 - h0 <= MAX_RUN && s1 - s0 <= MAX_RUN {
                let (heard, meant) = (h[h0..h1].join(" "), s[s0..s1].join(" "));
                if misheard_as(&heard, &meant) {
                    pairs.push((heard, meant));
                } else {
                    other_word = true;
                }
            }
        }
    };
    for op in &ops {
        match op {
            Op::Same => {
                close(&mut run, &mut pairs);
                si += 1;
                hi += 1;
            }
            _ => {
                let r = run.get_or_insert(((hi, hi), (si, si)));
                if matches!(op, Op::Swap | Op::Extra) {
                    hi += 1;
                    r.0 .1 = hi;
                }
                if matches!(op, Op::Swap | Op::Lost) {
                    si += 1;
                    r.1 .1 = si;
                }
            }
        }
    }
    close(&mut run, &mut pairs);
    if other_word {
        return Heard::Other;
    }
    if pairs.is_empty() {
        // Only a little word lost or added ("open the Notes"): heard well enough.
        return Heard::Right;
    }
    let not_english = |heard: &str| heard.split_whitespace().any(|w| !crate::soundalike::is_english(&w.to_lowercase(), &is_word));
    if pairs.iter().all(|(h, _)| not_english(h)) {
        Heard::Misheard(pairs)
    } else {
        Heard::AsOtherWords(pairs)
    }
}

/// Does `heard` sound like a mishearing of `meant`: alike, or the recognizer running on past
/// it ("Chronodan" for "Chrome")? Not another word said in its place ("Close" for "Quit").
fn misheard_as(heard: &str, meant: &str) -> bool {
    let (kh, km) = (crate::vocab::sound_key(heard), crate::vocab::sound_key(meant));
    let runs_on = km.len() >= 3 && kh.starts_with(&km);
    crate::learn::sounds_like(heard, meant) || runs_on
}

/// The most words on either side of one mishearing.
const MAX_RUN: usize = 3;

/// The words of `text`, without punctuation (compared without case).
fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>()).filter(|w| !w.is_empty()).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Same,
    /// A said word heard as another.
    Swap,
    /// A said word not heard.
    Lost,
    /// A word heard that wasn't said.
    Extra,
}

/// A run of differing words: (heard from, to), (said from, to).
type Run = ((usize, usize), (usize, usize));

/// The fewest edits turning `said` into `heard`, in order.
fn align(said: &[String], heard: &[String]) -> Vec<Op> {
    let (n, m) = (said.len(), heard.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let swap = d[i - 1][j - 1] + usize::from(said[i - 1] != heard[j - 1]);
            d[i][j] = swap.min(d[i - 1][j] + 1).min(d[i][j - 1] + 1);
        }
    }
    let (mut i, mut j, mut ops) = (n, m, vec![]);
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && d[i][j] == d[i - 1][j - 1] + usize::from(said[i - 1] != heard[j - 1]) {
            ops.push(if said[i - 1] == heard[j - 1] { Op::Same } else { Op::Swap });
            i -= 1;
            j -= 1;
        } else if j > 0 && d[i][j] == d[i][j - 1] + 1 {
            ops.push(Op::Extra);
            j -= 1;
        } else {
            ops.push(Op::Lost);
            i -= 1;
        }
    }
    ops.reverse();
    ops
}

/// A training session as it goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Training {
    pub phrases: Vec<String>,
    /// The phrase being read now.
    pub at: usize,
    /// Phrases heard as said.
    pub right: usize,
    /// Mishearings learned this session: (heard, meant).
    pub learned: Vec<(String, String)>,
    /// What the last phrase read gave, for the card.
    pub last: Option<Heard>,
    /// Tries at the current phrase that weren't it.
    pub tries: u32,
}

/// Tries at a phrase before moving on.
pub const TRIES: u32 = 2;

impl Training {
    pub fn new(phrases: Vec<String>) -> Training {
        Training { phrases, ..Default::default() }
    }

    pub fn current(&self) -> Option<&str> {
        self.phrases.get(self.at).map(String::as_str)
    }

    pub fn done(&self) -> bool {
        self.at >= self.phrases.len()
    }

    /// The current phrase was read and the recognizer `heard` this: returns the mishearings to
    /// learn, and moves on (or keeps the phrase for another try if it wasn't it).
    pub fn heard(&mut self, heard: &str, is_word: impl Fn(&str) -> bool) -> Vec<(String, String)> {
        let Some(said) = self.current() else { return vec![] };
        let result = compare(said, heard, is_word);
        let learn = match &result {
            Heard::Right => {
                self.right += 1;
                vec![]
            }
            Heard::Misheard(pairs) => pairs.clone(),
            Heard::AsOtherWords(_) | Heard::Other => vec![],
        };
        if result == Heard::Other && self.tries + 1 < TRIES {
            self.tries += 1;
        } else {
            self.skip();
        }
        self.learned.extend(learn.iter().cloned());
        self.last = Some(result);
        learn
    }

    /// On to the next phrase.
    pub fn skip(&mut self) {
        self.at += 1;
        self.tries = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few English words, as the Mac's word list has them.
    fn word(w: &str) -> bool {
        ["open", "the", "content", "of", "this", "note", "go", "to", "my", "mac", "scroll", "down", "town", "close", "quit", "notes", "slack", "switch", "dan", "hang", "on", "a", "second", "phone", "is", "ringing", "sorry", "what", "was", "that", "i", "am", "going", "get", "coffee", "lost", "last"].contains(&w)
    }

    #[test]
    fn a_mishearing_of_the_phrase_is_what_to_learn() {
        assert_eq!(compare("Open Chrome", "Open Chronodan.", word), Heard::Misheard(vec![("Chronodan".into(), "Chrome".into())]));
        assert_eq!(compare("Open Chrome", "Open Chrona Dan.", word), Heard::Misheard(vec![("Chrona Dan".into(), "Chrome".into())]));
        assert_eq!(compare("Remove the content of this note", "Rumo the content of this note.", word), Heard::Misheard(vec![("Rumo".into(), "Remove".into())]));
        assert_eq!(compare("Go to my profile", "Go to Mac Profide.", word), Heard::Misheard(vec![("Mac Profide".into(), "my profile".into())]));
    }

    #[test]
    fn heard_right_is_right_whatever_the_punctuation() {
        assert_eq!(compare("Open Chrome", "open chrome.", word), Heard::Right);
        assert_eq!(compare("Scroll down", "Scroll down?", word), Heard::Right);
        assert_eq!(compare("Open Notes", "Open the Notes.", word), Heard::Right, "a little word added: nothing heard as something else");
        assert_eq!(compare("Delete the last word", "Delete last word", word), Heard::Right);
    }

    #[test]
    fn real_words_heard_for_others_are_not_learned() {
        // Learning "town" → "down" would change every "town" the user says.
        assert_eq!(compare("Scroll down", "Scroll town.", word), Heard::AsOtherWords(vec![("town".into(), "down".into())]));
        assert_eq!(compare("Delete the last word", "Delete the lost word", word), Heard::AsOtherWords(vec![("lost".into(), "last".into())]));
    }

    #[test]
    fn another_word_said_is_not_a_mishearing() {
        // "Close Notes" read for "Quit Notes": "close" must never become "quit".
        assert_eq!(compare("Quit Notes", "Close Notes.", word), Heard::Other);
        assert_eq!(compare("Switch to Slack", "Go to Slack.", word), Heard::Other);
    }

    #[test]
    fn something_else_said_teaches_nothing() {
        assert_eq!(compare("Open Chrome", "Sorry, what was that?", word), Heard::Other);
        assert_eq!(compare("Open Chrome", "", word), Heard::Other);
        assert_eq!(compare("Remove the content of this note", "I'm going to get coffee.", word), Heard::Other);
    }

    #[test]
    fn phrases_use_the_users_apps_by_the_names_they_say() {
        let p = phrases(&["Google Chrome".into(), "Notes".into(), "Slack".into(), "Chess".into()]);
        assert!(p.iter().any(|l| l == "Open Chrome"), "{p:?}");
        assert_eq!(p.iter().filter(|l| l.contains("Chrome")).count(), 2, "each app twice: {p:?}");
        assert!(!p.iter().any(|l| l.contains("Google")), "{p:?}");
        assert!(!p.iter().any(|l| l.contains("Chess")), "only apps people talk to Glide about: {p:?}");
        assert!(p.iter().any(|l| l == "Remove the content of this note"));
        assert!(p.len() <= MAX_PHRASES);
        let unique: std::collections::HashSet<_> = p.iter().collect();
        assert_eq!(unique.len(), p.len());
        assert!(p.windows(2).all(|w| !(w[0].starts_with("Open") && w[1].starts_with("Open"))), "{p:?}");
    }

    #[test]
    fn a_session_moves_on_and_keeps_what_it_learned() {
        let mut t = Training::new(vec!["Open Chrome".into(), "Scroll down".into(), "New line".into()]);
        assert_eq!(t.heard("Open Chronodan.", word), vec![("Chronodan".to_string(), "Chrome".to_string())]);
        assert_eq!(t.current(), Some("Scroll down"));
        // Not the phrase: one more try, then on.
        assert!(t.heard("Hang on a second, my phone is ringing", word).is_empty());
        assert_eq!(t.current(), Some("Scroll down"));
        t.heard("Scroll down.", word);
        assert_eq!((t.current(), t.right), (Some("New line"), 1));
        t.skip();
        assert!(t.done());
        assert_eq!(t.learned.len(), 1);
    }
}
