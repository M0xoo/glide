//! "Open Chrome", "launch Slack": a request that is only to open an installed app.
//!
//! Decided here, by rules, so the app opens at once instead of after a round trip to the
//! model (~1.3 s of a ~1.8 s ask → app up). Anything more ("open Chrome and search…", "open
//! the first one", "open YouTube" with no such app) goes to the model as before.

/// The app phrase of a message that only asks to open something ("open Chrome" → "Chrome"),
/// or `None` when it says anything else.
pub fn open_request(text: &str) -> Option<String> {
    request(text, VERBS)
}

/// The same for "go to Notes", "go back to Chrome": an app only if one has that name and nothing
/// on screen does (the caller checks), since people also go to pages, tabs and sections.
pub fn go_request(text: &str) -> Option<String> {
    request(text, GO)
}

/// The address in a message that only asks to go to it: "go to chess.com", "open gmail dot com".
/// Not a file ("open notes.md"): only the endings people say for sites. Nor "go back to chess.com",
/// "switch to gmail.com": that's a page they have open.
pub fn site(text: &str) -> Option<String> {
    let text = text.trim().to_lowercase().replace(" dot ", ".");
    let mut words: Vec<&str> = text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric())).filter(|w| !w.is_empty()).collect();
    while words.last().is_some_and(|w| TAIL.contains(w)) {
        words.pop();
    }
    if words.last() == Some(&"also") {
        words.pop();
    }
    let last = words.pop()?;
    let known = SITES.iter().find(|(name, _)| *name == last).map(|(_, at)| *at);
    let address = known.or(Some(last).filter(|w| is_site(w)))?;
    if known.is_some() && words.last() == Some(&"my") {
        words.pop();
    }
    let from = words.iter().position(|w| !LEAD.contains(w))?;
    let verb = words[from..].join(" ");
    ["open", "open up", "go to", "go over to", "visit", "bring up", "show me"].contains(&verb.as_str()).then(|| address.to_string())
}

/// The site `text` goes to by its name ("gmail" in "go to my Gmail"), not by an address.
pub fn site_by_name(text: &str) -> Option<&'static str> {
    let to = site(text)?;
    let text = text.to_lowercase();
    SITES.iter().find(|(name, at)| *at == to && text.split(|c: char| !(c.is_alphanumeric() || c == '.')).any(|w| w.trim_end_matches('.') == *name)).map(|(name, _)| *name)
}

/// Sites people go to by name. An installed app of that name comes first (the caller checks).
const SITES: &[(&str, &str)] = &[
    ("gmail", "mail.google.com"),
    ("x", "x.com"),
    ("twitter", "x.com"),
    ("facebook", "facebook.com"),
    ("instagram", "instagram.com"),
    ("linkedin", "linkedin.com"),
    ("youtube", "youtube.com"),
    ("reddit", "reddit.com"),
    ("github", "github.com"),
    ("chatgpt", "chatgpt.com"),
    ("wikipedia", "wikipedia.org"),
    ("netflix", "netflix.com"),
];

/// "chess.com", "docs.google.com".
pub fn is_site(name: &str) -> bool {
    // None that another begins with ("chess.co", "web.de"): the recognizer spells "chess.com" out.
    const ENDINGS: &[&str] = &["com", "org", "net", "io", "dev", "ai", "tv", "edu", "gov", "uk", "eu", "fr", "es", "it", "ma"];
    let parts: Vec<&str> = name.split('.').collect();
    parts.len() > 1 && parts.last().is_some_and(|e| ENDINGS.contains(e)) && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

fn request(text: &str, verbs: &[&str]) -> Option<String> {
    let lower = text.trim().to_lowercase();
    let words: Vec<&str> =
        lower.split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '"' | '“' | '”')).filter(|w| !w.is_empty()).collect();
    let mut i = 0;
    // "Hey", "can you", "please", "could you" before the verb.
    while i < words.len() && LEAD.contains(&words[i]) {
        i += 1;
    }
    let rest = &words[i..];
    let after_verb = verbs.iter().find_map(|v| {
        let v: Vec<&str> = v.split(' ').collect();
        rest.starts_with(&v).then(|| &rest[v.len()..])
    })?;
    let mut name: Vec<&str> = after_verb.iter().copied().skip_while(|w| ARTICLES.contains(w)).collect();
    while name.last().is_some_and(|w| TAIL.contains(w)) {
        name.pop();
    }
    // "for me", "now" after the name.
    for tail in [&["for", "me"][..], &["right", "now"][..], &["now"][..]] {
        if name.ends_with(tail) {
            name.truncate(name.len() - tail.len());
        }
    }
    while name.last().is_some_and(|w| TAIL.contains(w)) {
        name.pop();
    }
    if name.is_empty() || name.len() > MAX_NAME_WORDS || name.iter().any(|w| JOINERS.contains(w)) {
        return None;
    }
    Some(name.join(" "))
}

