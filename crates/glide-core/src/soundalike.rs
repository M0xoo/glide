//! How names the recognizer doesn't know come out of it, learned before the user ever says them.
//!
//! "Saoirse" is heard "Sersha", "Wojciech" "Voychek", "Hetzner notes" "heads and her notes":
//! names whose spelling says little about their sound, so no sound-alike match against the
//! spelling finds them. But the Mac's own voices say them right. So, when nothing else is going
//! on, Glide has a system voice say each such name into a file, in a short request ("Message
//! Saoirse Walsh."), and has the recognizer transcribe it: what it hears ("Sersha Walsh") becomes
//! a learned pair, heard → meant, applied like the words the user corrected (`crate::vocab`).
//!
//! A heard form with a word English doesn't have ("Sersha") is only ever that name, so it's
//! fixed anywhere; one made of ordinary words ("heads and her notes" for Hetzner notes) only
//! where a name goes, and only if there's enough of it: one short word ("it" for iTerm, "win" for
//! Nguyen) is too likely meant as said ("close it", "did I win").

use std::collections::BTreeMap;

/// The most words a name may have to be worth hearing.
const MAX_WORDS: usize = 4;
/// The most names kept (the oldest go first).
const MAX_NAMES: usize = 2_000;
/// The most fixes used per utterance (the newest names' first): what keeps it a lookup. 500
/// learned pairs measured +1 ms an utterance; a full store unbounded, +12 ms.
pub const MAX_PAIRS: usize = 400;
/// The most heard forms used per name (the recognizer's own reading first).
const FORMS_PER_NAME: usize = 4;

/// Is `name` worth saying to the recognizer: short, and with a word English doesn't have
/// (`is_word` knows the dictionary), and not a timestamp or a code?
pub fn worth_hearing(name: &str, is_word: impl Fn(&str) -> bool) -> bool {
    let words: Vec<&str> = name.split_whitespace().collect();
    if words.is_empty() || words.len() > MAX_WORDS || name.chars().count() > 40 {
        return false;
    }
    let numbers = words.iter().filter(|w| w.chars().any(|c| c.is_ascii_digit())).count();
    // "Screenshot 2026-12-19 at 18.56.33", "IMG_4471": dates, times and codes, not names.
    if numbers > 1 || words.iter().any(|w| w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| !c.is_alphanumeric())) {
        return false;
    }
    if words.iter().any(|w| w.contains('_') || w.chars().filter(|c| c.is_ascii_digit()).count() > 4) {
        return false;
    }
    words.iter().any(|w| {
        let letters: String = w.chars().filter(|c| c.is_alphabetic()).collect();
        letters.chars().count() >= 3 && letters.chars().count() == w.trim_matches(|c: char| !c.is_alphanumeric()).chars().count() && !is_word(&letters.to_lowercase())
    })
}

/// Whether `word` (lowercase) is English, `has` being a word list like the Mac's
/// (`/usr/share/dict/words`, Webster's of 1934): it has no plurals, verb endings or words newer
/// than it ("calls", "opened", "email"), and a heard form with one of those mustn't count as a
/// name and be fixed in everything the user says.
pub fn is_english(word: &str, has: impl Fn(&str) -> bool) -> bool {
    if has(word) || NEWER.contains(&word) {
        return true;
    }
    let stems = [("ies", "y"), ("es", ""), ("s", ""), ("ed", ""), ("ed", "e"), ("ing", ""), ("ing", "e"), ("'s", "")];
    stems.iter().any(|(end, add)| {
        word.strip_suffix(end).is_some_and(|stem| {
            let stem = format!("{stem}{add}");
            stem.len() >= 2 && (has(&stem) || NEWER.contains(&stem.as_str()))
        })
    })
}

