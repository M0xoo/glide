//! The small model between the user's voice and the agent: cuts what is being said into its
//! separate actions, while it's still being said, and tells which can start before the rest.
//!
//! "Go to Gmail and reply to Sarah saying I'll open the door and wait" is two actions: `Go to
//! Gmail` (navigation: harmless, whole as it is) and a reply, whose words stay together though
//! they have verbs and an "and" in them.
//!
//! Two linear classifiers over the words around each gap and the piece so far: does a new action
//! start here, and what kind of piece is this. Trained offline (`examples/train_chunker.rs`),
//! weights in `chunker/model.tsv`, built in: nothing to install, no process, no network, and
//! microseconds a call, so it runs on every partial transcript. A small LLM was tried first
//! (docs/chunking.md): hundreds of ms, and it rewrote what was said.
//!
//! What may be *done* with a piece is not the model's call alone: see [`head_start`].

use std::collections::HashMap;
use std::sync::OnceLock;

/// What a piece of speech is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Only goes somewhere (an app, a site, a page): harmless to start before hearing the rest.
    Go,
    /// Anything else asked of Glide.
    Do,
    /// An instruction that carries words to write or tell someone.
    Say,
    /// Chatter, corrections, conditions, answers, cut-off words.
    Other,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Go, Kind::Do, Kind::Say, Kind::Other];
}

/// One action of what was said.
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk {
    /// Its words, as said.
    pub text: String,
    /// Where it starts, in words from the start of what was said.
    pub start: usize,
    pub words: usize,
    pub kind: Kind,
    /// How sure the model is of the kind (0–1).
    pub sure: f32,
    /// How sure it is that a new action starts at this piece (1 for the first).
    pub starts: f32,
}

/// A word as the model sees it.
#[derive(Clone, Debug)]
pub struct Word {
    /// Lowercase, without the punctuation around it.
    pub bare: String,
    /// The mark right before it (on the word before): `_` none, `,` a comma, `.` a stop.
    pub before: char,
}

pub fn words(text: &str) -> Vec<Word> {
    let mut before = '_';
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let bare = raw.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().replace('’', "'");
        if !bare.is_empty() {
            out.push(Word { bare, before });
            before = '_';
        }
        before = match raw.chars().next_back() {
            Some(',' | ';' | ':' | '-' | '–' | '—') => ',',
            Some('.' | '!' | '?' | '…') => '.',
            _ => before,
        };
    }
    out
}

/// Verbs people give Glide, the features' only word list.
const VERBS: &[&str] = &[
    "open", "go", "launch", "start", "switch", "show", "visit", "head", "click", "press", "tap", "select", "pick", "choose", "close", "quit", "type",
    "write", "enter", "search", "find", "look", "get", "check", "read", "tell", "say", "ask", "reply", "send", "email", "message", "text", "post", "share",
    "create", "make", "add", "put", "remove", "delete", "clear", "move", "copy", "paste", "rename", "save", "download", "upload", "play", "pause", "stop",
    "mute", "scroll", "reload", "refresh", "take", "turn", "set", "change", "edit", "fix", "correct", "explain", "summarize", "summarise", "translate",
    "compare", "book", "buy", "order", "schedule", "remind", "run", "install", "try", "use", "keep", "bring", "pull", "give", "help", "let", "draft",
    "attach", "archive", "mark", "star", "like", "follow", "sort", "filter", "drag", "zoom", "resize", "maximize", "minimize", "hide", "merge",
    "commit", "push", "build", "calculate", "count", "highlight", "underline", "bold", "insert", "replace", "undo", "redo", "print", "export", "join",
    "call", "answer", "decline", "accept", "approve", "submit", "log", "sign", "fill", "watch", "listen", "note", "list", "describe", "review", "cancel",
];
const JOINS: &[&str] = &["and", "then", "also", "plus", "after", "next", "now", "please", "afterwards", "finally", "just", "first", "once", "but", "so"];
/// Verbs whose object is words: an "and" after them is more often inside the words.
const WORDY: &[&str] = &[
    "type", "write", "say", "saying", "says", "tell", "telling", "ask", "asking", "reply", "email", "message", "text", "post", "search", "google", "note",
    "remind", "called", "named", "titled", "that", "draft", "caption", "comment",
];

