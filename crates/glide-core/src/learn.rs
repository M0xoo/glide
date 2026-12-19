//! Learning how this user talks: what the recognizer keeps hearing wrong, from the user's own
//! corrections ("no, I said Figma" right after "open sigma"), kept as `heard → meant` pairs.
//!
//! All of it is cheap and off the hot path: a correction is spotted by its words, the misheard
//! part found by sound in the request before it, and the pairs are applied by
//! [`crate::vocab::Vocab::add_learned`] like any other name (microseconds).

use crate::vocab::{letters_of, ratio, sound_key, spoken_words, tokenize, FILLERS, LINKS};

/// A message that says the last request was heard wrong: what was meant, and what was heard
/// instead when the user says it too ("Figma, not sigma").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Correction {
    pub meant: String,
    pub wrong: Option<String>,
}

/// The longest a "meant" may be, in words: a name, not a new request.
const MAX_MEANT_WORDS: usize = 4;

/// Whether `text` corrects what was heard before: "no, I said Figma", "I meant TextEdit",
/// "not sigma, Figma", "Figma, not sigma". A plain new request ("open Figma") isn't one.
pub fn correction(text: &str) -> Option<Correction> {
    // The recognizer may open with what it didn't catch ("..., I said figma.").
    let t = text.trim().trim_start_matches(|c: char| !c.is_alphanumeric()).trim_end_matches(['.', '!', '?']).trim();
    let lower = t.to_lowercase();
    // Leading "no", "nope", "sorry", "actually", in any order, with their commas.
    let mut rest_at = 0;
    loop {
        let rest = &lower[rest_at..];
        let skipped = ["no", "nope", "sorry", "actually", "nah"].iter().find_map(|w| {
            rest.strip_prefix(w).filter(|r| r.is_empty() || r.starts_with([',', ' ', '.', '!'])).map(|r| rest.len() - r.len())
        });
        match skipped {
            Some(n) => rest_at += n + lower[rest_at + n..].len() - lower[rest_at + n..].trim_start_matches([',', ' ', '.', '!']).len(),
            None => break,
        }
    }
    let led = rest_at > 0;
    let (rest, rest_lower) = (&t[rest_at..], &lower[rest_at..]);
    for lead in ["i said", "i meant", "i mean", "i say", "it's", "it is", "it was", "i asked for"] {
        // "I said Figma", "I said, Figma", "I said: Figma".
        let after = rest_lower.strip_prefix(lead).filter(|a| a.starts_with([' ', ',', ':'])).map(|a| a.trim_start_matches([' ', ',', ':']));
        if let Some(after) = after {
            // "It's late" isn't a correction unless it follows a "no".
            if lead.starts_with("it") && !led {
                return None;
            }
            let said = &rest[rest.len() - after.len()..];
            return named(said);
        }
    }
    // "not sigma, Figma" / "not sigma but Figma".
    if let Some(after) = rest_lower.strip_prefix("not ") {
        let said = &rest[rest.len() - after.len()..];
        let cut = said.find(',').map(|i| (i, i + 1)).or_else(|| said.to_lowercase().find(" but ").map(|i| (i, i + 5)))?;
        let (wrong, meant) = (said[..cut.0].trim(), said[cut.1..].trim().trim_start_matches("but ").trim());
        return short(meant).then(|| Correction { meant: clean(meant), wrong: short(wrong).then(|| clean(wrong)) });
    }
    // "Figma, not sigma".
    if let Some(i) = rest_lower.find(", not ") {
        let (meant, wrong) = (rest[..i].trim(), rest[i + 6..].trim());
        if short(meant) && short(wrong) {
            return Some(Correction { meant: clean(meant), wrong: Some(clean(wrong)) });
        }
    }
    None
}

/// What follows "I said": the name, with "…, not X" split off.
fn named(said: &str) -> Option<Correction> {
    let lower = said.to_lowercase();
    let (meant, wrong) = match lower.find(", not ").or_else(|| lower.find(" not ")) {
        Some(i) => {
            let skip = if lower[i..].starts_with(", not ") { 6 } else { 5 };
            (said[..i].trim(), Some(said[i + skip..].trim()))
        }
        None => (said.trim(), None),
    };
    let meant = meant.trim_matches(['"', '\'', '“', '”', ',']).trim();
    short(meant).then(|| Correction { meant: clean(meant), wrong: wrong.filter(|w| short(w)).map(clean) })
}