/// Everyday words the Mac's word list is too old for.
const NEWER: &[&str] = &[
    "email", "online", "offline", "app", "website", "okay", "download", "upload", "desktop", "laptop", "inbox", "internet", "web",
    "blog", "podcast", "wifi", "login", "logout", "screenshot", "spreadsheet", "smartphone", "iphone", "ipad", "google", "gmail",
    "youtube", "selfie", "emoji", "text", "texting", "tab", "browser", "username", "password", "chat", "zoom", "video", "playlist",
    "todo", "calendar", "folder", "file", "backup", "update", "settings", "photo", "tweet", "facetime", "airdrop", "icloud",
];

/// What a system voice says for `name`: a short request, so it's heard as it would be. One
/// line: the helper reads a sentence a line (a file name may hold a tab or a line break).
pub fn sentence(carrier: &str, name: &str) -> String {
    let name = name.split(|c: char| c.is_control()).filter(|p| !p.trim().is_empty()).map(str::trim).collect::<Vec<_>>().join(" ");
    format!("{carrier} {name}.")
}

/// The ways the recognizer heard the name in a [`sentence`]: its own reading, then each
/// segment read its other ways in turn; the carrier word dropped, end punctuation trimmed.
pub fn heard_forms(segs: &[Vec<String>]) -> Vec<String> {
    let best: Vec<&str> = segs.iter().filter_map(|s| s.first().map(String::as_str)).collect();
    let mut readings = vec![best.concat()];
    for (i, seg) in segs.iter().enumerate() {
        for alt in seg.iter().skip(1) {
            let mut r = best.clone();
            r[i] = alt;
            readings.push(r.concat());
        }
    }
    let mut out: Vec<String> = vec![];
    for r in readings {
        // The carrier is one word, whatever it was heard as ("Messaging when?").
        let rest = r.trim().split_once(char::is_whitespace).map_or("", |(_, rest)| rest);
        let form = rest.trim().trim_end_matches(['.', ',', '?', '!']).trim().to_string();
        if !form.is_empty() && form.split_whitespace().count() <= MAX_WORDS && !out.iter().any(|o| o.eq_ignore_ascii_case(&form)) {
            out.push(form);
        }
    }
    out
}

/// The names heard so far, each with how it came out (none: it was heard right).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    /// Name → (heard form, fixed anywhere), in the order they were heard.
    names: BTreeMap<String, Vec<(String, bool)>>,
    order: Vec<String>,
}

impl Heard {
    pub fn knows(&self, name: &str) -> bool {
        self.names.contains_key(name)
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// `name` came out as `forms` (see [`heard_forms`]). Forms that are the name itself (but for
    /// case and punctuation) teach nothing.
    pub fn add(&mut self, name: &str, forms: &[String], is_word: impl Fn(&str) -> bool) {
        let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
        let entry: Vec<(String, bool)> = forms
            .iter()
            .filter(|f| letters(f) != letters(name) && !letters(f).is_empty())
            .map(|f| {
                let anywhere = f.split_whitespace().any(|w| {
                    let l: String = w.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).collect();
                    !l.is_empty() && !is_word(&l)
                });
                (f.clone(), anywhere)
            })
            .filter(|(f, anywhere)| *anywhere || stands_out(f))
            .collect();
        let known = self.names.get_mut(name);
        match known {
            Some(old) => {
                for f in entry {
                    if !old.iter().any(|(o, _)| o.eq_ignore_ascii_case(&f.0)) {
                        old.push(f);
                    }
                }
            }
            None => {
                self.names.insert(name.to_string(), entry);
                self.order.push(name.to_string());
            }
        }
        while self.order.len() > MAX_NAMES {
            let old = self.order.remove(0);
            self.names.remove(&old);
        }
    }

    /// (heard, meant, anywhere) for `Vocab::add_learned`.
    /// At most [`MAX_PAIRS`]: the newest names' first, each with its first few forms.
    pub fn pairs(&self) -> Vec<(String, String, bool)> {
        self.order
            .iter()
            .rev()
            .flat_map(|n| self.names[n].iter().take(FORMS_PER_NAME).map(move |(h, a)| (h.clone(), n.clone(), *a)))
            .take(MAX_PAIRS)
            .collect()
    }