/// The installed app `phrase` names: the app itself ("TextEdit", "text edit"), its last words
/// when only one app ends that way ("Chrome" → "Google Chrome"), or a way the name was misheard
/// before (`learned`: heard → name). `None` when it's not one app.
pub fn resolve(phrase: &str, apps: &[String], learned: &[(String, String, bool)]) -> Option<String> {
    let want = letters(phrase);
    if want.is_empty() {
        return None;
    }
    if let Some(app) = apps.iter().find(|a| letters(a) == want) {
        return Some(app.clone());
    }
    // "Chrome" for "Google Chrome", "Word" for "Microsoft Word": the name without its maker.
    let by_end: Vec<&String> = apps
        .iter()
        .filter(|a| {
            let words: Vec<&str> = a.split_whitespace().collect();
            (1..words.len()).any(|k| letters(&words[k..].join(" ")) == want)
        })
        .collect();
    if let [one] = by_end[..] {
        return Some(one.clone());
    }
    learned
        .iter()
        // "the box" was heard for cmux; "open the box" leaves "box" (articles go).
        .filter(|(heard, _, _)| {
            let heard = heard.to_lowercase();
            let words: Vec<&str> = heard.split_whitespace().skip_while(|w| ARTICLES.contains(w)).collect();
            letters(&words.join(" ")) == want
        })
        .find_map(|(_, name, _)| apps.iter().find(|a| letters(a) == letters(name)).cloned())
}

/// The installed app a "go to …" phrase names, by its whole name ("Notes"), the name people
/// say for it ("Chrome" for Google Chrome) or a mishearing learned before: never a word at the
/// end of a longer name ("settings" is a page more often than System Settings).
pub fn resolve_go(phrase: &str, apps: &[String], learned: &[(String, String, bool)]) -> Option<String> {
    let want = letters(phrase);
    let named = |a: &&String| letters(a) == want || crate::vocab::short_name(a).is_some_and(|s| letters(s) == want);
    if let Some(app) = apps.iter().find(named) {
        return Some(app.clone());
    }
    // "Go to the box", for cmux: the words themselves were learned as its mishearing.
    learned
        .iter()
        .filter(|(heard, _, _)| letters(&heard.to_lowercase().split_whitespace().skip_while(|w| ARTICLES.contains(w)).collect::<Vec<_>>().join(" ")) == want)
        .find_map(|(_, name, _)| apps.iter().find(|a| letters(a) == letters(name)).cloned())
}

fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

const LEAD: &[&str] = &["then", "hey", "ok", "okay", "please", "can", "could", "would", "will", "you", "just", "glide", "now", "so", "and"];
const VERBS: &[&str] = &["open up", "open", "launch", "start up", "start", "fire up", "bring up", "switch to", "go to the app", "show me"];
const GO: &[&str] = &["go back to", "go to", "go over to", "switch back to", "back to", "jump to"];
const ARTICLES: &[&str] = &["the", "my", "a", "app", "application"];
const TAIL: &[&str] = &["app", "application", "please", "thanks", "thank", "you"];
/// A second thing to do, or something inside the app: the model's job.
const JOINERS: &[&str] = &[
    "and", "then", "in", "on", "with", "to", "from", "at", "for", "of", "it", "this", "that", "first", "last", "next", "new", "tab", "window", "file",
    "folder", "page", "link", "one",
];
const MAX_NAME_WORDS: usize = 4;

#[cfg(test)]
mod tests {
    use super::*;