fn is(list: &[&str], w: &str) -> bool {
    list.contains(&w)
}

fn class(w: &str) -> &'static str {
    match w {
        _ if is(JOINS, w) => "J",
        _ if is(VERBS, w) => "V",
        "the" | "a" | "an" | "my" | "this" | "that" | "these" | "those" | "his" | "her" | "its" | "our" | "your" | "their" => "D",
        "to" | "in" | "on" | "for" | "of" | "with" | "from" | "at" | "about" | "into" | "by" | "how" => "P",
        "i" | "you" | "he" | "she" | "we" | "they" | "it" | "me" | "him" | "them" | "us" | "i'll" | "i'm" | "we'll" | "it's" => "R",
        "what" | "what's" | "who" | "when" | "where" | "why" | "which" | "can" | "could" | "is" | "are" | "does" | "did" => "Q",
        "no" | "not" | "don't" | "never" | "nope" | "actually" | "wait" | "sorry" => "N",
        "ok" | "okay" | "yeah" | "yes" | "yep" | "well" | "hey" | "um" | "uh" | "ah" | "hello" | "alright" | "right" | "good" | "great" => "C",
        "" => "E",
        _ => "o",
    }
}

/// Places and things the kind of a piece turns on ("go to my profile", "open a new tab").
const THINGS: &[&str] = &[
    "app", "tab", "tabs", "page", "window", "folder", "site", "website", "task", "home", "back", "up", "down", "profile", "inbox", "settings", "desktop", "section", "top",
    "bottom", "new", "other", "button", "file", "called", "saying", "says", "asking", "until", "if", "because", "or", "than", "as", "there", "here", "one", "all", "both",
    "dark", "screenshot", "volume", "full", "over", "again", "off", "out", "wants", "you're", "let's", "want", "need", "i've", "i'd", "said", "mean", "versus",
];

/// The word as the features name it. Only words that say how a sentence is built are named;
/// any other (names, topics) is just "a word" (`*`), or a site (`@`), so the model can't learn
/// its training set's names and then cut at every name it hasn't met.
fn name(w: &str) -> &str {
    if w.is_empty() || class(w) != "o" || is(THINGS, w) || is(WORDY, w) {
        w
    } else if w.contains('.') {
        "@"
    } else {
        "*"
    }
}

fn count(n: usize) -> &'static str {
    match n {
        0 => "0",
        1 => "1",
        2 => "2",
        3 => "3",
        4..=5 => "4",
        6..=9 => "6",
        _ => "10",
    }
}

/// What the model looks at to say whether a new action starts at word `i`, in the piece that
/// began at word `from`.
pub fn start_features(w: &[Word], from: usize, i: usize) -> Vec<String> {
    let at = |k: isize| usize::try_from(i as isize + k).ok().and_then(|k| w.get(k)).map_or("", |w| name(&w.bare));
    let (w0, w1, w2, p1, p2) = (at(0), at(1), at(2), at(-1), at(-2));
    let m = w[i].before;
    let piece = &w[from..i];
    let head = piece.iter().map(|w| name(&w.bare)).find(|w| !matches!(class(w), "J" | "C")).unwrap_or("");
    let wordy = piece.iter().any(|w| is(WORDY, &w.bare));
    // The first word from here that isn't a join: "and then also search" → "search".
    let lead = w[i..].iter().map(|w| name(&w.bare)).find(|w| class(w) != "J").unwrap_or("");
    let (c0, c1, c2, q1, q2, cl, ch) = (class(w0), class(w1), class(w2), class(p1), class(p2), class(lead), class(head));
    let n = count(piece.len());
    vec![
        "bias".into(),
        format!("w0={w0}"),
        format!("w1={w1}"),
        format!("p1={p1}"),
        format!("w01={w0} {w1}"),
        format!("p1w0={p1} {w0}"),
        format!("m={m}"),
        format!("mw0={m}{w0}"),
        format!("mc={m}{c0}{c1}"),
        format!("c={q1}{c0}{c1}"),
        format!("cc={q2}{q1}{c0}{c1}{c2}"),
        format!("lead={lead}"),
        format!("c0lead={c0}{lead}"),
        format!("mlead={m}{c0}{cl}"),
        format!("head={head}"),
        format!("headc={head} {c0}{cl}"),
        format!("chc={ch}{c0}{cl}{m}"),
        format!("wordy={wordy}{m}{c0}{cl}"),
        format!("wordylead={wordy}{lead}"),
        format!("n={n}"),
        format!("nc={n}{m}{c0}{cl}"),
        format!("q1c={q1}{m}{c0}"),
        format!("p1j={p1}{c0}"),
    ]
}