    /// `name<TAB>heard<TAB>anywhere (0|1)` a line; a name heard right has one line with no form.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for n in &self.order {
            let forms = &self.names[n];
            if forms.is_empty() {
                out.push_str(&format!("{n}\t\t0\n"));
            }
            for (h, a) in forms {
                out.push_str(&format!("{n}\t{h}\t{}\n", u8::from(*a)));
            }
        }
        out
    }

    pub fn from_text(text: &str) -> Heard {
        let mut h = Heard::default();
        for line in text.lines() {
            let cols: Vec<&str> = line.split('\t').collect();
            let [name, heard, anywhere] = cols[..] else { continue };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            if !h.names.contains_key(name) {
                h.names.insert(name.to_string(), vec![]);
                h.order.push(name.to_string());
            }
            let heard = heard.trim();
            if !heard.is_empty() {
                if let Some(f) = h.names.get_mut(name) {
                    f.push((heard.to_string(), anywhere.trim() == "1"));
                }
            }
        }
        h
    }
}

/// Ordinary words that could only be a name where one goes: enough of them to be unlikely as
/// anything else. Never one short word or only little ones ("it" for iTerm: "close it").
fn stands_out(form: &str) -> bool {
    const LITTLE: &[&str] = &["a", "an", "the", "it", "to", "on", "in", "of", "and", "i", "me", "my", "is", "at", "for", "with"];
    let words: Vec<String> = form.split_whitespace().map(|w| w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()).filter(|w: &String| !w.is_empty()).collect();
    let letters: usize = words.iter().map(|w| w.chars().count()).sum();
    words.len() >= 2 && letters >= 6 && !words.iter().all(|w| LITTLE.contains(&w.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_word(w: &str) -> bool {
        ["walsh", "kelly", "budget", "notes", "message", "win", "when", "eva", "screenshot", "at", "the", "tax", "return", "and", "her", "heads", "a", "it", "time", "earn"].contains(&w)
    }

    fn segs(s: &[&[&str]]) -> Vec<Vec<String>> {
        s.iter().map(|seg| seg.iter().map(|x| x.to_string()).collect()).collect()
    }

    #[test]
    fn names_worth_hearing_have_a_word_english_doesnt() {
        for n in ["Saoirse Walsh", "Hetzner notes", "Figma", "Mokhles résumé", "Q3 Wojciech"] {
            assert!(worth_hearing(n, is_word), "{n}");
        }
        for n in ["Budget 2026", "Tax return", "Screenshot 2026-12-19 at 18.56.33", "IMG_4471", "a b", "Kelly", "one two three four five", "invoice-4471"] {
            assert!(!worth_hearing(n, is_word), "{n}");
        }
    }

    #[test]
    fn plurals_and_new_words_are_english_too() {
        // Like the Mac's word list (Webster's, 1934): no plurals or verb endings, no "email".
        let webster = |w: &str| ["call", "note", "file", "head", "open", "and", "her", "budget", "study", "walsh"].contains(&w);
        for w in ["calls", "notes", "files", "heads", "opened", "opening", "studies", "email", "emails", "app", "online", "okay", "download", "desktop", "inbox", "website"] {
            assert!(is_english(w, webster), "{w}");
        }
        for w in ["sersha", "hetzner", "wojciech", "figma"] {
            assert!(!is_english(w, webster), "{w}");
        }
        // So a name heard as an ordinary word with an ending isn't fixed in everything said.
        let mut h = Heard::default();
        h.add("Kols", &["calls".into()], |w| is_english(w, webster));
        h.add("Nouts", &["notes".into()], |w| is_english(w, webster));
        h.add("Emel", &["email".into()], |w| is_english(w, webster));
        assert!(h.pairs().is_empty(), "{:?}", h.pairs());
        assert!(!worth_hearing("Meeting notes", |w| is_english(w, |x| ["meeting", "note"].contains(&x))));
    }

    #[test]
    fn a_name_is_one_line_to_the_helper() {
        // A file name may hold a tab or a line break: one sentence, one line, one answer.
        assert_eq!(sentence("Open", "Notes\nfrom\tSaoirse"), "Open Notes from Saoirse.");
    }

    #[test]
    fn what_was_heard_without_the_carrier() {
        let s = segs(&[&["Message"], &[" Sersha", " Sercha"], &[" Walsh."]]);
        assert_eq!(heard_forms(&s), ["Sersha Walsh", "Sercha Walsh"]);
        let s = segs(&[&["Messaging", "messaging"], &[" when?", " when.", " Gwen."]]);
        assert_eq!(heard_forms(&s), ["when", "Gwen"], "the carrier whatever it was heard as");
        assert_eq!(sentence("Message", "Saoirse Walsh"), "Message Saoirse Walsh.");
    }

    #[test]
    fn odd_words_go_anywhere_ordinary_ones_only_where_a_name_goes() {
        let mut h = Heard::default();
        h.add("Saoirse Walsh", &["Sersha Walsh".into(), "Saoirse Walsh".into()], is_word);
        h.add("Nguyen", &["win".into(), "when".into()], is_word);
        h.add("Hetzner notes", &["heads and her notes".into()], is_word);
        h.add("Budget", &["budget".into()], is_word);
        assert_eq!(
            h.pairs(),
            [("heads and her notes", "Hetzner notes", false), ("Sersha Walsh", "Saoirse Walsh", true)].map(|(a, b, c)| (a.to_string(), b.to_string(), c)),
            "one ordinary word (win) is too likely to be meant as said"
        );
        assert!(h.knows("Nguyen"));
        assert!(h.knows("Budget"), "heard right: known, nothing to fix");
    }

    #[test]
    fn little_ordinary_words_never_stand_for_a_name() {
        // Measured: "Open iTerm." came out "Open it", "Open time", "Open a time", "Open it earn".
        // "Close it" must stay "Close it".
        let mut h = Heard::default();
        let forms = ["it", "time", "a time", "it earn", "it, Ern", "heads and her notes"].map(String::from);
        h.add("iTerm", &forms, is_word);
        let kept: Vec<String> = h.pairs().into_iter().map(|p| p.0).collect();
        assert_eq!(kept, ["it earn", "it, Ern", "heads and her notes"]);
    }

    #[test]
    fn saved_and_read_back() {
        let mut h = Heard::default();
        h.add("Saoirse Walsh", &["Sersha Walsh".into()], is_word);
        h.add("Figma", &[], is_word);
        h.add("Saoirse Walsh", &["Theirsha Walsh".into(), "sersha walsh".into()], is_word);
        let back = Heard::from_text(&h.to_text());
        assert_eq!(back.pairs(), h.pairs());
        assert!(back.knows("Figma"));
        assert_eq!(back.len(), 2);
        assert_eq!(Heard::from_text("junk\nname only\n\t\t1\n").len(), 0);
    }

    #[test]
    fn what_an_utterance_looks_through_stays_small() {
        let mut h = Heard::default();
        for i in 0..MAX_NAMES {
            let forms: Vec<String> = (0..6).map(|j| format!("Zorbex{i}x{j} Quint")).collect();
            h.add(&format!("Name{i}"), &forms, is_word);
        }
        let pairs = h.pairs();
        assert_eq!(pairs.len(), MAX_PAIRS);
        assert_eq!(pairs[0].1, format!("Name{}", MAX_NAMES - 1), "the newest names first");
        assert!(pairs.iter().filter(|p| p.1 == pairs[0].1).count() <= FORMS_PER_NAME);
    }

    #[test]
    fn the_oldest_names_go_when_full() {
        let mut h = Heard::default();
        for i in 0..MAX_NAMES + 5 {
            h.add(&format!("Name{i}"), &[], is_word);
        }
        assert_eq!(h.len(), MAX_NAMES);
        assert!(!h.knows("Name0") && h.knows(&format!("Name{}", MAX_NAMES + 4)));
    }
}