/// A name's worth of words: one to four, not only little words ("it", "that one").
fn short(text: &str) -> bool {
    let words = spoken_words(text);
    let little = |w: &String| LINKS.contains(&w.as_str()) || FILLERS.contains(&w.as_str()) || ["one", "thing", "this", "that"].contains(&w.as_str());
    (1..=MAX_MEANT_WORDS).contains(&words.len()) && !words.iter().all(little) && letters_of(text).len() >= 3
}

fn clean(text: &str) -> String {
    text.trim_matches(['"', '\'', '“', '”', ',', '.', ' ']).to_string()
}

/// Which words of `heard` (the request before the correction) were the mishearing of `c.meant`:
/// the words the user named as wrong if they're there, else the run that sounds most like what
/// they meant. `None` if what they meant was heard right (the agent got it wrong, not the
/// recognizer) or nothing sounds like it.
pub fn misheard(heard: &str, c: &Correction) -> Option<(String, String)> {
    let tokens = tokenize(heard);
    let meant_letters: Vec<char> = letters_of(&c.meant).chars().collect();
    if meant_letters.len() < 3 {
        return None;
    }
    // The same words as meant, give or take a little one ("I meant to ask" after "ask
    // Sarah"): heard right.
    let meant_content = content_letters(&c.meant);
    let mut row = vec![];
    if let Some(wrong) = &c.wrong {
        let wl = letters_of(wrong);
        if !wl.is_empty() && letters_of(heard).contains(&wl) && wl != letters_of(&c.meant) {
            // Named as wrong, but it must sound like what was meant: "not red, blue" changes
            // the request, it isn't a mishearing.
            let alike = likeness(wrong, &c.meant, &mut row) >= MISHEARD_MIN && content_letters(wrong) != meant_content;
            return alike.then(|| (wrong.clone(), c.meant.clone()));
        }
    }
    let meant_key: Vec<char> = sound_key(&c.meant).chars().collect();
    let words = spoken_words(&c.meant).len();
    let mut best: Option<(f32, usize, usize)> = None;
    for start in 0..tokens.len() {
        for len in 1..=(words + 1).min(tokens.len() - start) {
            let span = &tokens[start..start + len];
            if span.iter().all(|t| LINKS.contains(&t.word.as_str()) || FILLERS.contains(&t.word.as_str())) {
                continue;
            }
            let text = &heard[span[0].start..span[len - 1].end];
            let letters: Vec<char> = letters_of(text).chars().collect();
            if letters == meant_letters || content_letters(text) == meant_content {
                // Heard right after all.
                return None;
            }
            let key: Vec<char> = sound_key(text).chars().collect();
            let sim = ratio(&key, &meant_key, &mut row) * 0.75 + ratio(&letters, &meant_letters, &mut row) * 0.25;
            if best.is_none_or(|b| sim > b.0) {
                best = Some((sim, start, start + len));
            }
        }
    }
    let (sim, s, e) = best?;
    (sim >= MISHEARD_MIN).then(|| (heard[tokens[s].start..tokens[e - 1].end].to_string(), c.meant.clone()))
}

/// How alike a mishearing must sound to what was meant (lower than for matching: the user
/// said which it was, this only finds where). Above "Monday"/"Tuesday" (0.56) and "the blue
/// file"/"the red one" (0.53), a change of mind; "Moe calls"/"Mokhles" is 0.62.
const MISHEARD_MIN: f32 = 0.6;

/// Does `heard` sound enough like `meant` to be a mishearing of it (not another word said)?
pub(crate) fn sounds_like(heard: &str, meant: &str) -> bool {
    likeness(heard, meant, &mut vec![]) >= MISHEARD_MIN
}

