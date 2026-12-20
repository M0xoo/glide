//! "Open Chrome", "launch Slack": a request that is only to open an installed app.
//!
//! Decided here, by rules, so the app opens at once instead of after a round trip to the
//! model (~1.3 s of a ~1.8 s ask → app up). Anything more ("open Chrome and search…", "open
//! the first one", "open YouTube" with no such app) goes to the model as before.

/// The app phrase of a message that only asks to open something ("open Chrome" → "Chrome"),
/// or `None` when it says anything else.
pub fn open_request(text: &str) -> Option<String> {
    let lower = text.trim().to_lowercase();
    let words: Vec<&str> =
        lower.split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '"' | '“' | '”')).filter(|w| !w.is_empty()).collect();
    let mut i = 0;
    // "Hey", "can you", "please", "could you" before the verb.
    while i < words.len() && LEAD.contains(&words[i]) {
        i += 1;
    }
    let rest = &words[i..];
    let after_verb = VERBS.iter().find_map(|v| {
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

fn letters(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

const LEAD: &[&str] = &["hey", "ok", "okay", "please", "can", "could", "would", "will", "you", "just", "glide", "now", "so", "and"];
const VERBS: &[&str] = &["open up", "open", "launch", "start up", "start", "fire up", "bring up", "switch to", "go to the app", "show me"];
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
