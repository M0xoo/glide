//! Words the user says about their screen, corrected to what's really there.
//!
//! A recognizer doesn't know the screen: "click reply all" comes out right, "click Figma" may
//! come out "click sigma", "down arrow" as "Down Arab", "TextEdit" as "text it". Glide does
//! know: app names, keys, its own commands, and the labels of what's on screen. So what was
//! heard (the recognizer's best guess and its alternatives) is matched against that
//! vocabulary by sound and spelling, and a close match replaces the words it stands for.
//!
//! Fast and deterministic (no model): a phonetic key per word (roughly how it sounds, not how
//! it's spelled) and an edit distance over keys. Careful: only phrases that read like
//! something to act on get corrected (after "click", "open", "press", … or said on their own),
//! and a short name must match closely, so ordinary speech stays as said.

/// What a vocabulary entry is; labels and apps are what get corrected after an action word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    App,
    /// Something on screen: a button, a tab, a menu item, a file.
    Label,
    Key,
    /// One of Glide's own commands ("keep going", "down arrow").
    Command,
    /// Something this user said that was heard wrong before, and what they meant: matched by how
    /// it was heard ("sigma"), written as meant ("Figma"), wherever it's said.
    Learned,
}

#[derive(Clone, Debug)]
struct Entry {
    text: String,
    kind: Kind,
    words: usize,
    key: Vec<char>,
    letters: Vec<char>,
    /// A learned word corrected more than once: fixed wherever it's said.
    anywhere: bool,
}

/// Everything Glide expects to hear.
#[derive(Clone, Debug, Default)]
pub struct Vocab {
    entries: Vec<Entry>,
    /// The entries' letters, to skip duplicates without a scan.
    seen: std::collections::HashSet<Vec<char>>,
    /// Learned entries by the first character of their sound key and of their letters.
    learned: std::collections::HashMap<char, Vec<usize>>,
    /// Whether a word (lowercase) is in the Mac's word list: real words said are matched to a
    /// learned mishearing by spelling only.
    is_word: Option<fn(&str) -> bool>,
}

impl Vocab {
    pub fn new() -> Vocab {
        Vocab::default()
    }

