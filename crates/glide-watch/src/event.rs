//! What the helper (`helper/watch.swift`) reports, one JSON object a line.

use serde::Deserialize;

/// Times: `t` in ms since the watch started (the video's own time for a file), `wall` in ms
/// since 1970, when the helper reported it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Event {
    Ready {
        app: String,
        title: String,
        /// The window's number (`CGWindowID`; 0 for a file).
        #[serde(default)]
        window: u32,
        /// The window's frame in screen points (0, 0 and the video's size for a file).
        #[serde(default)]
        x: f64,
        #[serde(default)]
        y: f64,
        #[serde(default)]
        w: f64,
        #[serde(default)]
        h: f64,
        #[serde(default)]
        audio: bool,
    },
    /// A frame looked at. `d`: scene distance from the frame before (0–64 bits); `px`: pixels
    /// changed since the last shot.
    Frame { t: u64, wall: u64, d: u32, px: u32 },
    /// A frame kept and read: saved at `path`, `lines` of text read in it, each where `boxes`
    /// says ([x, y, w, h] as fractions of the frame, from its top left).
    Shot {
        t: u64,
        wall: u64,
        path: String,
        lines: Vec<String>,
        #[serde(default)]
        boxes: Vec<[f64; 4]>,
        ocr_ms: u64,
        why: Why,
    },
    /// A phrase said in the window's sound, from `start` to `end` seconds.
    Speech { start: f64, end: f64, text: String, wall: u64 },
    Status { message: String },
    Error {
        message: String,
        #[serde(default)]
        permission: bool,
    },
    Ended { reason: String },
}

/// Why a frame was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    First,
    /// Different enough from the last shot to be a new scene.
    Scene,
    /// Something in it changed (a line of text, a number) since the last shot.
    Changed,
}

impl Event {
    pub fn parse(line: &str) -> Option<Event> {
        serde_json::from_str(line).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_helpers_lines() {
        let shot = r#"{"type":"shot","t":41000,"wall":5,"hash":"ab","path":"/x/shot-00007.jpg","lines":["Final 2-1"],"ocr_ms":91,"why":"changed"}"#;
        assert_eq!(
            Event::parse(shot),
            Some(Event::Shot {
                t: 41_000,
                wall: 5,
                path: "/x/shot-00007.jpg".into(),
                lines: vec!["Final 2-1".into()],
                boxes: vec![],
                ocr_ms: 91,
                why: Why::Changed
            })
        );
        let said = r#"{"type":"speech","start":1.74,"end":9.36,"text":"You need flour.","wall":9}"#;
        assert!(matches!(Event::parse(said), Some(Event::Speech { start, .. }) if start == 1.74));
        assert_eq!(Event::parse(r#"{"type":"error","message":"no","permission":true}"#), Some(Event::Error { message: "no".into(), permission: true }));
        assert_eq!(Event::parse("not json"), None);
        assert_eq!(Event::parse(r#"{"type":"window","app":"x"}"#), None, "an event Glide doesn't know is skipped");
    }
}