/// How alike `a` sounds to `b`, 0–1 (sound key mostly, spelling a little).
fn likeness(a: &str, b: &str, row: &mut Vec<usize>) -> f32 {
    let (ka, kb): (Vec<char>, Vec<char>) = (sound_key(a).chars().collect(), sound_key(b).chars().collect());
    let (la, lb): (Vec<char>, Vec<char>) = (letters_of(a).chars().collect(), letters_of(b).chars().collect());
    ratio(&ka, &kb, row) * 0.75 + ratio(&la, &lb, row) * 0.25
}

/// The letters of `text`'s words that carry meaning (little words and fillers dropped).
fn content_letters(text: &str) -> String {
    tokenize(text).into_iter().map(|t| t.word).filter(|w| !LINKS.contains(&w.as_str()) && !FILLERS.contains(&w.as_str())).collect::<Vec<_>>().concat()
}

/// One thing learned.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub heard: String,
    pub meant: String,
    pub count: u32,
    /// When it was last confirmed or used (ms since the epoch).
    pub last_ms: u64,
}

/// What Glide learned about how this user is heard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Learned {
    pub pairs: Vec<Pair>,
}

/// How many times a word must be corrected before it's fixed wherever it's said (before that,
/// only where a name goes: after "open", "click", … or on its own).
pub const ANYWHERE_AFTER: u32 = 2;

/// The most pairs kept; the least used go first.
pub const MAX_PAIRS: usize = 500;
/// Pairs not confirmed or used for this long are forgotten.
pub const FORGET_AFTER_MS: u64 = 90 * 24 * 3_600_000;

impl Learned {
    /// Note that `heard` meant `meant` (again).
    pub fn learn(&mut self, heard: &str, meant: &str, now_ms: u64) {
        let key = letters_of(heard);
        // A pair that said the opposite is wrong now.
        self.pairs.retain(|p| !(letters_of(&p.heard) == letters_of(meant) && letters_of(&p.meant) == key));
        match self.pairs.iter_mut().find(|p| letters_of(&p.heard) == key) {
            Some(p) => {
                if letters_of(&p.meant) == letters_of(meant) {
                    p.count += 1;
                } else {
                    // Corrected to something else: the newer word wins.
                    p.meant = meant.to_string();
                    p.count = 1;
                }
                p.last_ms = now_ms;
            }
            None => self.pairs.push(Pair { heard: heard.to_string(), meant: meant.to_string(), count: 1, last_ms: now_ms }),
        }
        self.prune(now_ms);
    }

    /// Drop what's gone stale, then the least used beyond [`MAX_PAIRS`].
    pub fn prune(&mut self, now_ms: u64) {
        self.pairs.retain(|p| now_ms.saturating_sub(p.last_ms) < FORGET_AFTER_MS);
        if self.pairs.len() > MAX_PAIRS {
            self.pairs.sort_by(|a, b| b.count.cmp(&a.count).then(b.last_ms.cmp(&a.last_ms)));
            self.pairs.truncate(MAX_PAIRS);
        }
    }

    /// The pairs for [`crate::vocab::Vocab::add_learned`], most used (then most recent) first;
    /// those corrected more than once apply wherever they're said.
    pub fn as_pairs(&self) -> Vec<(&str, &str, bool)> {
        let mut by_use: Vec<&Pair> = self.pairs.iter().collect();
        by_use.sort_by(|a, b| b.count.cmp(&a.count).then(b.last_ms.cmp(&a.last_ms)));
        by_use.into_iter().map(|p| (p.heard.as_str(), p.meant.as_str(), p.count >= ANYWHERE_AFTER)).collect()
    }

    /// One pair a line, `heard<TAB>meant<TAB>count<TAB>last_ms`: easy to read and edit by hand.
    pub fn to_text(&self) -> String {
        self.pairs.iter().map(|p| format!("{}\t{}\t{}\t{}\n", one_line(&p.heard), one_line(&p.meant), p.count, p.last_ms)).collect()
    }