    /// Add names (blank ones and duplicates are skipped).
    pub fn add<S: AsRef<str>>(&mut self, kind: Kind, names: impl IntoIterator<Item = S>) -> &mut Vocab {
        for name in names {
            let text = name.as_ref().trim();
            let letters: Vec<char> = letters_of(text).chars().collect();
            let words = spoken_words(text).len();
            // One- and two-letter names ("OK", "X") match too much by sound.
            if letters.len() < 3 || words == 0 || words > MAX_WORDS || !self.seen.insert(letters.clone()) {
                continue;
            }
            self.entries.push(Entry { text: text.to_string(), kind, words, key: sound_key(text).chars().collect(), letters, anywhere: false });
        }
        self
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Add what the user corrected before, as `(heard, meant, anywhere)`, most used first: the
    /// heard words are matched closely and become what was meant, after an action word ("open
    /// sigma") or said on their own, and with `anywhere` (corrected more than once) wherever
    /// they're said: one "no, I said bag" mustn't turn every "big" into "bag". The first
    /// [`LEARNED_NAMES`] meant words are added as names too, so other mishearings of them match
    /// after an action word (all of them would slow every utterance).
    /// The word list to tell real words from mishearings ("go to" is two words, not "goddo",
    /// a guess at how Godot is heard).
    pub fn with_words(&mut self, is_word: fn(&str) -> bool) -> &mut Vocab {
        self.is_word = Some(is_word);
        self
    }

    pub fn add_learned<S: AsRef<str>>(&mut self, pairs: impl IntoIterator<Item = (S, S, bool)>) -> &mut Vocab {
        for (i, (heard, meant, anywhere)) in pairs.into_iter().enumerate() {
            let (heard, meant) = (heard.as_ref().trim(), meant.as_ref().trim());
            let letters: Vec<char> = letters_of(heard).chars().collect();
            let words = spoken_words(heard).len();
            if letters.len() < 3 || words == 0 || words > MAX_WORDS || meant.is_empty() || !self.seen.insert(letters.clone()) {
                continue;
            }
            let key: Vec<char> = sound_key(heard).chars().collect();
            let at = self.entries.len();
            for c in [key.first(), letters.first()].into_iter().flatten() {
                let bucket = self.learned.entry(*c).or_default();
                if !bucket.contains(&at) {
                    bucket.push(at);
                }
            }
            self.entries.push(Entry { text: meant.to_string(), kind: Kind::Learned, words, key, letters, anywhere });
            // A name like those on screen only once corrected more than once: as a label it
            // matches anything that sounds like it ("bug" for a once-learned "bag").
            if anywhere && i < LEARNED_NAMES {
                self.add(Kind::Label, [meant]);
            }
        }
        self
    }
}

impl Vocab {
    /// What Glide always expects to hear, plus the apps on this Mac and what's on screen.
    pub fn for_glide(apps: &[String], on_screen: &[String]) -> Vocab {
        let mut v = Vocab::new();
        v.add(Kind::App, apps);
        // "Google Chrome" is said "Chrome", "Microsoft Word" "Word".
        v.add(Kind::App, apps.iter().filter_map(|a| short_name(a)));
        v.add(Kind::Label, on_screen);
        v.add(Kind::Key, KEYS);
        v.add(Kind::Command, COMMANDS);
        v
    }
}

/// An app's name without its maker ("Google Chrome" → "Chrome"), if it has one.
pub fn short_name(app: &str) -> Option<&str> {
    let (maker, rest) = app.split_once(' ')?;
    (APP_MAKERS.contains(&maker) && !rest.trim().is_empty()).then(|| rest.trim())
}

/// Makers whose name people leave off their apps.
const APP_MAKERS: &[&str] = &["Google", "Microsoft", "Adobe", "Apple", "Mozilla", "JetBrains", "Brave", "Opera"];

/// How many learned words also count as names on screen (most used first).
pub const LEARNED_NAMES: usize = 50;

/// Keys people name: said on their own ("escape", "page down").
pub const KEYS: &[&str] = &[
    "escape", "enter", "return", "tab", "space", "delete", "backspace", "page up", "page down", "home", "end", "up arrow", "down arrow",
    "left arrow", "right arrow",
];

/// Glide's own short commands, said on their own.
pub const COMMANDS: &[&str] = &[
    "left", "right", "down", "keep going", "finish it", "continue", "scroll down", "scroll up", "go back", "select all", "zoom in", "zoom out",
    "close this tab", "new tab",
];

/// Entries longer than this are sentences, not names.
const MAX_WORDS: usize = 6;

/// What was heard, corrected.
#[derive(Clone, Debug, PartialEq)]
pub struct Corrected {
    pub text: String,
    /// What was replaced, as (heard, meant).
    pub fixes: Vec<(String, String)>,
    /// Which alternative it came from (0: the recognizer's best guess).
    pub from: usize,
}

/// The best reading of `heard` (best first, then the recognizer's alternatives) given `vocab`.
pub fn correct(heard: &[String], vocab: &Vocab) -> Corrected {
    let first = heard.first().cloned().unwrap_or_default();
    let mut best = Corrected { text: first.clone(), fixes: vec![], from: 0 };
    let mut best_score = f32::MIN;
    for (rank, h) in heard.iter().enumerate().take(MAX_ALTERNATIVES) {
        let (text, fixes, score) = correct_one(h, vocab, rank > 0);
        // An alternative has to be clearly better to beat the recognizer's own first choice.
        let score = score - rank as f32 * RANK_PENALTY;
        if score > best_score + 1e-4 {
            best_score = score;
            best = Corrected { text, fixes, from: rank };
        }
    }
    best
}

const MAX_ALTERNATIVES: usize = 6;
const RANK_PENALTY: f32 = 0.35;

/// One hypothesis: its matches replaced, and how much of it the vocabulary explains.
/// From an `alternative`, Glide's own commands count for little: a reading is picked for
/// naming what's on screen or on the Mac, not for happening to contain "scroll down".
fn correct_one(text: &str, vocab: &Vocab, alternative: bool) -> (String, Vec<(String, String)>, f32) {
    let tokens = tokenize(text);
    if tokens.is_empty() {
        return (text.to_string(), vec![], 0.0);
    }
    // Each run of words, as letters and as sound, computed once.
    let mut windows: Vec<Window> = vec![];
    for len in 1..=(MAX_WORDS + 1).min(tokens.len()) {
        for start in 0..=tokens.len() - len {
            // "the first one", "the next one": which of the things on screen, never a name.
            if tokens[start..start + len].iter().any(|t| ORDINALS.contains(&t.word.as_str())) {
                continue;
            }
            let said: Vec<&str> = tokens[start..start + len].iter().map(|t| t.word.as_str()).collect();
            let said = said.join(" ");
            windows.push(Window {
                start,
                end: start + len,
                letters: letters_of(&said).chars().collect(),
                key: sound_key(&said).chars().collect(),
                alone: surrounded_by(&tokens, start, start + len, &[FILLERS, ACTION_WORDS]),
                app_alone: surrounded_by(&tokens, start, start + len, &[FILLERS, APP_VERBS]),
                bare: surrounded_by(&tokens, start, start + len, &[FILLERS]),
                key_alone: surrounded_by(&tokens, start, start + len, &[FILLERS, KEY_VERBS]),
                after_action: after(&tokens, start, ACTION_WORDS),
                after_app_verb: after(&tokens, start, APP_VERBS),
                right_after_app_verb: start > 0 && SLOT_OPENERS.contains(&tokens[start - 1].word.as_str()),
                only_links: tokens[start..start + len].iter().all(|t| LINKS.contains(&t.word.as_str())),
                english: vocab.is_word.is_some_and(|has| tokens[start..start + len].iter().all(|t| crate::soundalike::is_english(&t.word, has))),
                // "Open the window": an article says a thing follows, not an app.
                app_slot: !(start > 0 && ARTICLES.contains(&tokens[start - 1].word.as_str()))
                    && !APP_VERBS.contains(&tokens[start].word.as_str()) && !(len > 1 && FILLERS.contains(&tokens[start].word.as_str())) && after(&tokens, start, APP_VERBS) && tokens[start + len..].iter().all(|t| FILLERS.contains(&t.word.as_str())),
            });
        }
    }
    let mut row = vec![];
    // Every acceptable match: (start, end, entry, similarity).
    let mut found: Vec<(usize, usize, usize, f32)> = vec![];
    // What this user corrected before first (they win ties), only those starting like the
    // window: hundreds of them cost a lookup each.
    for w in &windows {
        let firsts = [w.key.first(), w.letters.first()];
        let mut done: Vec<usize> = vec![];
        for c in firsts.into_iter().flatten() {
            for &ei in vocab.learned.get(c).into_iter().flatten() {
                if done.contains(&ei) {
                    continue;
                }
                done.push(ei);
                if let Some(sim) = matches(&vocab.entries[ei], w, alternative, &mut row) {
                    found.push((w.start, w.end, ei, sim));
                }
            }
        }
    }
    for (ei, e) in vocab.entries.iter().enumerate() {
        if e.kind == Kind::Learned {
            continue;
        }
        for w in &windows {
            if let Some(sim) = matches(e, w, alternative, &mut row) {
                found.push((w.start, w.end, ei, sim));
            }
        }
    }
    // A word said exactly gives way to a longer name that starts or ends with it and covers
    // it: "down" in "Down Arab" is the start of "down arrow", not the command on its own.
    let entries = &vocab.entries;
    let within = |inner: &(usize, usize, usize, f32), outer: &(usize, usize, usize, f32)| {
        let (a, b) = (&entries[inner.2].text.to_lowercase(), &entries[outer.2].text.to_lowercase());
        outer.0 <= inner.0 && inner.1 <= outer.1 && outer.1 - outer.0 > inner.1 - inner.0 && (b.starts_with(&format!("{a} ")) || b.ends_with(&format!(" {a}")))
    };
    let swallowed: Vec<bool> = found.iter().map(|m| m.3 >= 1.0 && found.iter().any(|o| within(m, o))).collect();
    let mut keep = swallowed.iter().map(|s| !s);
    found.retain(|_| keep.next().unwrap_or(true));
    // Keep the best non-overlapping matches: closest first, then longest.
    found.sort_by(|a, b| b.3.total_cmp(&a.3).then((b.1 - b.0).cmp(&(a.1 - a.0))));
    let mut taken = vec![false; tokens.len()];
    let mut chosen = vec![];
    for (s, e, ei, sim) in found {
        if taken[s..e].iter().any(|t| *t) {
            continue;
        }
        taken[s..e].iter_mut().for_each(|t| *t = true);
        chosen.push((s, e, ei, sim));
    }
    chosen.sort_by_key(|c| c.0);
    let mut out = String::new();
    let mut fixes = vec![];
    let mut copied = 0;
    let mut score = 0.0;
    for (s, e, ei, sim) in chosen {
        let entry = &vocab.entries[ei];
        // What it explains: the words that aren't action words or fillers ("select all"
        // explains "all", Bluetooth explains "Bluetooth": one each).
        let content = tokens[s..e].iter().filter(|t| !ACTION_WORDS.contains(&t.word.as_str()) && !FILLERS.contains(&t.word.as_str())).count();
        let weight = if alternative && entry.kind == Kind::Command { 0.2 } else { 1.0 };
        score += sim * content.max(1) as f32 * weight;
        let (from, to) = (tokens[s].start, tokens[e - 1].end);
        let said = &text[from..to];
        out.push_str(&text[copied..from]);
        // Said as written (case aside): leave it. Split or punctuated ("reply, all"): the name.
        if said.to_lowercase() == entry.text.to_lowercase() {
            out.push_str(said);
        } else {
            out.push_str(&entry.text);
            fixes.push((said.to_string(), entry.text.clone()));
        }
        copied = to;
    }
    out.push_str(&text[copied..]);
    (out, fixes, score)
}

/// How alike window `w` is to entry `e`, if enough to be it (`alternative`: `w` is from one of
/// the recognizer's other readings).
fn matches(e: &Entry, w: &Window, alternative: bool, row: &mut Vec<usize>) -> Option<f32> {
    let len = w.end - w.start;
    if len + 1 < e.words || len > e.words + 1 {
        return None;
    }
    // Said exactly: always a match (it keeps its words from being "corrected" into
    // something else), and changes nothing but how it's written. Not so a learned word: said
    // exactly as it was heard, it still becomes another word, so only where it may.
    if w.letters == e.letters && e.kind != Kind::Learned {
        return Some(1.0);
    }
    let actionable = match e.kind {
        // Keys and Glide's commands are said as such: the whole message ("press
        // escape", "keep going").
        Kind::Key => w.key_alone,
        Kind::Command => w.bare,
        // An app after an app verb ("open", "switch to"), not "delete the last word".
        Kind::App => w.app_alone || w.after_app_verb,
        Kind::Label => w.alone || w.after_action,
        // The user said what it was: like a name, or anywhere once said more than once.
        Kind::Learned => e.anywhere || w.alone || w.after_action,
    };
    if !actionable || w.only_links && !(e.kind == Kind::App && w.app_slot && w.right_after_app_verb) {
        return None;
    }
    // Fewer words than the name ("folder" for New Folder) only if it's nearly it; a
    // name said with no action word only if it's clearly it ("it enter" isn't
    // Automator).
    let mut needed = threshold(e);
    let led_in = match e.kind {
        Kind::App => w.after_app_verb,
        Kind::Label => w.after_action,
        Kind::Key | Kind::Command | Kind::Learned => true,
    };
    if len < e.words || !led_in || e.kind == Kind::Learned {
        needed = needed.max(0.9);
    }
    // "switch to …", "open …" with nothing after the name: that slot holds an app, so a
    // rougher match will do ("switch to it on" is iTerm). Not on top of the
    // recognizer's second guess: two guesses make "switch daytime" FaceTime.
    if e.kind == Kind::App && w.app_slot && len >= e.words && !alternative {
        needed -= APP_SLOT_SLACK;
    }
    // Spelled as the app's name (all but its last letter) and going on: another product named
    // after it ("Chromium", "Slackbot"), not the app misheard.
    if e.kind == Kind::App && w.letters.len() > e.letters.len() && w.letters.starts_with(&e.letters[..e.letters.len() - 1]) {
        return None;
    }
    // The recognizer ran a syllable or two past the name in the app's slot ("open Chronodan"
    // for Chrome): it starts with the whole name's sound and only a short tail follows.
    let tail = w.key.len().saturating_sub(e.key.len());
    if e.kind == Kind::App && w.app_slot && w.right_after_app_verb && !alternative && e.key.len() >= 4 && (1..=MAX_TAIL).contains(&tail) && w.key.starts_with(&e.key) {
        // Close to sure: it beats a rough match of the name's first word alone ("Chrona").
        return Some(TAIL_MATCH);
    }
    // Lengths alone can rule it out (an edit per letter of difference).
    if bound(&w.key, &e.key) < needed && bound(&w.letters, &e.letters) < needed {
        return None;
    }
    // A one-word key or command said alone goes out as a key press, and one-syllable
    // words sound alike ("Dan", "Don", "town" all key as "down"): match it by spelling.
    // So is a short learned word: "big" learned as "bag" isn't "bug". And a learned mishearing
    // where real words were said: "go to" is what the user said, not "goddo" (Godot).
    let by_spelling = e.words == 1 && (matches!(e.kind, Kind::Key | Kind::Command) || e.kind == Kind::Learned && e.letters.len() <= 4)
        || e.kind == Kind::Learned && w.english;
    let sim = if by_spelling {
        ratio(&w.letters, &e.letters, row)
    } else {
        similarity(&w.letters, &w.key, e, row)
    };
    (sim >= needed).then_some(sim)
}

/// Words straight before an app's name ("switch to …", "open …").
const SLOT_OPENERS: &[&str] = &["to", "open", "launch", "start", "quit"];

/// Words that pick one of several things on screen.
const ORDINALS: &[&str] = &["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "last", "next", "previous"];

/// Words before a thing's name, not an app's.
const ARTICLES: &[&str] = &["the", "a", "an", "my", "this", "that", "your", "our", "his", "her", "their"];

/// Sound-key letters the recognizer may add past an app's name in its slot.
const MAX_TAIL: usize = 3;

/// How alike such a name and its tail count as.
const TAIL_MATCH: f32 = 0.95;

/// How much closer to an app name anything said in an app's slot already is.
const APP_SLOT_SLACK: f32 = 0.1;

/// How close a match has to be: short names exactly by sound, longer ones roughly.
fn threshold(e: &Entry) -> f32 {
    match e.key.len() {
        0..=2 => 1.0,
        3..=4 => 0.84,
        5..=7 => 0.78,
        _ => 0.72,
    }
}

/// 0–1: how alike what was said (its letters and sound key) is to the entry.
fn similarity(letters: &[char], key: &[char], e: &Entry, row: &mut Vec<usize>) -> f32 {
    if letters == e.letters.as_slice() {
        return 1.0;
    }
    let by_sound = ratio(key, &e.key, row);
    let by_spelling = ratio(letters, &e.letters, row);
    // Sound decides; spelling breaks ties between sound-alikes.
    (by_sound * 0.75 + by_spelling * 0.25).max(by_spelling)
}

/// Words that say "do something to the thing I name next".
const ACTION_WORDS: &[&str] = &[
    "click", "tap", "press", "hit", "push", "select", "choose", "pick", "open", "launch", "start", "quit", "close", "switch", "to", "go",
    "check", "uncheck", "tick", "untick", "toggle", "turn", "on", "off", "enable", "disable", "show", "hide", "find", "focus",
    "the", "button", "tab", "menu", "in", "into", "on", "use", "expand", "collapse", "drag", "move", "copy", "rename", "delete", "remove",
];

/// Fillers allowed around a phrase said on its own ("uh, Reply All please").
pub(crate) const FILLERS: &[&str] = &["uh", "um", "please", "now", "the", "a", "okay", "ok", "and", "then", "button", "tab", "key"];

/// Words that name an app next.
const APP_VERBS: &[&str] = &["open", "launch", "start", "quit", "close", "switch", "to", "show", "hide", "focus", "use", "bring", "up", "in"];

/// Words said before a key.
const KEY_VERBS: &[&str] = &["press", "hit", "tap", "push", "type"];

/// A run of what was said, ready to compare.
struct Window {
    start: usize,
    end: usize,
    letters: Vec<char>,
    key: Vec<char>,
    /// The whole message, give or take fillers and action words ("click Reply All, please").
    alone: bool,
    /// The whole message, give or take fillers and app verbs ("open Xcode").
    app_alone: bool,
    /// The whole message, give or take fillers only ("keep going, please").
    bare: bool,
    /// The whole message, give or take fillers and "press" ("press escape").
    key_alone: bool,
    /// An action word comes just before it ("click on the Junk folder").
    after_action: bool,
    /// An app verb comes just before it ("switch to Xcode").
    after_app_verb: bool,
    /// After an app verb with only fillers after it: where an app name goes.
    app_slot: bool,
    /// Only little words ("it in", "to it"): never a name unless an app's slot holds nothing else.
    only_links: bool,
    /// Straight after "to", "open"…: "switch to it on" is an app, "switch it on" isn't.
    right_after_app_verb: bool,
    /// Real words only, by the word list (none given: never).
    english: bool,
}

/// Every word before `start` and from `end` on is one of `allowed`.
fn surrounded_by(tokens: &[Token], start: usize, end: usize, allowed: &[&[&str]]) -> bool {
    let ok = |t: &Token| allowed.iter().any(|set| set.contains(&t.word.as_str()));
    tokens[..start].iter().all(ok) && tokens[end..].iter().all(ok)
}

/// The nearest word before `start` that isn't a link or a filler is one of `words` ("click on
/// the …", "open it in …"), at most four words back. "An email to John" isn't: "to" only links,
/// and "email" is no action.
fn after(tokens: &[Token], start: usize, words: &[&str]) -> bool {
    let skip = |w: &str| LINKS.contains(&w) || FILLERS.contains(&w);
    tokens[start.saturating_sub(4)..start].iter().rev().find(|t| !skip(&t.word)).is_some_and(|t| words.contains(&t.word.as_str()))
}

/// Words between an action word and what it names.
pub(crate) const LINKS: &[&str] = &["to", "on", "in", "into", "off", "up", "the", "a", "an", "my", "it", "this", "that", "them", "of"];

pub(crate) struct Token {
    pub(crate) word: String,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// Words with their byte spans; "dot" in "readme dot md" stays a word (it's matched as one).
pub(crate) fn tokenize(text: &str) -> Vec<Token> {
    let mut out = vec![];
    let mut start = None;
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        let part = c.is_alphanumeric() || c == '\'' || c == '-';
        match (part, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                let word = text[s..i].trim_matches(['\'', '-']).to_lowercase();
                if !word.is_empty() {
                    out.push(Token { word, start: s, end: i });
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// The words a name is said as: "README.md" → readme dot md, "Wi-Fi" → wi fi, "Q3" → q three.
pub(crate) fn spoken_words(text: &str) -> Vec<String> {
    let mut out = vec![];
    for raw in text.split(|c: char| c.is_whitespace() || c == '-' || c == '_' || c == '/') {
        for (i, part) in raw.split('.').enumerate() {
            if i > 0 {
                out.push("dot".to_string());
            }
            let mut word = String::new();
            for c in part.chars() {
                if c.is_ascii_digit() {
                    if !word.is_empty() {
                        out.push(std::mem::take(&mut word));
                    }
                    out.push(DIGITS[c as usize - '0' as usize].to_string());
                } else if c.is_alphanumeric() || c == '\'' {
                    word.extend(c.to_lowercase());
                }
            }
            if !word.is_empty() {
                out.push(word);
            }
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

const DIGITS: [&str; 10] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];

/// The letters of what's said, spaces and punctuation dropped: "Reply All" → replyall.
pub(crate) fn letters_of(text: &str) -> String {
    spoken_words(text).concat().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Roughly how it sounds: consonants by sound class, vowels folded, spaces dropped. "Figma" and
/// "sigma" differ by one sound; "arrow" and "Arab" by one; "TextEdit" and "text it" are close.
pub(crate) fn sound_key(text: &str) -> String {
    let s: Vec<char> = letters_of(text).chars().collect();
    let mut key = String::new();
    let mut i = 0;
    let at = |j: usize| s.get(j).copied().unwrap_or(' ');
    let vowel = |c: char| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
    while i < s.len() {
        let c = s[i];
        let next = at(i + 1);
        let (code, used) = match c {
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' => (if i == 0 || !vowel(at(i - 1)) { "A" } else { "" }, 1),
            'p' if next == 'h' => ("F", 2),
            'g' if next == 'h' => ("", 2),
            'c' if next == 'k' => ("K", 2),
            'c' if next == 'h' => ("X", 2),
            's' if next == 'h' => ("X", 2),
            't' if next == 'h' => ("0", 2),
            'w' if next == 'h' => ("W", 2),
            'k' if next == 'n' && i == 0 => ("N", 2),
            'w' if next == 'r' && i == 0 => ("R", 2),
            'q' => ("K", if next == 'u' { 2 } else { 1 }),
            'c' if matches!(next, 'e' | 'i' | 'y') => ("S", 1),
            'c' | 'k' | 'g' => ("K", 1),
            'x' => ("KS", 1),
            'z' | 's' => ("S", 1),
            'b' | 'p' => ("P", 1),
            'd' | 't' => ("T", 1),
            'f' | 'v' => ("F", 1),
            'j' => ("J", 1),
            'h' => (if i == 0 || vowel(at(i - 1)) && vowel(next) { "H" } else { "" }, 1),
            'w' => (if vowel(next) { "W" } else { "" }, 1),
            'm' | 'n' => ("N", 1),
            'l' => ("L", 1),
            // Unsounded after a vowel in most accents ("iTerm" is "it-um"): only before one.
            'r' if i > 0 && vowel(at(i - 1)) && !vowel(next) => ("", 1),
            'r' => ("R", 1),
            c if c.is_ascii_digit() => ("", 1),
            _ => ("", 1),
        };
        // Doubled sounds ("ll", "tt") count once.
        if !key.ends_with(code) || code.is_empty() || code == "A" && !key.ends_with('A') {
            key.push_str(code);
        }
        i += used;
    }
    key
}

/// The best [`ratio`] two strings of these lengths could have.
fn bound(a: &[char], b: &[char]) -> f32 {
    let (la, lb) = (a.len(), b.len());
    let longest = la.max(lb);
    if longest == 0 {
        return 1.0;
    }
    1.0 - la.abs_diff(lb) as f32 / longest as f32
}

/// 1 − edit distance / longer length (`row` is scratch space, reused between calls).
pub(crate) fn ratio(a: &[char], b: &[char], row: &mut Vec<usize>) -> f32 {
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 1.0;
    }
    row.clear();
    row.extend(0..=b.len());
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(ca != cb)).min(above + 1).min(row[j] + 1);
            diagonal = above;
        }
    }
    1.0 - row[b.len()] as f32 / longest as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab() -> Vocab {
        let mut v = Vocab::new();
        v.add(Kind::App, ["TextEdit", "Figma", "Xcode", "Slack", "System Settings", "Notion", "iTerm"]);
        v.add(Kind::Label, ["Reply All", "Archive", "Junk", "New Folder", "README.md", "Pull requests", "Wi-Fi"]);
        v.add(Kind::Key, ["down arrow", "escape", "page down"]);
        v.add(Kind::Command, ["keep going"]);
        v
    }

    fn fix(heard: &[&str]) -> String {
        correct(&heard.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &vocab()).text
    }

    #[test]
    fn misheard_names_after_an_action_word_are_corrected() {
        assert_eq!(fix(&["Open sigma."]), "Open Figma.");
        assert_eq!(fix(&["Open text it."]), "Open TextEdit.");
        assert_eq!(fix(&["Click reply, all."]), "Click Reply All.");
        assert_eq!(fix(&["Switch to X code."]), "Switch to Xcode.");
        assert_eq!(fix(&["Click read me dot MD."]), "Click README.md.");
        assert_eq!(fix(&["open the junk folder"]), "open the junk folder", "right, case aside");
    }

    #[test]
    fn keys_and_commands_said_alone() {
        assert_eq!(fix(&["Down Arab."]), "down arrow.");
        assert_eq!(fix(&["Down error"]), "down arrow");
        assert_eq!(fix(&["Keep growing."]), "keep going.");
        assert_eq!(fix(&["It enter."]), "It enter.", "not an app said on its own");
        assert_eq!(fix(&["Switch to on."]), "Switch to on.", "a command must be said on its own");
    }

    #[test]
    fn what_the_user_corrected_before_is_fixed_anywhere() {
        let mut v = vocab();
        v.add_learned([("Moe calls", "Mokhles", true), ("glide", "Glide", true), ("big", "bag", false)]);
        let fix = |t: &str| correct(&[t.to_string()], &v).text;
        // Corrected more than once: not after an action word, not a name on screen, still what
        // they meant.
        assert_eq!(fix("Send an email to Moe calls about lunch."), "Send an email to Mokhles about lunch.");
        // Corrected once: only where a name goes.
        assert_eq!(fix("Make the text big please"), "Make the text big please");
        assert_eq!(fix("Click big."), "Click bag.");
        assert_eq!(fix("That's a big file."), "That's a big file.");
        // Nor do other words that sound like what was meant: once isn't enough to make "bag" a
        // name ("bug" and "bag" differ only in a vowel).
        assert_eq!(fix("Open the bug tracker."), "Open the bug tracker.");
        assert_eq!(fix("Click beg."), "Click beg.");
        // Other mishearings of the learned word match after an action word, like a label.
        assert_eq!(fix("Open Mokless."), "Open Mokhles.");
        // Only close to how it was heard: "Moe called" stays.
        assert_eq!(fix("Moe called me."), "Moe called me.");
    }

    #[test]
    fn an_alternative_that_names_the_screen_wins() {
        let got = correct(&["Click reply, or.".into(), "Click reply all.".into()], &vocab());
        assert_eq!(got.text, "Click reply all.");
        assert_eq!(got.from, 1);
    }

    #[test]
    fn what_is_on_screen_beats_a_longer_command() {
        let mut v = vocab();
        v.add(Kind::Label, ["Bluetooth", "Show Package Contents"]);
        v.add(Kind::App, ["Contacts", "Passwords"]);
        v.add(Kind::Command, ["select all"]);
        let got = |h: &[&str]| correct(&h.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &v).text;
        assert_eq!(got(&["Select Bluetooth", "select all"]), "Select Bluetooth");
        assert_eq!(got(&["Play Show Package Contents"]), "Play Show Package Contents");
        assert_eq!(got(&["Delete the last word"]), "Delete the last word", "delete isn't an app verb");
        assert_eq!(got(&["Scroll to the bottom.", "Scroll down the button."]), "Scroll to the bottom.", "not for a command");
    }

    #[test]
    fn ordinary_speech_is_left_alone() {
        for s in ["Reply to Sana saying I'll be late.", "What's the weather in Lisbon?", "I need some slack in the schedule", "Archive is a nice word"] {
            assert_eq!(fix(&[s]), s, "{s}");
        }
    }

    #[test]
    fn what_the_user_dictates_is_not_turned_into_a_label() {
        // "Join" is a button on screen (a call); "to John" and "type John" are content.
        let mut v = vocab();
        v.add(Kind::Label, ["Join"]);
        let got = |h: &str| correct(&[h.to_string()], &v).text;
        assert_eq!(got("Write an email to John about the budget"), "Write an email to John about the budget");
        assert_eq!(got("Type John is late"), "Type John is late");
        assert_eq!(got("Click Jon"), "Click Join", "after a real action word it's the button");
        assert_eq!(got("Click on the Jon button"), "Click on the Join button");
        assert_eq!(got("Open it in X code"), "Open it in Xcode", "the verb a few linking words back");
    }

    #[test]
    fn an_app_slot_takes_a_rougher_match() {
        let v = Vocab::for_glide(&["iTerm".into(), "Figma".into(), "Slack".into(), "Xcode".into(), "Notes".into(), "FaceTime".into()], &[]);
        let got = |h: &str| correct(&[h.to_string()], &v).text;
        assert_eq!(got("Switch to it on."), "Switch to iTerm.", "said without the R");
        assert_eq!(got("Quit snack."), "Quit Slack.");
        assert_eq!(got("Switch to time."), "Switch to time.", "the slot is after “to”, not “to time”");
        assert_eq!(got("Switch to the time."), "Switch to the time.", "nor “the time”");
        // Not a slot: the words go on, or the little words belong to the sentence.
        assert_eq!(got("Switch it on."), "Switch it on.");
        assert_eq!(got("Open it in X code"), "Open it in Xcode");
        assert_eq!(got("Turn it on."), "Turn it on.");
        assert_eq!(got("Switch to dark mode."), "Switch to dark mode.");
        assert_eq!(got("Open a new window."), "Open a new window.");
        assert_eq!(got("Quit it."), "Quit it.");
        assert_eq!(got("Open the snack menu"), "Open the snack menu");
    }

    #[test]
    fn an_app_is_known_by_its_short_name_too() {
        // Installed as "Google Chrome", said as "Chrome".
        let v = Vocab::for_glide(&["Google Chrome".into(), "Microsoft Word".into(), "Notes".into()], &[]);
        let got = |h: &str| correct(&[h.to_string()], &v).text;
        assert_eq!(got("Open Krome."), "Open Chrome.");
        assert_eq!(got("Open chrome."), "Open chrome.");
        assert_eq!(got("Switch to word."), "Switch to word.");
        assert_eq!(got("Open Google Chrome."), "Open Google Chrome.");
    }

    #[test]
    fn an_app_heard_with_a_short_tail_is_still_the_app() {
        // The recognizer ran on past the name: "Chronodan", "Chrona Dan" for "Chrome".
        let v = Vocab::for_glide(&["Google Chrome".into(), "Slack".into(), "Notes".into()], &[]);
        let got = |h: &str| correct(&[h.to_string()], &v).text;
        assert_eq!(got("Open Chronodan."), "Open Chrome.");
        assert_eq!(got("Open Chrona Dan."), "Open Chrome.");
        // Not when more is said, nor outside the app's slot.
        assert_eq!(got("Open Slack channel."), "Open Slack channel.");
        assert_eq!(got("The chronology is wrong."), "The chronology is wrong.");
        assert_eq!(got("Open the notes app."), "Open the notes app.");
        // Another product named after the app is spelled with its name: not a mishearing of it.
        for other in ["Open Chromium.", "Open Chromebook.", "Open Slackbot.", "Switch to Slackbot.", "Open Notesnook."] {
            assert_eq!(got(other), other);
        }
    }

    #[test]
    fn real_words_said_are_not_a_mishearing_that_sounds_like_them() {
        fn is_word(w: &str) -> bool {
            ["go", "to", "this", "and", "click", "on", "read", "my", "note", "open", "sigma"].contains(&w)
        }
        let mut v = vocab();
        v.with_words(is_word).add_learned([("goddo", "Godot", true), ("sigma", "Figma", true), ("Chronodan", "Chrome", true)]);
        let fix = |heard: &str| correct(&[heard.to_string()], &v).text;
        // The user's own words, from their log: "goddo" was a guess at how Godot is heard.
        assert_eq!(fix("Go to this and click on read my notes."), "Go to this and click on read my notes.");
        // What was learned still applies where it was heard.
        assert_eq!(fix("Open goddo"), "Open Godot");
        assert_eq!(fix("Open sigma"), "Open Figma");
        assert_eq!(fix("Open Chrona Dan"), "Open Chrome");
    }

    #[test]
    fn a_thing_after_the_is_not_an_app_misheard() {
        // "Open the window" sounds a little like "open Finder", but "the" says a thing follows.
        let v = Vocab::for_glide(&["Finder".into(), "Slack".into(), "Notes".into()], &[]);
        let got = |h: &str| correct(&[h.to_string()], &v).text;
        assert_eq!(got("Open the window."), "Open the window.");
        assert_eq!(got("Close the window"), "Close the window");
        assert_eq!(got("Open my folder."), "Open my folder.");
        assert_eq!(got("Open the Finder."), "Open the Finder.", "said right, it stays");
        assert_eq!(got("Quit snack."), "Quit Slack.", "no article: still the app slot");
    }

    #[test]
    fn which_one_is_never_a_name() {
        // Heard live: "Open the first one." went out as "Open the FaceTime."
        let v = Vocab::for_glide(&["FaceTime".into(), "Finder".into(), "Notes".into(), "Safari".into()], &[]);
        let got = |h: &str| correct(&[h.to_string()], &v).text;
        assert_eq!(got("Open the first one."), "Open the first one.");
        assert_eq!(got("Open the second one"), "Open the second one");
        assert_eq!(got("Click the last one."), "Click the last one.");
        assert_eq!(got("open the next one"), "open the next one");
        assert_eq!(got("Open face time."), "Open FaceTime.", "the app itself still comes through");
    }

    #[test]
    fn a_name_said_alone_is_not_a_key_press() {
        // "Who should I send it to?" "Dan." must not press the down arrow.
        let v = Vocab::for_glide(&["Safari".into(), "Mail".into()], &["Done".into(), "Send".into(), "Inbox".into()]);
        let got = |h: &str| correct(&[h.to_string()], &v).text;
        for s in ["Dan.", "Don.", "Den.", "Dawn.", "And.", "Riot.", "Lift."] {
            assert_eq!(got(s), s, "{s}");
        }
        assert_eq!(got("Escaped."), "escape.", "a longer one spelled nearly right still is");
        assert_eq!(got("Down."), "Down.");
        assert_eq!(got("Down Arab."), "down arrow.", "two words still go by sound");
        assert_eq!(got("Keep growing."), "keep going.");
    }

    #[test]
    fn a_key_name_beats_the_command_it_starts_with() {
        // Glide's real vocabulary has "down" (a command) as well as "down arrow" (a key).
        let v = Vocab::for_glide(&[], &[]);
        let got = |h: &str| correct(&[h.to_string()], &v).text;
        assert_eq!(got("Down Arab."), "down arrow.");
        assert_eq!(got("Left Arab."), "left arrow.");
        assert_eq!(got("Page Dan."), "page down.");
        assert_eq!(got("Down."), "Down.");
        assert_eq!(got("Left arrow."), "Left arrow.");
    }

    #[test]
    fn empty_and_unusual_input() {
        let v = vocab();
        assert_eq!(correct(&[], &v).text, "");
        for s in ["", "   ", "...", "🙂", "👨‍👩‍👧 click 🙂", "Öffne Safarí", "打开 Safari", "click ﬁgma", "İstanbul", "e\u{301}"] {
            let got = correct(&[s.to_string(), "click Figma".into()], &v);
            assert!(!got.text.is_empty() || s.trim().is_empty() || got.from == 1, "{s:?}");
        }
    }

    #[test]
    fn right_already_is_right() {
        let got = correct(&["Click Reply All.".into()], &vocab());
        assert!(got.fixes.is_empty());
        assert_eq!(got.text, "Click Reply All.");
    }

    #[test]
    fn sound_keys() {
        assert_eq!(sound_key("Figma"), "FAKNA");
        assert_eq!(sound_key("sigma"), "SAKNA");
        assert_eq!(letters_of("README.md"), "readmedotmd");
        assert_eq!(letters_of("Q3 report"), "qthreereport");
    }
}