/// What the model looks at to say what kind of piece `w[from..to]` is.
pub fn kind_features(w: &[Word], from: usize, to: usize) -> Vec<String> {
    let piece = &w[from..to];
    // "And then please go to…" is the same thing as "Go to…".
    let lead = piece.iter().position(|w| !matches!(class(&w.bare), "J" | "C")).unwrap_or(0);
    let at = |k: usize| piece.get(lead + k).map_or("", |w| name(&w.bare));
    let (a, b, c) = (at(0), at(1), at(2));
    let last = piece.last().map_or("", |w| name(&w.bare));
    let verb = piece.iter().map(|w| w.bare.as_str()).find(|w| is(VERBS, w)).unwrap_or("");
    let mut f = vec![
        "bias".into(),
        format!("a={a}"),
        format!("ab={a} {b}"),
        format!("abc={a} {b} {c}"),
        format!("ca={}{}{}", class(a), class(b), class(c)),
        format!("verb={verb}"),
        format!("verb1={}", piece.iter().skip_while(|w| !is(VERBS, &w.bare)).nth(1).map_or("", |w| name(&w.bare))),
        format!("last={last}"),
        format!("clast={}", class(last)),
        format!("n={}", count(piece.len())),
        format!("an={a} {}", count(piece.len())),
        format!("lead={lead}"),
        format!("wordy={}", piece.iter().any(|w| is(WORDY, &w.bare))),
        format!("awordy={a} {}", piece.iter().skip(lead + 1).any(|w| is(WORDY, &w.bare))),
        format!("site={}", piece.iter().any(|w| w.bare.contains('.'))),
    ];
    f.extend(piece.iter().map(|w| format!("in={}", name(&w.bare))));
    f
}

/// The trained weights.
#[derive(Debug, Default)]
pub struct Model {
    pub start: HashMap<String, f32>,
    pub kind: HashMap<String, [f32; 4]>,
}

impl Model {
    /// `S<tab>feature<tab>weight` and `K<tab>feature<tab>4 weights`, one a line.
    pub fn parse(text: &str) -> Model {
        let mut m = Model::default();
        for line in text.lines() {
            let mut cols = line.split('\t');
            let (Some(head), Some(name)) = (cols.next(), cols.next()) else { continue };
            let mut num = || cols.next().and_then(|n| n.parse().ok()).unwrap_or(0.0);
            match head {
                "S" => drop(m.start.insert(name.to_string(), num())),
                "K" => drop(m.kind.insert(name.to_string(), [num(), num(), num(), num()])),
                _ => {}
            }
        }
        m
    }

    fn starts(&self, w: &[Word], from: usize, i: usize) -> f32 {
        let z: f32 = start_features(w, from, i).iter().filter_map(|f| self.start.get(f)).sum();
        1.0 / (1.0 + (-z).exp())
    }

    fn kind(&self, w: &[Word], from: usize, to: usize) -> (Kind, f32) {
        let mut z = [0.0f32; 4];
        for f in kind_features(w, from, to) {
            if let Some(k) = self.kind.get(&f) {
                z.iter_mut().zip(k).for_each(|(z, k)| *z += k);
            }
        }
        let top = z.iter().copied().fold(f32::MIN, f32::max);
        let sum: f32 = z.iter().map(|z| (z - top).exp()).sum();
        let best = (0..4).max_by(|a, b| z[*a].total_cmp(&z[*b])).unwrap_or(1);
        (Kind::ALL[best], (z[best] - top).exp() / sum)
    }

