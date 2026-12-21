//! What a recognizer reports, and the parser for the helper's JSON lines.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mic {
    Granted,
    Denied,
    Undetermined,
}

/// How loud the audio behind some recognized words was.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    /// Share of the audio above the talking level (0–1): someone at the mic is loud most of the
    /// time they talk, a voice across the room only now and then.
    pub loud: f32,
    /// The loudest moment (RMS).
    pub peak: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum VoiceEvent {
    /// The model is loaded and an utterance is warm.
    Ready { locale: String },
    Permission(Mic),
    /// Something slow is happening (e.g. the speech model downloading).
    Status(String),
    /// Utterance `u` is taking the audio (the mic is open).
    Listening { u: u64 },
    /// Input level, root mean square, roughly 0 to 1.
    Level(f32),
    /// Who heard the final words that follow, when it isn't simply Apple (for the log).
    Source(String),
    /// All said so far in utterance `u`, as the quicker, rougher recognizer hears it: up to 0.8 s
    /// before the same words come as `Partial`. Only for what may start early.
    Early { u: u64, text: String },
    /// Volatile words of utterance `u`: replace the previous guess.
    Partial { u: u64, text: String, loudness: Option<Loudness> },
    /// Settled words of utterance `u`: append them. `loudness` is `None` when the recognizer
    /// doesn't report it; `alts` are its other readings of the same audio; `words` is the text
    /// in pieces, each with the peak (RMS) of its own audio (empty when not reported).
    Final { u: u64, text: String, loudness: Option<Loudness>, alts: Vec<String>, words: Vec<(String, f32)> },
    /// Everything said in utterance `u` has been delivered (after `stop` or `next`).
    Ended { u: u64, finalize_ms: u64 },
    Cancelled { u: u64 },
    Error { message: String, permission: bool },
    /// The recognizer process is gone.
    Exited,
    /// The chance (0–1) the turn so far is finished, from how it sounds (after `judge_turn`).
    Turn { p: f32 },
    /// 20 ms of what the mic hears, as an Opus packet (only while it's asked for; never leaves
    /// this crate).
    Audio(Vec<u8>),
    /// Tests only: a recording fed into the mic started (`true`) or ended (`false`).
    Injected { playing: bool },
}

/// Standard base64, as the helper writes it. `None` if it isn't.
fn base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=').as_bytes();
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    for four in text.chunks(4) {
        let mut bits = 0u32;
        for &c in four {
            let six = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            bits = bits << 6 | u32::from(six);
        }
        bits <<= 6 * (4 - four.len());
        out.extend_from_slice(&bits.to_be_bytes()[1..four.len()]);
    }
    Some(out)
}

