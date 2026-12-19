//! What a run heard, and how well.

use serde_json::{json, Value};

use crate::helper::Event;

/// The level above which Glide's engine counts the person as talking (glide-engine `LOUD`).
pub const LOUD: f64 = 0.012;
/// Hands-free, Glide takes a segment as the user's if this share of it was loud, or its peak
/// reached `NEAR_PEAK` (glide-engine `NEAR`, `NEAR_PEAK`).
pub const NEAR: f64 = 0.4;
pub const NEAR_PEAK: f64 = 0.05;

/// Would Glide take a segment with this loudness as the user's? (A negative value: unknown.)
pub fn near(loud: f64, peak: f64) -> bool {
    loud < 0.0 || loud >= NEAR || peak >= NEAR_PEAK
}

/// A summary of the helper's events over a run.
#[derive(Debug, Default, Clone)]
pub struct Heard {
    /// Settled text, all utterances joined.
    pub text: String,
    /// (ms since 1970, level)
    pub levels: Vec<(u64, f64)>,
    /// Each settled segment: its text, the share of its audio above `LOUD`, and its peak.
    pub segments: Vec<(String, f64, f64)>,
}

impl Heard {
    pub fn from(events: &[Event]) -> Heard {
        let mut h = Heard::default();
        for e in events {
            match e.kind() {
                "final" => {
                    let t = e.json["text"].as_str().unwrap_or("").trim();
                    if !t.is_empty() {
                        let num = |k: &str| e.json[k].as_f64().unwrap_or(-1.0);
                        h.segments.push((t.to_string(), num("loud"), num("peak")));
                        if !h.text.is_empty() {
                            h.text.push(' ');
                        }
                        h.text.push_str(t);
                    }
                }
                "level" => h.levels.push((e.t(), e.json["rms"].as_f64().unwrap_or(0.0))),
                _ => {}
            }
        }
        h
    }

    /// What Glide takes as the user's words hands-free: segments loud enough to come from
    /// someone at the Mac (a segment without a loudness counts).
    pub fn accepted(&self) -> String {
        let kept: Vec<&str> = self.segments.iter().filter(|(_, l, p)| near(*l, *p)).map(|(t, _, _)| t.as_str()).collect();
        kept.join(" ")
    }

    /// Level reports above `LOUD`: each one marks the person as talking for a moment.
    pub fn loud(&self) -> usize {
        self.levels.iter().filter(|(_, l)| *l > LOUD).count()
    }

    pub fn max_level(&self) -> f64 {
        self.levels.iter().map(|(_, l)| *l).fold(0.0, f64::max)
    }

    pub fn mean_level(&self) -> f64 {
        if self.levels.is_empty() {
            return 0.0;
        }
        self.levels.iter().map(|(_, l)| *l).sum::<f64>() / self.levels.len() as f64
    }

    /// The first time (ms since 1970) the level went above `LOUD` at or after `from`.
    pub fn first_loud_after(&self, from: u64) -> Option<u64> {
        self.levels.iter().find(|(t, l)| *t >= from && *l > LOUD).map(|(t, _)| *t)
    }

    pub fn summary(&self) -> Value {
        json!({
            "heard": self.text,
            "accepted": self.accepted(),
            "loud_reports": self.loud(),
            "level_reports": self.levels.len(),
            "max_level": round(self.max_level()),
            "mean_level": round(self.mean_level()),
            "segments": self.segments.iter().map(|(t, l, p)| json!({ "text": t, "loud": l, "peak": p })).collect::<Vec<_>>(),
        })
    }
}

fn round(x: f64) -> f64 {
    (x * 10000.0).round() / 10000.0
}

/// Lowercase words, punctuation dropped.
pub fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Word error rate of `got` against `expected` (0 = exact, 1 = all wrong).
pub fn wer(expected: &str, got: &str) -> f64 {
    let (a, b) = (words(expected), words(got));
    if a.is_empty() {
        return if b.is_empty() { 0.0 } else { 1.0 };
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let sub = prev[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            cur[j] = sub.min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        prev = cur;
    }
    prev[b.len()] as f64 / a.len() as f64
}

/// How many of the distinctive words of `source` (longer than 4 letters) show up in `got`:
/// a leak of the media into what Glide heard.
pub fn leaked_words(source: &str, got: &str) -> Vec<String> {
    let heard = words(got);
    let mut leaked: Vec<String> =
        words(source).into_iter().filter(|w| w.len() > 4 && heard.contains(w)).collect();
    leaked.dedup();
    leaked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_error_rate() {
        assert_eq!(wer("open textedit now", "Open TextEdit, now."), 0.0);
        assert!((wer("open textedit now", "open text edit now") - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(wer("a b", ""), 1.0);
    }

    #[test]
    fn leaks() {
        assert_eq!(leaked_words("Welcome back to the channel", "the channel is great"), vec!["channel"]);
        assert!(leaked_words("Welcome back", "").is_empty());
    }
}