    /// What was said, cut into its actions.
    pub fn chunks(&self, text: &str) -> Vec<Chunk> {
        let raw: Vec<&str> = text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).collect();
        let w = words(text);
        let mut cuts = vec![(0, 1.0)];
        for i in 1..w.len() {
            let p = self.starts(&w, cuts[cuts.len() - 1].0, i);
            if p > 0.5 {
                cuts.push((i, p));
            }
        }
        let ends = cuts.iter().skip(1).map(|c| c.0).chain([w.len()]);
        cuts.iter()
            .zip(ends)
            .filter(|((from, _), to)| from < to)
            .map(|(&(from, starts), to)| {
                let (kind, sure) = self.kind(&w, from, to);
                Chunk { text: raw[from..to].join(" "), start: from, words: to - from, kind, sure, starts }
            })
            .collect()
    }
}

/// The built-in model.
pub fn model() -> &'static Model {
    static MODEL: OnceLock<Model> = OnceLock::new();
    MODEL.get_or_init(|| Model::parse(include_str!("../chunker/model.tsv")))
}

/// What was said, cut into its actions by the built-in model.
pub fn chunks(text: &str) -> Vec<Chunk> {
    model().chunks(text)
}

/// The model has to be this sure that the next action has begun…
const NEXT_BEGAN: f32 = 0.9;
/// …and that the first only goes somewhere.
const GOES: f32 = 0.9;
/// Words of the next action heard: enough to tell it from a join inside the first.
const NEXT_WORDS: usize = 2;

/// The first action of what is being said, if it can start before the rest is heard: it only
/// goes somewhere, and the user has gone on to the next action. Never because of a pause or a
/// full stop: people pause mid-thought, the recognizer puts a stop there, and half a thought
/// went to the agent (removed in 3c35bd3). Never when what follows takes it back ("Open Safari,
/// no, Chrome").
pub fn head_start(text: &str) -> Option<Chunk> {
    // "Okay, open Notes and…": what's said before the first action asks for nothing.
    let mut c = chunks(text).into_iter().skip_while(|c| c.kind == Kind::Other && chatter(&c.text));
    let first = c.next()?;
    let next = c.next()?;
    let heard = next.words >= NEXT_WORDS && next.starts >= NEXT_BEGAN && next.kind != Kind::Other && instructs(&next.text, first.text.ends_with(['.', '!', '?']));
    (heard && first.kind == Kind::Go && first.sure >= GOES && !pointing(&first.text)).then_some(first)
}

/// Names where to go ("Gmail", "chess.com", "the Invoices folder"), not just a move ("go back",
/// "scroll down", "open a new tab").
pub fn names_a_place(text: &str) -> bool {
    words(text).iter().any(|w| matches!(name(&w.bare), "*" | "@"))
}

/// `label` (something on screen) is named in `text`, word for word.
pub fn mentions(text: &str, label: &str) -> bool {
    let bare = |t: &str| words(t).into_iter().map(|w| w.bare).collect::<Vec<_>>();
    let (text, label) = (bare(text), bare(label));
    // "Open", "Go": buttons named like the verbs people use.
    !label.is_empty() && label.iter().any(|w| w.len() > 2 && !is(VERBS, w)) && text.windows(label.len()).any(|w| w == label)
}

fn chatter(text: &str) -> bool {
    words(text).iter().all(|w| class(&w.bare) == "C" || is(JOINS, &w.bare) || matches!(w.bare.as_str(), "job" | "glide" | "perfect" | "nice" | "cool" | "thanks" | "exactly"))
}

/// Begins with something to do ("and then search…", "can you tell…"), not more about the last
/// thing said ("…a website *where there are* games", "the tab, *just opened*"), and not the rest
/// of a name: the recognizer writes those with capitals ("Open Sublime *Text*", "the Share and
/// *Download* page"), which a verb has only after a full stop.
fn instructs(text: &str, after_stop: bool) -> bool {
    const ASKS: &[&str] = &["can", "could", "would", "you", "i", "want", "need", "to", "uh", "um"];
    let w = words(text);
    let Some(at) = w.iter().position(|w| !is(JOINS, &w.bare) && !is(ASKS, &w.bare)) else { return false };
    let raw = text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).nth(at).unwrap_or("");
    let capital = raw.chars().find(|c| c.is_alphanumeric()).is_some_and(char::is_uppercase);
    let verb = w[at].bare.as_str();
    (is(VERBS, verb) && verb != "like" || verb.starts_with("what")) && (!capital || after_stop && at == 0)
}

