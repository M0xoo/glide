//! What Glide knows about its user: short facts that hold from one session to the next
//! ("the sheet" is Budget 2026.numbers, "always use Safari", "Sam" is Sam Lee).
//!
//! Nothing to fill in: the agent keeps a fact when the user tells it something worth keeping
//! (its `remember` tool), and the facts go into the system prompt of every session after, the
//! part of the prompt that is cached, so they cost nearly nothing per request. The file is plain
//! Markdown (`profile.md`), one fact a line, for the user to read, edit or empty.

/// The most text the facts may take in the prompt (about 1k tokens); past it the oldest go.
pub const MAX_CHARS: usize = 4_000;
/// The longest one fact may be.
pub const FACT_MAX_CHARS: usize = 300;

const HEADER: &str = "# What Glide knows about you\n\n\
<!-- Glide adds a line when you tell it something worth keeping (a preference, what you call\n\
something, who someone is). Edit or delete lines freely: one fact a line, starting with \"- \". -->\n\n";

/// The facts, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    facts: Vec<String>,
}

/// What [`Profile::remember`] did.
#[derive(Clone, Debug, PartialEq)]
pub enum Remembered {
    Added,
    /// It replaced the old fact given.
    Replaced(String),
    /// It was known already.
    Known,
    /// Only `replaces` was given: that fact is gone.
    Forgotten(String),
    /// Nothing matched what was to be replaced or forgotten (a new fact was still added).
    NoMatch,
    Rejected(&'static str),
}

impl Profile {
    pub fn facts(&self) -> &[String] {
        &self.facts
    }

    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    /// Keep `fact`, in place of the fact `replaces` names (its text or a distinctive part of it),
    /// if given. With no fact, `replaces` is forgotten.
    pub fn remember(&mut self, fact: Option<&str>, replaces: Option<&str>) -> Remembered {
        let fact = fact.map(one_line).filter(|f| !f.is_empty());
        let replaces = replaces.map(one_line).filter(|r| !r.is_empty());
        if let Some(f) = &fact {
            if f.chars().count() > FACT_MAX_CHARS {
                return Remembered::Rejected("too long: one short sentence per fact");
            }
            if looks_secret(f) {
                return Remembered::Rejected("looks like a password, code or card number: never kept");
            }
        }
        let old = replaces.as_deref().and_then(|r| self.find(r));
        let removed = old.map(|i| self.facts.remove(i));
        let Some(fact) = fact else {
            return match removed {
                Some(r) => Remembered::Forgotten(r),
                None => Remembered::NoMatch,
            };
        };
        if let Some(i) = self.facts.iter().position(|f| same(f, &fact)) {
            // Known: it moves to the newest end, the last to go.
            let f = self.facts.remove(i);
            self.facts.push(f);
            return removed.map_or(Remembered::Known, Remembered::Replaced);
        }
        self.facts.push(fact);
        self.trim();
        match (removed, replaces) {
            (Some(r), _) => Remembered::Replaced(r),
            (None, Some(_)) => Remembered::NoMatch,
            (None, None) => Remembered::Added,
        }
    }

    /// The fact `what` names: the same text, or the only fact containing it.
    fn find(&self, what: &str) -> Option<usize> {
        if let Some(i) = self.facts.iter().position(|f| same(f, what)) {
            return Some(i);
        }
        let what = what.to_lowercase();
        let mut hits = self.facts.iter().enumerate().filter(|(_, f)| f.to_lowercase().contains(&what));
        match (hits.next(), hits.next()) {
            (Some((i, _)), None) => Some(i),
            _ => None,
        }
    }

    /// Drop the oldest facts until they fit [`MAX_CHARS`].
    fn trim(&mut self) {
        while self.facts.len() > 1 && self.facts.iter().map(|f| f.len() + 3).sum::<usize>() > MAX_CHARS {
            self.facts.remove(0);
        }
    }

    /// The facts for the system prompt (empty when there are none).
    pub fn for_prompt(&self) -> String {
        if self.facts.is_empty() {
            return String::new();
        }
        let mut out = String::from(
            "\n\n# About this user\nWhat they told you in earlier sessions. Go by it unless they now say otherwise (then `remember` the change):\n",
        );
        for f in &self.facts {
            out.push_str("- ");
            out.push_str(f);
            out.push('\n');
        }
        out
    }

    /// The file: a short header, then one `- fact` line each.
    pub fn to_text(&self) -> String {
        let mut out = String::from(HEADER);
        for f in &self.facts {
            out.push_str("- ");
            out.push_str(f);
            out.push('\n');
        }
        out
    }

