//! Names a speech recognizer splits: "text, edit" for TextEdit, "face time" for FaceTime.
//! Spoken requests name apps all the time; joined back, the agent and the panel see the name.

/// `text` with every split-up spelling of one of `names` joined back into the name. Only names
/// written as one word with inner capitals (TextEdit, FaceTime, QuickTime Player's
/// "QuickTime") can be split this way; the rest are left alone.
pub fn join_names(text: &str, names: &[String]) -> String {
    let mut out = text.to_string();
    for name in names {
        for word in name.split_whitespace() {
            let parts = camel_parts(word);
            if parts.len() >= 2 {
                out = join(&out, &parts, word);
            }
        }
    }
    out
}

/// "TextEdit" → ["text", "edit"]; "iMovie" → ["i", "movie"] (too short to match safely, see
/// `join`); "Xcode" → ["xcode"].
fn camel_parts(word: &str) -> Vec<String> {
    let mut parts: Vec<String> = vec![];
    for c in word.chars() {
        if c.is_uppercase() && parts.last().is_some_and(|p| !p.is_empty()) {
            parts.push(String::new());
        }
        if parts.is_empty() {
            parts.push(String::new());
        }
        parts.last_mut().unwrap().extend(c.to_lowercase());
    }
    parts
}

/// Replaces the words `parts`, in a row (separated by spaces, commas or hyphens, any case),
/// with `name`.
fn join(text: &str, parts: &[String], name: &str) -> String {
    if parts.iter().any(|p| p.len() < 2) {
        return text.to_string();
    }
    // Words with their byte spans.
    let mut words: Vec<(usize, usize)> = vec![];
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                words.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        words.push((s, text.len()));
    }
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i + parts.len() <= words.len() {
        let run = &words[i..i + parts.len()];
        let same = run.iter().zip(parts).all(|((s, e), p)| text[*s..*e].to_lowercase() == *p);
        let tight = run.windows(2).all(|w| text[w[0].1..w[1].0].chars().all(|c| matches!(c, ' ' | ',' | '-')));
        if same && tight {
            out.push_str(&text[copied..run[0].0]);
            out.push_str(name);
            copied = run[parts.len() - 1].1;
            i += parts.len();
        } else {
            i += 1;
        }
    }
    out.push_str(&text[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        ["TextEdit", "FaceTime", "QuickTime Player", "Safari", "iMovie", "Xcode"].iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn joins_split_app_names() {
        assert_eq!(join_names("Open text, edit and write a note.", &names()), "Open TextEdit and write a note.");
        assert_eq!(join_names("open Text Edit", &names()), "open TextEdit");
        assert_eq!(join_names("call mom on face time", &names()), "call mom on FaceTime");
        assert_eq!(join_names("open quick-time player", &names()), "open QuickTime player");
    }

    #[test]
    fn leaves_everything_else_alone() {
        assert_eq!(join_names("Open Safari and Xcode.", &names()), "Open Safari and Xcode.");
        assert_eq!(join_names("Edit the text, then save.", &names()), "Edit the text, then save.");
        assert_eq!(join_names("the text. Edit it", &names()), "the text. Edit it", "a sentence break isn't a split name");
        assert_eq!(join_names("i movie", &names()), "i movie", "one-letter parts are too risky");
        assert_eq!(join_names("", &names()), "");
    }
}
