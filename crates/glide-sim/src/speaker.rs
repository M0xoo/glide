//! A person talking to Glide: a recognizer that hears a script at the pace people speak, and
//! reports it the way the real one does (the mic's level 20 times a second, the words so far
//! about once a second, the settled text once the turn is cut).

use glide_voice::{Recognizer, VoiceEvent};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Words a second, in a request said at a normal pace.
const PACE: f64 = 2.6;
/// How often Apple's recognizer reports the words so far (docs/voice-measurements.md).
const PARTIAL: Duration = Duration::from_millis(900);
/// A word shows up this long after it's said, at the soonest.
const LAG: Duration = Duration::from_millis(300);
/// The quicker recognizer: how often it reports, and how long after a word is said it has it.
const EARLY: Duration = Duration::from_millis(240);
const EARLY_LAG: Duration = Duration::from_millis(400);
/// From the cut to the settled text.
const FINAL: Duration = Duration::from_millis(120);

#[derive(Default)]
struct Turn {
    u: u64,
    heard: String,
}

pub struct Speaker {
    tx: Mutex<Sender<VoiceEvent>>,
    turn: Mutex<Turn>,
}

impl Speaker {
    pub fn new() -> (Arc<Speaker>, Receiver<VoiceEvent>) {
        let (tx, rx) = channel();
        let s = Speaker { tx: Mutex::new(tx), turn: Mutex::default() };
        s.send(VoiceEvent::Ready { locale: "en_US".into() });
        (Arc::new(s), rx)
    }

    fn send(&self, ev: VoiceEvent) {
        let _ = self.tx.lock().unwrap().send(ev);
    }

    /// Say `text` aloud (returns when the last word is out). `…` is a pause of a second.
    pub fn say(&self, text: &str) {
        let start = Instant::now();
        let mut said: Vec<(Duration, &str)> = Vec::new();
        let mut at = Duration::ZERO;
        for w in text.split_whitespace() {
            if w == "…" {
                at += Duration::from_secs(1);
            } else {
                at += Duration::from_secs_f64(1.0 / PACE);
                said.push((at, w));
            }
        }
        let (mut reported, mut last) = (0, Duration::ZERO);
        let (mut early, mut early_at) = (0, Duration::ZERO);
        loop {
            let now = start.elapsed();
            // Loud while a word is being said, quiet in a pause.
            let talking = said.iter().any(|(end, _)| now <= *end && now + Duration::from_secs_f64(1.0 / PACE) >= *end);
            self.send(VoiceEvent::Level(if talking { 0.04 } else { 0.0004 }));
            let out = said.iter().filter(|(end, _)| *end + LAG <= now).count();
            if out > reported && (now - last >= PARTIAL || out == said.len()) {
                (reported, last) = (out, now);
                self.hear(&said[..out]);
            }
            let out = said.iter().filter(|(end, _)| *end + EARLY_LAG <= now).count();
            if out > early && now - early_at >= EARLY {
                (early, early_at) = (out, now);
                let u = self.turn.lock().unwrap().u;
                self.send(VoiceEvent::Early { u, text: said[..out].iter().map(|s| s.1).collect::<Vec<_>>().join(" ") });
            }
            if now >= at {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // The last words come in just after they're said.
        std::thread::sleep(LAG);
        self.hear(&said);
        for _ in 0..80 {
            self.send(VoiceEvent::Level(0.0004));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn hear(&self, said: &[(Duration, &str)]) {
        let text = said.iter().map(|s| s.1).collect::<Vec<_>>().join(" ");
        let u = {
            let mut t = self.turn.lock().unwrap();
            t.heard = text.clone();
            t.u
        };
        self.send(VoiceEvent::Partial { u, text, loudness: None });
    }
}

impl Recognizer for Speaker {
    fn start(&self) {
        let u = {
            let mut t = self.turn.lock().unwrap();
            *t = Turn { u: t.u + 1, heard: String::new() };
            t.u
        };
        self.send(VoiceEvent::Listening { u });
    }

    fn next(&self) {
        let (old, u) = {
            let mut t = self.turn.lock().unwrap();
            let u = t.u + 1;
            (std::mem::replace(&mut *t, Turn { u, heard: String::new() }), u)
        };
        self.send(VoiceEvent::Listening { u });
        let tx = self.tx.lock().unwrap().clone();
        std::thread::spawn(move || {
            std::thread::sleep(FINAL);
            let _ = tx.send(VoiceEvent::Final { u: old.u, text: old.heard, loudness: None, alts: vec![], words: vec![] });
            let _ = tx.send(VoiceEvent::Ended { u: old.u, finalize_ms: FINAL.as_millis() as u64 });
        });
    }

    fn stop(&self) {
        self.next();
    }

    fn cancel(&self) {
        let u = self.turn.lock().unwrap().u;
        self.send(VoiceEvent::Cancelled { u });
    }

    fn set_context(&self, _: &[String]) {}
}