    /// The file with these facts, keeping what the user wrote around them in `before`
    /// (headings, notes, the lines' order): facts gone are dropped, new ones go at the end.
    pub fn to_text_over(&self, before: &str) -> String {
        if before.trim().is_empty() {
            return self.to_text();
        }
        let mut out = String::new();
        let mut kept: Vec<&str> = vec![];
        for (line, fact) in lines(before) {
            if let Some(f) = fact {
                if kept.iter().any(|k| same(k, &f)) || !self.facts.iter().any(|g| same(g, &f)) {
                    continue;
                }
                kept.push(self.facts.iter().find(|g| same(g, &f)).map_or("", String::as_str));
            }
            out.push_str(line);
            out.push('\n');
        }
        for f in self.facts.iter().filter(|f| !kept.iter().any(|k| same(k, f))) {
            out.push_str("- ");
            out.push_str(f);
            out.push('\n');
        }
        out
    }

    /// Facts are the lines starting with "- " or "* " (the user may have edited the file), not
    /// in a code block or a comment.
    pub fn from_text(text: &str) -> Profile {
        let mut p = Profile::default();
        for f in lines(text).filter_map(|(_, f)| f) {
            if !p.facts.iter().any(|g| same(g, &f)) {
                p.facts.push(f);
            }
        }
        p.trim();
        p
    }
}

/// Each line of the file, with the fact it holds if it's a fact line.
fn lines(text: &str) -> impl Iterator<Item = (&str, Option<String>)> {
    let (mut code, mut comment) = (false, false);
    text.lines().map(move |raw| {
        let line = raw.trim();
        let skipped = code || comment;
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
            return (raw, None);
        }
        if !code {
            if let Some(i) = line.find("<!--") {
                comment = !line[i..].contains("-->");
            } else if comment && line.contains("-->") {
                comment = false;
                return (raw, None);
            }
        }
        if skipped || line.starts_with("<!--") {
            return (raw, None);
        }
        let fact = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).map(one_line).filter(|f| !f.is_empty());
        (raw, fact)
    })
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The same fact, but for case and a final full stop.
fn same(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().trim_end_matches('.').to_lowercase();
    norm(a) == norm(b)
}