/// "Open this", "go back to it": what it means depends on the moment and the rest.
fn pointing(text: &str) -> bool {
    words(text).last().is_none_or(|w| matches!(w.bare.as_str(), "this" | "that" | "it" | "them" | "these" | "those" | "one"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(text: &str) -> Vec<String> {
        chunks(text).into_iter().map(|c| c.text).collect()
    }

    /// The first head start as the words come in one by one, and how many words that took.
    fn started(text: &str) -> Option<(String, usize)> {
        let all: Vec<&str> = text.split_whitespace().collect();
        (1..=all.len()).find_map(|n| head_start(&all[..n].join(" ")).map(|c| (c.text, n)))
    }

    #[test]
    fn cuts_a_request_into_its_actions() {
        assert_eq!(cut("Open Chrome and search for flights to Lisbon"), ["Open Chrome", "and search for flights to Lisbon"]);
        assert_eq!(cut("go to Gmail then open the first email and summarize it"), ["go to Gmail", "then open the first email", "and summarize it"]);
        assert_eq!(cut("Close this tab."), ["Close this tab."]);
        assert_eq!(cut(""), Vec::<String>::new());
    }

    #[test]
    fn words_to_write_stay_together() {
        for t in ["Tell Sarah I'll open the door and wait for her", "Search for how to open and close files in Python", "Close the Gmail tab and the Figma tab"] {
            assert_eq!(cut(t), [t]);
        }
    }

    #[test]
    fn starts_once_the_next_action_has_begun_and_not_before() {
        let (said, words) = started("Go to Gmail and reply to Sarah saying I'm on my way").unwrap();
        assert_eq!(said, "Go to Gmail");
        assert!((5..=6).contains(&words), "after {words} words");
        assert_eq!(started("Okay, open Notes and write buy milk").unwrap().0, "Okay, open Notes");
    }

    #[test]
    fn never_on_half_a_thought() {
        for t in [
            "Go to Gmail.",
            "Go to my",
            "Open the second post from Mark and",
            "Go to Safari, no, Chrome",
            "Delete the first note and open the second",
            "Don't open a new tab and use this one",
            "Type open Safari and search for flights",
            "Go to a website where there are many games",
            "Open the post that I was watching",
            "Open the tab, just opened.",
            "Open Sublime Text",
            "Go to the Share and Download page",
            "Open this and read it to me",
        ] {
            assert_eq!(started(t), None, "{t}");
        }
    }

    #[test]
    fn the_test_set_keeps_its_score() {
        let mut right = 0;
        let mut wrong = Vec::new();
        for line in include_str!("../chunker/test2.txt").lines() {
            let gold: Vec<(&str, &str)> = line.split(" | ").map(|p| (&p[..1], p[2..].trim())).collect();
            let text = gold.iter().map(|g| g.1).collect::<Vec<_>>().join(" ");
            let Some((said, _)) = started(&text) else { continue };
            let bare = |t: &str| words(t).into_iter().map(|w| w.bare).collect::<Vec<_>>();
            if gold.iter().take(2).any(|g| g.0 == "g" && bare(g.1) == bare(&said)) { right += 1 } else { wrong.push(text) }
        }
        assert!(right >= 78 && wrong.len() <= 2, "{right} right; wrong: {wrong:#?}");
    }

    #[test]
    fn tells_a_place_from_a_move() {
        for t in ["Go to Gmail", "open chess.com", "go to the Invoices folder"] {
            assert!(names_a_place(t), "{t}");
        }
        for t in ["go back", "scroll down", "open a new tab", "go to the next page"] {
            assert!(!names_a_place(t), "{t}");
        }
        assert!(mentions("Go to the Documents folder", "Documents"));
        assert!(mentions("go to pull requests", "Pull requests"));
        assert!(!mentions("Open Gmail", "Open") && !mentions("Go to Gmail", "Documents"));
    }

    #[test]
    fn fast_enough_for_every_partial() {
        chunks("warm up");
        let t = std::time::Instant::now();
        for _ in 0..100 {
            chunks("Go to Gmail and reply to Sarah saying I'm on my way then close the tab and open Notes");
        }
        assert!(t.elapsed().as_millis() < 500, "{:?} for 100", t.elapsed());
    }
}
