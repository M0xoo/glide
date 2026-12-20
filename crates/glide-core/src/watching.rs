//! A watch running on this Mac (the agent's `watch` tool), as the panel shows it: a chip with
//! the time so far, what it waits for when asked, and × to stop it.

#[derive(Clone, Debug, PartialEq)]
pub struct Watching {
    pub id: u64,
    /// The app whose window is watched ("Google Chrome").
    pub app: String,
    /// What it waits for, as the rest of “Watching Chrome …”: “for the champion to die”.
    pub what: String,
    /// When it started (engine clock, ms).
    pub started_ms: u64,
    /// Seconds watched, as shown: moved on once a second, so the panel redraws that often.
    pub elapsed_s: u64,
}

pub(crate) fn clock(s: u64) -> String {
    if s >= 3_600 {
        format!("{}:{:02}:{:02}", s / 3_600, s % 3_600 / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl Watching {
    /// “2:14”, “1:02:05” past an hour.
    pub fn clock(&self) -> String {
        clock(self.elapsed_s)
    }

    /// The whole sentence: “Watching Chrome for the champion to die”.
    pub fn sentence(&self) -> String {
        let app = self.app.strip_prefix("Google ").unwrap_or(&self.app);
        if self.what.is_empty() {
            format!("Watching {app}")
        } else {
            format!("Watching {app} {}", self.what)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(elapsed_s: u64, what: &str) -> Watching {
        Watching { id: 1, app: "Google Chrome".into(), what: what.into(), started_ms: 0, elapsed_s }
    }

    #[test]
    fn reads_the_time_and_what_it_waits_for() {
        assert_eq!(w(0, "").clock(), "0:00");
        assert_eq!(w(134, "").clock(), "2:14");
        assert_eq!(w(3_725, "").clock(), "1:02:05");
        assert_eq!(w(0, "for the champion to die").sentence(), "Watching Chrome for the champion to die");
        assert_eq!(w(0, "").sentence(), "Watching Chrome");
    }
}
