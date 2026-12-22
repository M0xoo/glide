//! The places this user goes to: apps and sites Glide opened or found them in. They're names the
//! recognizer should expect, and what a misheard one most likely was ("go to West" is Wisp).

/// Kept at most; the least used go first.
const MAX_KEPT: usize = 60;
/// Not gone to for this long: forgotten.
const FORGET_MS: u64 = 60 * 24 * 3600 * 1000;
/// A visit counts half as much for each this long ago it was.
const HALF_LIFE_MS: f64 = 7.0 * 24.0 * 3600.0 * 1000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    /// Visits, the older ones worth less.
    pub weight: f64,
    pub last_ms: u64,
}

impl Place {
    fn weight_at(&self, now_ms: u64) -> f64 {
        self.weight * 0.5f64.powf(now_ms.saturating_sub(self.last_ms) as f64 / HALF_LIFE_MS)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places(Vec<Place>);

impl Places {
    /// They went to `name`. False when it's not a name to keep.
    pub fn went(&mut self, name: &str, now_ms: u64) -> bool {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name.chars().count() > 40 {
            return false;
        }
        match self.0.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&name)) {
            Some(p) => {
                p.weight = p.weight_at(now_ms) + 1.0;
                p.last_ms = now_ms;
            }
            None => self.0.push(Place { name, weight: 1.0, last_ms: now_ms }),
        }
        self.0.retain(|p| now_ms.saturating_sub(p.last_ms) < FORGET_MS);
        self.0.sort_by(|a, b| b.weight_at(now_ms).total_cmp(&a.weight_at(now_ms)));
        self.0.truncate(MAX_KEPT);
        true
    }

    /// The `n` they go to most, lately.
    pub fn top(&self, n: usize) -> Vec<String> {
        self.0.iter().take(n).map(|p| p.name.clone()).collect()
    }

    pub fn to_text(&self) -> String {
        self.0.iter().map(|p| format!("{}\t{:.3}\t{}\n", p.name, p.weight, p.last_ms)).collect()
    }

    pub fn from_text(text: &str) -> Places {
        Places(
            text.lines()
                .filter_map(|l| {
                    let mut f = l.split('\t');
                    let (name, weight, last) = (f.next()?.trim(), f.next()?.parse::<f64>().ok()?, f.next()?.parse().ok()?);
                    (!name.is_empty() && weight.is_finite()).then(|| Place { name: name.into(), weight, last_ms: last })
                })
                .collect(),
        )
    }
}

/// What people call the site at `url`: "chess.com", "x.com", "docs.google.com". Nothing for a file
/// or an address on this network.
pub fn site_of(url: &str) -> Option<String> {
    let rest = match url.split_once("://") {
        Some(("http" | "https", rest)) => rest,
        Some(_) => return None,
        None => url,
    };
    let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?.split(':').next()?.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_string();
    let last = host.rsplit('.').next()?;
    (host.contains('.') && last.chars().all(|c| c.is_ascii_alphabetic()) && last != "local").then_some(host)
}

/// Whether `text` says `name`, as whole words, whatever the case and punctuation.
pub fn says(text: &str, name: &str) -> bool {
    let words = |t: &str| t.split(|c: char| c.is_whitespace() || c == '-').map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).filter(|w| !w.is_empty()).collect::<Vec<_>>();
    let (text, name) = (words(text), words(name));
    !name.is_empty() && text.windows(name.len()).any(|w| w == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 3600 * 1000;

    #[test]
    fn the_ones_gone_to_most_lately_come_first() {
        let mut p = Places::default();
        for _ in 0..4 {
            p.went("Figma", DAY);
        }
        p.went("Wisp", 40 * DAY);
        p.went("wisp", 41 * DAY);
        assert_eq!(p.top(9), ["Wisp", "Figma"], "four visits long ago are worth less than two now");
        assert_eq!(p.top(1), ["Wisp"]);
        p.went("Notes", 70 * DAY);
        assert!(!p.top(9).contains(&"Figma".into()), "not gone to in two months");
    }

    #[test]
    fn it_reads_back_what_it_wrote_and_skips_what_it_cant() {
        let mut p = Places::default();
        p.went("chess.com", 5);
        p.went("Google Chrome", 6);
        assert_eq!(Places::from_text(&p.to_text()), p);
        assert_eq!(Places::from_text("junk\n\t1\t2\nWisp\tNaN\t3\nWisp\t1\t3\n").top(9), ["Wisp"]);
        assert!(!p.went("  ", 7) && !p.went(&"x".repeat(41), 7));
    }

    #[test]
    fn a_site_is_called_by_its_host() {
        assert_eq!(site_of("https://www.chess.com/puzzles?x=1").as_deref(), Some("chess.com"));
        assert_eq!(site_of("mail.google.com").as_deref(), Some("mail.google.com"));
        for no in ["file:///Users/me/a.html", "http://localhost:3000", "http://192.168.1.4/x", "about:blank", "printer.local"] {
            assert_eq!(site_of(no), None, "{no}");
        }
    }

    #[test]
    fn a_name_is_said_only_as_whole_words() {
        assert!(says("Okay, go back to Wisp.", "wisp") && says("open google chrome now", "Google Chrome") && says("go to chess.com", "chess.com"));
        assert!(!says("go to whisper", "Whisp") && !says("notes", "Google Notes") && !says("x", ""));
    }
}