    fn apps() -> Vec<String> {
        ["Google Chrome", "TextEdit", "Calculator", "Microsoft Word", "Visual Studio Code", "Notes", "cmux", "FaceTime", "Chrome Remote Desktop"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    fn open(text: &str) -> Option<String> {
        resolve(&open_request(text)?, &apps(), &[("the box".into(), "cmux".into(), true)])
    }

    #[test]
    fn a_web_address_said_as_one_is_a_site() {
        for (said, to) in [("Go to chess.com.", "chess.com"), ("okay, go to gmail dot com", "gmail.com"), ("open docs.google.com please", "docs.google.com"), ("visit chess.com", "chess.com"), ("go to my Gmail also", "mail.google.com"), ("Open X", "x.com"), ("then go to Facebook.", "facebook.com"), ("show me YouTube", "youtube.com")] {
            assert_eq!(site(said).as_deref(), Some(to), "{said}");
        }
        for not in ["open notes.md", "open Chrome and go to chess.com", "go to chess", "chess.com", "go to my email on gmail.com", "open a tab with chess.com", "open main.rs", "close chess.com", "go back to Gmail", "open the YouTube tab", "search for X", "open the X", "check my Gmail"] {
            assert_eq!(site(not), None, "{not}");
        }
    }

    /// It's open already: a new tab isn't going back to it (a game under way, a draft).
    #[test]
    fn going_back_to_a_site_is_not_opening_it_again() {
        for text in ["go back to chess.com", "switch back to gmail.com", "switch to gmail.com"] {
            assert_eq!(site(text), None, "{text}");
        }
    }

    #[test]
    fn a_plain_open_names_the_app() {
        assert_eq!(open("open chrome").as_deref(), Some("Google Chrome"));
        assert_eq!(open("Open Chrome.").as_deref(), Some("Google Chrome"));
        assert_eq!(open("Open Google Chrome").as_deref(), Some("Google Chrome"));
        assert_eq!(open("launch text edit").as_deref(), Some("TextEdit"));
        assert_eq!(open("Can you open the calculator app please?").as_deref(), Some("Calculator"));
        assert_eq!(open("open Word").as_deref(), Some("Microsoft Word"));
        assert_eq!(open("switch to notes").as_deref(), Some("Notes"));
        assert_eq!(open("open VS code").as_deref(), None, "not a name it has");
        assert_eq!(open("open Visual Studio Code").as_deref(), Some("Visual Studio Code"));
    }

    #[test]
    fn going_to_an_app_names_it_too() {
        let go = |t: &str| resolve_go(&go_request(t)?, &apps(), &[]);
        assert_eq!(go("Go to Notes.").as_deref(), Some("Notes"));
        assert_eq!(go("okay, go back to Chrome").as_deref(), Some("Google Chrome"));
        let mut more = apps();
        more.push("System Settings".into());
        assert_eq!(resolve_go("settings", &more, &[]), None, "a page more often than the app");
        assert_eq!(resolve_go("word", &more, &[]).as_deref(), Some("Microsoft Word"), "the maker left off");
        more.push("Docker Desktop".into());
        let learned = [("doctor desktop".to_string(), "Docker Desktop".to_string(), true), ("the box".to_string(), "cmux".to_string(), true)];
        assert_eq!(resolve_go("desktop", &more, &learned), None, "a learned app isn't every word of its name");
        assert_eq!(resolve_go("doctor desktop", &more, &learned).as_deref(), Some("Docker Desktop"));
        assert_eq!(resolve_go("box", &more, &learned).as_deref(), Some("cmux"));
        for text in ["go to the notes page", "go to my notes and add milk", "go back", "go to YouTube", "go home", "go to the first one"] {
            assert_eq!(go(text), None, "{text}");
        }
    }

    #[test]
    fn a_misheard_name_learned_before_still_opens() {
        assert_eq!(open("open the box").as_deref(), Some("cmux"));
    }

    #[test]
    fn anything_more_goes_to_the_model() {
        for text in [
            "open chrome and search for flights",
            "open the first one",
            "open the first one in the repositories",
            "open YouTube",
            "open my Gmail",
            "open a new tab",
            "open it",
            "open this",
            "open notes then write milk",
            "open the file in TextEdit",
            "chrome",
            "close chrome",
            "what is chrome",
            "open",
        ] {
            assert_eq!(open(text), None, "{text}");
        }
    }

    #[test]
    fn a_name_shared_by_two_apps_goes_to_the_model() {
        let apps: Vec<String> = ["Google Chrome", "Chrome Canary Chrome"].iter().map(|s| s.to_string()).collect();
        assert_eq!(resolve("chrome", &apps, &[]), None);
    }
}
