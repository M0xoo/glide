//! The agent's condition for a watch, checked on this Mac on every read frame and every
//! spoken phrase, so the model is only woken when it holds.

/// Any one of these ends the watch. Text is matched without regard to case, spacing or
/// punctuation, so OCR's “Final: 2-1” matches “final 2 1”.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Until {
    /// Shown on screen.
    pub text: Vec<String>,
    /// Once on screen, then no longer (“Uploading…” gone).
    pub gone: Vec<String>,
    /// Said in the window's sound.
    pub said: Vec<String>,
    /// The screen held still this long (a video ended, a download finished).
    pub still_ms: Option<u64>,
    /// Seen in the picture, as described (“a kill feed entry”, “the streamer's face cam is
    /// gone”): checked by a model looking at frames as they change, not by reading text.
    pub looks: Vec<String>,
}

/// What made a watch stop.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// When, in ms since the watch started.
    pub t: u64,
    /// When the helper saw it, in ms since 1970.
    pub wall: u64,
    /// What held, for the agent: ““Final” on screen: Final 2-1”.
    pub what: String,
}

impl Until {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.gone.is_empty() && self.said.is_empty() && self.still_ms.is_none() && self.looks.is_empty()
    }
}

/// Lower-case letters and digits, one space between words.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars().flat_map(char::to_lowercase));
    }
    out
}

/// Whether `needle` is in `hay`, both normalized, as whole words (“final” isn't in “finally”).
fn has(hay: &str, needle: &str) -> bool {
    let needle = normalize(needle);
    !needle.is_empty() && format!(" {} ", normalize(hay)).contains(&format!(" {needle} "))
}

/// Checks an `Until` as frames and speech come in.
#[derive(Debug)]
pub struct Checker {
    until: Until,
    /// Since when (ms) the screen has held still, if it has.
    still_since: Option<u64>,
    /// After a hit, the screen must stop matching before it can match again: a `repeat`
    /// script runs once per time the button shows, not on every frame it stays up.
    armed: bool,
}

impl Checker {
    pub fn new(until: Until) -> Self {
        Self { until, still_since: None, armed: true }
    }

    /// Wait for the condition to stop holding before it can hit again.
    pub fn rearm(&mut self) {
        self.armed = false;
        self.still_since = None;
    }

    /// A read frame's text.
    pub fn on_shot(&mut self, t: u64, wall: u64, lines: &[String]) -> Option<Hit> {
        self.still_since = None;
        let hit = self.screen_holds(t, wall, lines);
        if !self.armed {
            self.armed = hit.is_none();
            return None;
        }
        hit
    }

    /// Whether the screen condition holds on these lines, armed or not.
    pub fn screen_holds(&self, t: u64, wall: u64, lines: &[String]) -> Option<Hit> {
        let screen = lines.join(" \n ");
        if let Some(n) = self.until.text.iter().find(|n| has(&screen, n)) {
            let line = lines.iter().find(|l| has(l, n)).cloned().unwrap_or_else(|| n.clone());
            return Some(Hit { t, wall, what: format!("“{n}” on screen: {line}") });
        }
        self.until.gone.iter().find(|n| !has(&screen, n)).map(|n| Hit { t, wall, what: format!("“{n}” is no longer on screen") })
    }

    /// A frame looked at: `px` pixels differ from the last read frame.
    pub fn on_frame(&mut self, t: u64, wall: u64, px: u32, changed_px: u32) -> Option<Hit> {
        let still_ms = self.until.still_ms?;
        if px >= changed_px {
            self.still_since = None;
            self.armed = true;
            return None;
        }
        if !self.armed {
            return None;
        }
        let since = *self.still_since.get_or_insert(t);
        (t - since >= still_ms).then(|| Hit { t, wall, what: format!("the screen held still for {} s", still_ms / 1000) })
    }

    pub fn on_speech(&mut self, t: u64, wall: u64, text: &str) -> Option<Hit> {
        let n = self.until.said.iter().find(|n| has(text, n))?;
        Some(Hit { t, wall, what: format!("“{n}” was said: {text}") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn text_matches_whole_words_whatever_the_case_and_punctuation() {
        let mut c = Checker::new(Until { text: vec!["final 2-1".into()], ..Default::default() });
        assert_eq!(c.on_shot(40_000, 1, &lines(&["Shaping and proofing", "Score 2-1"])), None);
        let hit = c.on_shot(41_000, 2, &lines(&["Shaping and proofing", "FINAL: 2 1"])).expect("matches");
        assert_eq!((hit.t, hit.wall), (41_000, 2));
        assert!(hit.what.contains("FINAL: 2 1"), "{}", hit.what);
        let mut c = Checker::new(Until { text: vec!["final".into()], ..Default::default() });
        assert_eq!(c.on_shot(0, 0, &lines(&["Finally, bake it"])), None, "not inside another word");
    }

    #[test]
    fn gone_fires_on_the_first_read_without_it() {
        let mut c = Checker::new(Until { gone: vec!["Uploading".into()], ..Default::default() });
        assert_eq!(c.on_shot(0, 0, &lines(&["Uploading… 40%"])), None);
        assert!(c.on_shot(5_000, 0, &lines(&["Upload complete"])).is_some());
    }

    #[test]
    fn still_needs_the_whole_quiet_time_without_a_change() {
        let mut c = Checker::new(Until { still_ms: Some(3_000), ..Default::default() });
        assert_eq!(c.on_frame(0, 0, 0, 4), None);
        assert_eq!(c.on_frame(2_000, 0, 0, 4), None);
        assert_eq!(c.on_frame(2_500, 0, 9, 4), None, "something moved: start over");
        assert_eq!(c.on_frame(5_000, 0, 1, 4), None, "a pixel or two is noise");
        assert_eq!(c.on_frame(7_500, 0, 0, 4), None);
        assert!(c.on_frame(8_000, 0, 0, 4).is_some(), "3 s since the first still frame");
    }

    #[test]
    fn a_rearmed_condition_waits_for_the_screen_to_stop_matching() {
        let mut c = Checker::new(Until { text: vec!["Skip Ad".into()], ..Default::default() });
        assert!(c.on_shot(0, 0, &lines(&["Skip Ad"])).is_some());
        c.rearm();
        assert_eq!(c.on_shot(1_000, 0, &lines(&["Skip Ad"])), None, "the same button still up");
        assert_eq!(c.on_shot(2_000, 0, &lines(&["Your video"])), None, "gone: armed again");
        assert!(c.on_shot(60_000, 0, &lines(&["Skip Ad"])).is_some(), "the next ad");

        let mut c = Checker::new(Until { still_ms: Some(1_000), ..Default::default() });
        assert!(c.on_frame(1_000, 0, 0, 4).is_none());
        assert!(c.on_frame(2_000, 0, 0, 4).is_some());
        c.rearm();
        assert!(c.on_frame(5_000, 0, 0, 4).is_none(), "still the same stillness");
        assert!(c.on_frame(5_500, 0, 9, 4).is_none());
        assert!(c.on_frame(6_000, 0, 0, 4).is_none());
        assert!(c.on_frame(7_000, 0, 0, 4).is_some(), "moved, then still again");
    }

    #[test]
    fn said_matches_the_transcript() {
        let mut c = Checker::new(Until { said: vec!["dutch oven".into()], ..Default::default() });
        assert_eq!(c.on_speech(1, 1, "Shape a tight ball."), None);
        assert!(c.on_speech(2, 2, "Finally bake it hot in a Dutch oven.").is_some());
        assert_eq!(normalize("  Dutch-Oven!! "), "dutch oven");
    }
}