    /// Read [`Self::to_text`]; lines that don't parse are skipped.
    pub fn from_text(text: &str) -> Learned {
        let pairs = text
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\t');
                let (heard, meant) = (f.next()?.trim(), f.next()?.trim());
                (!heard.is_empty() && !meant.is_empty()).then_some(())?;
                let count = f.next().and_then(|c| c.trim().parse().ok()).unwrap_or(1);
                let last_ms = f.next().and_then(|c| c.trim().parse().ok()).unwrap_or(0);
                Some(Pair { heard: heard.into(), meant: meant.into(), count, last_ms })
            })
            .collect();
        Learned { pairs }
    }
}

fn one_line(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

/// The recognizer's other readings worth showing the agent: those with a content word the sent
/// text doesn't have (not just punctuation, case or a filler), at most `max`.
pub fn other_readings(sent: &str, alts: &[String], max: usize) -> Vec<String> {
    let content = |t: &str| -> Vec<String> {
        tokenize(t).into_iter().map(|t| t.word).filter(|w| !LINKS.contains(&w.as_str()) && !FILLERS.contains(&w.as_str())).collect()
    };
    let have = content(sent);
    let mut out: Vec<String> = vec![];
    for a in alts {
        let a = a.trim();
        let words = content(a);
        if a.is_empty() || words.iter().all(|w| have.contains(w)) || out.iter().any(|o| o.eq_ignore_ascii_case(a)) {
            continue;
        }
        out.push(a.to_string());
        if out.len() == max {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(meant: &str, wrong: Option<&str>) -> Option<Correction> {
        Some(Correction { meant: meant.into(), wrong: wrong.map(Into::into) })
    }

    #[test]
    fn corrections_are_spotted() {
        assert_eq!(correction("No, I said Figma."), c("Figma", None));
        assert_eq!(correction("I meant TextEdit"), c("TextEdit", None));
        assert_eq!(correction("no no, I said Figma, not sigma"), c("Figma", Some("sigma")));
        assert_eq!(correction("Not sigma, Figma."), c("Figma", Some("sigma")));
        assert_eq!(correction("not sigma but Figma"), c("Figma", Some("sigma")));
        assert_eq!(correction("Figma, not sigma"), c("Figma", Some("sigma")));
        assert_eq!(correction("No, it's Mokhles"), c("Mokhles", None));
        // The "No" lost by the recognizer.
        assert_eq!(correction("..., I said figma."), c("figma", None));
        assert_eq!(correction("I said, figma."), c("figma", None));
        assert_eq!(correction("I saidfigma"), None);
    }

    #[test]
    fn requests_are_not_corrections() {
        for t in ["Open Figma", "It's late, stop", "Not now", "no", "I said to open the file and then send it to Sarah please", "I mean it"] {
            assert_eq!(correction(t), None, "{t}");
        }
    }

    #[test]
    fn the_misheard_words_are_found_by_sound() {
        let fig = Correction { meant: "Figma".into(), wrong: None };
        assert_eq!(misheard("Open sigma.", &fig), Some(("sigma".into(), "Figma".into())));
        let te = Correction { meant: "TextEdit".into(), wrong: None };
        assert_eq!(misheard("open text it and write hello", &te).map(|p| p.0), Some("text it".into()));
        // Heard right: nothing to learn.
        assert_eq!(misheard("open Figma", &fig), None);
        // Nothing like it.
        assert_eq!(misheard("close the window", &fig), None);
        // Named as wrong, and there: taken as said.
        let named = Correction { meant: "Mokhles".into(), wrong: Some("Moe calls".into()) };
        assert_eq!(misheard("email Moe calls about it", &named), Some(("Moe calls".into(), "Mokhles".into())));
    }

    #[test]
    fn a_changed_mind_is_not_a_mishearing() {
        // A different day, colour or word: the user changed what they asked for. Learning it
        // would rewrite "Monday" to "Tuesday" in everything said after.
        let said = |meant: &str, wrong: Option<&str>| Correction { meant: meant.into(), wrong: wrong.map(Into::into) };
        assert_eq!(misheard("schedule it for Monday", &said("Tuesday", None)), None);
        assert_eq!(misheard("click the red button", &said("blue", Some("red"))), None);
        assert_eq!(misheard("open the blue file", &said("the red one", Some("the blue one"))), None);
        // The same words with a little one added: heard right ("I meant to ask", "no, I said
        // to open Safari"), or "ask" would become "to ask" everywhere.
        assert_eq!(misheard("ask Sarah about lunch", &said("to ask", None)), None);
        assert_eq!(misheard("open Safari and search for flights", &said("to open Safari", None)), None);
        // Real mishearings still are.
        assert_eq!(misheard("open sigma", &said("Figma", Some("sigma"))), Some(("sigma".into(), "Figma".into())));
        assert_eq!(misheard("email Moe calls about it", &said("Mokhles", None)).map(|p| p.0), Some("Moe calls".into()));
    }

    #[test]
    fn learning_counts_replaces_and_keeps_to_text() {
        let mut l = Learned::default();
        l.learn("sigma", "Figma", 10);
        l.learn("Sigma", "Figma", 20);
        assert_eq!(l.pairs.len(), 1);
        assert_eq!(l.pairs[0].count, 2);
        l.learn("sigma", "Sigma Labs", 30);
        assert_eq!((l.pairs[0].meant.as_str(), l.pairs[0].count), ("Sigma Labs", 1));
        // The reverse of a pair undoes it.
        l.learn("Sigma Labs", "sigma", 40);
        assert!(l.pairs.iter().all(|p| p.heard != "sigma"));
        let back = Learned::from_text(&l.to_text());
        assert_eq!(back, l);
        assert_eq!(Learned::from_text("bad line\n\tx\n").pairs.len(), 0);
    }

    #[test]
    fn stale_and_extra_pairs_are_dropped() {
        let mut l = Learned::default();
        l.learn("sigma", "Figma", 0);
        l.prune(FORGET_AFTER_MS + 1);
        assert!(l.pairs.is_empty());
        for i in 0..MAX_PAIRS + 5 {
            l.pairs.push(Pair { heard: format!("w{i}"), meant: "x".into(), count: 1, last_ms: 100 + i as u64 });
        }
        l.prune(200);
        assert_eq!(l.pairs.len(), MAX_PAIRS);
    }

    #[test]
    fn other_readings_only_when_a_word_differs() {
        let alts = vec!["open Figma.".to_string(), "Open stigma".to_string(), "open sigma please".to_string(), "Open stigma.".to_string()];
        assert_eq!(other_readings("Open sigma.", &alts, 2), ["open Figma.", "Open stigma"]);
        assert!(other_readings("Open sigma.", &["open, sigma".to_string()], 2).is_empty());
    }

    #[test]
    fn a_full_store_adds_little_to_an_utterance() {
        use crate::vocab::{correct, Vocab};
        let apps: Vec<String> = (0..120).map(|i| format!("App Number {i}")).collect();
        let labels: Vec<String> = (0..200).map(|i| format!("Label {i} here")).collect();
        let pairs: Vec<Pair> = (0..MAX_PAIRS).map(|i| Pair { heard: format!("heard word{i}"), meant: format!("Meant{i}"), count: 1, last_ms: 1 }).collect();
        let full = Learned { pairs };
        let heard = vec!["Open the quarterly report and send it to Moe calls please".to_string(), "Open the quarterly report and send it to Mo calls please".to_string()];
        let time = |learned: &Learned| {
            let started = std::time::Instant::now();
            for _ in 0..10 {
                let mut v = Vocab::for_glide(&apps, &labels);
                v.add_learned(learned.as_pairs());
                std::hint::black_box(correct(&heard, &v));
            }
            started.elapsed()
        };
        let (without, with) = (time(&Learned::default()), time(&full));
        println!("an utterance: {:?} without learned words, {:?} with {MAX_PAIRS}", without / 10, with / 10);
        // Measured in release: 3.3 ms → 4.1 ms, most of it building the entries; matching is flat
        // (learned words are looked up by their first sound). Same build both ways, so the
        // ratio holds in debug.
        assert!(with.as_secs_f64() < without.as_secs_f64() * 1.6, "{without:?} → {with:?}");
    }
}