/// One line of the helper's output.
pub fn parse(line: &str) -> Option<VoiceEvent> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    let u = v["u"].as_u64().unwrap_or(0);
    let loudness = || Some(Loudness { loud: v["loud"].as_f64()? as f32, peak: v["peak"].as_f64()? as f32 });
    Some(match v["type"].as_str()? {
        "ready" => VoiceEvent::Ready { locale: text("locale") },
        "permission" => VoiceEvent::Permission(match v["mic"].as_str()? {
            "granted" => Mic::Granted,
            "denied" => Mic::Denied,
            _ => Mic::Undetermined,
        }),
        "status" => VoiceEvent::Status(text("message")),
        "listening" => VoiceEvent::Listening { u },
        "level" => VoiceEvent::Level(v["rms"].as_f64()? as f32),
        "partial" => VoiceEvent::Partial { u, text: text("text"), loudness: loudness() },
        "early" => VoiceEvent::Early { u, text: text("text") },
        "final" => VoiceEvent::Final {
            u,
            text: text("text"),
            loudness: loudness(),
            alts: v["alts"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
            words: v["words"]
                .as_array()
                .map(|a| a.iter().filter_map(|w| Some((w[0].as_str()?.to_string(), w[1].as_f64()? as f32))).collect())
                .unwrap_or_default(),
        },
        "ended" => VoiceEvent::Ended { u, finalize_ms: v["finalize_ms"].as_u64().unwrap_or(0) },
        "cancelled" => VoiceEvent::Cancelled { u },
        "turn" => VoiceEvent::Turn { p: v["p"].as_f64()? as f32 },
        "audio" => VoiceEvent::Audio(base64(v["opus"].as_str()?)?),
        "injecting" => VoiceEvent::Injected { playing: true },
        "injected" => VoiceEvent::Injected { playing: false },
        "error" => VoiceEvent::Error { message: text("message"), permission: v["permission"].as_bool().unwrap_or(false) },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_helper_event() {
        assert_eq!(parse(r#"{"type":"ready","locale":"en_US"}"#), Some(VoiceEvent::Ready { locale: "en_US".into() }));
        assert_eq!(parse(r#"{"type":"permission","mic":"denied"}"#), Some(VoiceEvent::Permission(Mic::Denied)));
        assert_eq!(parse(r#"{"type":"listening","u":2}"#), Some(VoiceEvent::Listening { u: 2 }));
        assert_eq!(parse(r#"{"type":"partial","u":2,"text":"open saf"}"#), Some(VoiceEvent::Partial { u: 2, text: "open saf".into(), loudness: None }));
        assert_eq!(parse(r#"{"type":"final","u":2,"text":"Open Safari."}"#), Some(VoiceEvent::Final { u: 2, text: "Open Safari.".into(), loudness: None, alts: vec![], words: vec![] }));
        assert_eq!(
            parse(r#"{"type":"final","u":2,"text":"Launch Sigma.","alts":["Launch Figma."]}"#),
            Some(VoiceEvent::Final { u: 2, text: "Launch Sigma.".into(), loudness: None, alts: vec!["Launch Figma.".into()], words: vec![] })
        );
        assert_eq!(
            parse(r#"{"type":"final","u":2,"text":"Hi.","loud":0.25,"peak":0.02,"t":1}"#),
            Some(VoiceEvent::Final { u: 2, text: "Hi.".into(), loudness: Some(Loudness { loud: 0.25, peak: 0.02 }), alts: vec![], words: vec![] })
        );
        assert_eq!(
            parse(r#"{"type":"final","u":2,"text":"Open it.","words":[["Open",0.06],[" it.",0.01]]}"#),
            Some(VoiceEvent::Final { u: 2, text: "Open it.".into(), loudness: None, alts: vec![], words: vec![("Open".into(), 0.06), (" it.".into(), 0.01)] })
        );
        assert_eq!(parse(r#"{"type":"level","rms":0.25}"#), Some(VoiceEvent::Level(0.25)));
        assert_eq!(parse(r#"{"type":"turn","p":0.5,"ms":3}"#), Some(VoiceEvent::Turn { p: 0.5 }));
        assert_eq!(parse(r#"{"type":"turn","error":"no model"}"#), None);
        assert_eq!(parse(r#"{"type":"ended","u":2,"finalize_ms":207}"#), Some(VoiceEvent::Ended { u: 2, finalize_ms: 207 }));
        assert_eq!(parse(r#"{"type":"cancelled","u":2}"#), Some(VoiceEvent::Cancelled { u: 2 }));
        assert_eq!(
            parse(r#"{"type":"error","message":"no mic","permission":true}"#),
            Some(VoiceEvent::Error { message: "no mic".into(), permission: true })
        );
    }

    #[test]
    fn ignores_noise() {
        assert_eq!(parse(r#"{"type":"audio","opus":"eAEa9eg="}"#), Some(VoiceEvent::Audio(vec![0x78, 1, 0x1a, 0xf5, 0xe8])));
        assert_eq!(parse(r#"{"type":"audio","opus":"//79"}"#), Some(VoiceEvent::Audio(vec![0xff, 0xfe, 0xfd])));
        assert_eq!(parse(r#"{"type":"audio","opus":"a b"}"#), None);
        assert_eq!(parse("not json"), None);
        assert_eq!(parse(r#"{"type":"mystery"}"#), None);
        assert_eq!(parse(r#"{"no":"type"}"#), None);
    }
}