/// A password, one-time code, key or card number: never kept, whatever the agent was told.
fn looks_secret(fact: &str) -> bool {
    // Where secrets are kept isn't one ("Uses 1Password", "their password manager").
    let lower = fact.to_lowercase().replace("1password", "").replace("password manager", "");
    // At the start of a word: "pin is", not "spin is".
    let says = |w: &str| lower.match_indices(w).any(|(i, _)| !lower[..i].ends_with(|c: char| c.is_alphanumeric()));
    if ["password", "passcode", "passwd", "pin code", "pin is", "api key", "secret", "2fa", "one-time code", "cvv", "security code"]
        .iter()
        .any(|w| says(w))
    {
        return true;
    }
    // A long run of digits (a card or account number), spaces and dashes allowed inside; not a
    // phone number written with its country code ("+44 20 7946 0958").
    let mut run = 0;
    let mut phone = false;
    let mut prev = ' ';
    for c in fact.chars() {
        if c.is_ascii_digit() {
            if run == 0 {
                phone = prev == '+';
            }
            run += 1;
            if run >= 12 && !phone {
                return true;
            }
        } else if c != ' ' && c != '-' {
            run = 0;
        }
        prev = c;
    }
    // A token-like word: long, with letters and digits mixed.
    fact.split_whitespace().any(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        w.len() >= 20 && w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_ascii_alphabetic()) && !w.contains('/')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facts_are_kept_replaced_and_forgotten() {
        let mut p = Profile::default();
        assert_eq!(p.remember(Some("Prefers Safari for browsing."), None), Remembered::Added);
        assert_eq!(p.remember(Some("prefers safari for browsing"), None), Remembered::Known);
        assert_eq!(p.remember(Some("“The sheet” means Budget 2026.numbers in iCloud Drive."), None), Remembered::Added);
        assert_eq!(
            p.remember(Some("Prefers Arc for browsing."), Some("Safari")),
            Remembered::Replaced("Prefers Safari for browsing.".into())
        );
        assert_eq!(p.facts(), ["“The sheet” means Budget 2026.numbers in iCloud Drive.", "Prefers Arc for browsing."]);
        assert_eq!(p.remember(None, Some("the sheet")), Remembered::Forgotten("“The sheet” means Budget 2026.numbers in iCloud Drive.".into()));
        assert_eq!(p.remember(None, Some("nothing like it")), Remembered::NoMatch);
        assert_eq!(p.facts(), ["Prefers Arc for browsing."]);
    }

    #[test]
    fn a_vague_replacement_touches_nothing() {
        let mut p = Profile::default();
        p.remember(Some("Sam is Sam Lee from work."), None);
        p.remember(Some("Sam's sister is Ana."), None);
        assert_eq!(p.remember(Some("Sam is Sam Park."), Some("Sam")), Remembered::NoMatch, "two facts name Sam");
        assert_eq!(p.facts().len(), 3);
    }

    #[test]
    fn secrets_are_never_kept() {
        let mut p = Profile::default();
        for fact in [
            "Their Gmail password is hunter2.",
            "Card 4111 1111 1111 1111.",
            "API key sk2ant9api03abcDEF1234567890xyz.",
            "Their PIN is 4821.",
        ] {
            assert!(matches!(p.remember(Some(fact), None), Remembered::Rejected(_)), "{fact}");
        }
        assert_eq!(p.remember(Some("Works at Acme; their phone is +33 6 12 34 56 78."), None), Remembered::Added, "a phone number isn't a secret");
        assert_eq!(p.remember(Some("Reports live in ~/Documents/Reports/2026-quarterly-numbers."), None), Remembered::Added);
    }

    #[test]
    fn useful_facts_that_mention_secrets_are_kept() {
        let mut p = Profile::default();
        for fact in [
            "Uses 1Password for logins.",
            "Keeps logins in their password manager, Bitwarden.",
            "Their London office is +44 20 7946 0958.",
            "Sam's mobile is +49 151 23456789.",
            "Their spin is class on Tuesdays.",
        ] {
            assert_eq!(p.remember(Some(fact), None), Remembered::Added, "{fact}");
        }
        for fact in ["Their 1Password master password is hunter2.", "The door pin is 4821.", "Card 4111-1111-1111-1111."] {
            assert!(matches!(p.remember(Some(fact), None), Remembered::Rejected(_)), "{fact}");
        }
    }

    #[test]
    fn the_oldest_go_when_full() {
        let mut p = Profile::default();
        for i in 0..200 {
            p.remember(Some(&format!("Fact number {i} about how this user likes things done.")), None);
        }
        let total: usize = p.facts().iter().map(|f| f.len() + 3).sum();
        assert!(total <= MAX_CHARS);
        assert!(p.facts().last().unwrap().contains("199"));
        assert!(!p.facts().iter().any(|f| f.contains("number 0 ")));
        assert!(p.remember(Some(&"x".repeat(FACT_MAX_CHARS + 1)), None) != Remembered::Added);
    }

    #[test]
    fn the_file_round_trips_and_hand_edits_are_read() {
        let mut p = Profile::default();
        p.remember(Some("Prefers Safari."), None);
        p.remember(Some("Calls ~/Documents/Reports “the stash”."), None);
        assert_eq!(Profile::from_text(&p.to_text()), p);
        let edited = "# notes\n- Prefers Safari.\n\nsome prose the user wrote\n*  Writes emails in French.  \n- prefers safari\n-\n";
        assert_eq!(Profile::from_text(edited).facts(), ["Prefers Safari.", "Writes emails in French."]);
    }

    #[test]
    fn what_the_user_wrote_around_the_facts_is_kept() {
        let edited = "# What Glide knows about you\n\n## Work\n- Works at Acme.\n- Prefers Safari.\n\nMy own note, not a fact.\n\n## Home\n- Lives in Lisbon.\n";
        let mut p = Profile::from_text(edited);
        p.remember(Some("Prefers Arc."), Some("Safari"));
        p.remember(Some("Has a cat called Miso."), None);
        let text = p.to_text_over(edited);
        assert_eq!(text, "# What Glide knows about you\n\n## Work\n- Works at Acme.\n\nMy own note, not a fact.\n\n## Home\n- Lives in Lisbon.\n- Prefers Arc.\n- Has a cat called Miso.\n");
        assert_eq!(Profile::from_text(&text), p);
        assert_eq!(Profile::default().to_text_over(""), Profile::default().to_text());
    }

    #[test]
    fn lists_in_code_and_comments_are_not_facts() {
        let edited = "- Prefers Safari.\n```\n- not a fact\n```\n<!-- old:\n- Prefers Chrome.\n-->\n";
        assert_eq!(Profile::from_text(edited).facts(), ["Prefers Safari."]);
    }

    #[test]
    fn the_prompt_part_is_empty_without_facts() {
        assert_eq!(Profile::default().for_prompt(), "");
        let mut p = Profile::default();
        p.remember(Some("Prefers Safari."), None);
        assert!(p.for_prompt().contains("# About this user") && p.for_prompt().ends_with("- Prefers Safari.\n"));
    }
}
