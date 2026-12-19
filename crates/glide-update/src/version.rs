//! Release versions ("v0.2.0", "0.10.1"), compared part by part as numbers.

use std::cmp::Ordering;
use std::fmt;

#[derive(Clone, Debug)]
pub struct Version(Vec<u64>);

impl Version {
    /// Parse "v1.2.3" or "1.2.3". Anything after the numbers ("-beta") is ignored; `None` if
    /// there's no number at all.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches(['v', 'V']);
        let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
        let parts: Option<Vec<u64>> = text[..end].split('.').filter(|p| !p.is_empty()).map(|p| p.parse().ok()).collect();
        parts.filter(|p| !p.is_empty()).map(Version)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.0.len().max(other.0.len());
        let at = |v: &Version, i: usize| v.0.get(i).copied().unwrap_or(0);
        (0..n).map(|i| at(self, i).cmp(&at(other, i))).find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self.0.iter().map(u64::to_string).collect();
        f.write_str(&parts.join("."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn tags_and_plain_versions_parse_the_same() {
        assert_eq!(v("v0.2.0"), v("0.2.0"));
        assert_eq!(v("0.2.0").to_string(), "0.2.0");
        assert_eq!(v("v1.4.0-beta.2").to_string(), "1.4.0");
    }

    #[test]
    fn parts_compare_as_numbers_not_text() {
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("0.2.1") > v("0.2.0"));
        assert!(v("1.0") == v("1.0.0"));
        assert!(v("0.2.0") < v("1.0.0"));
    }

    #[test]
    fn junk_is_not_a_version() {
        assert_eq!(Version::parse("latest"), None);
        assert_eq!(Version::parse(""), None);
    }
}
