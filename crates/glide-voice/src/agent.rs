//! [`AppleSpeech`], with the user's own agent having the last word on what was said, when it
//! can hear: Claude Code's dictation ([`crate::claude`]) or Codex's live voice ([`crate::codex`]).
//!
//! Runs [`Relay`] or [`Live`] (which decide): the worker with its clock, and the sessions.

use crate::apple::AppleSpeech;
use crate::claude::{self, ClaudeCode};
use crate::codex::{self, Codex, Said};
use crate::live::{self, Live};
use crate::relay::{self, Relay};
use crate::{Recognizer, VoiceEvent};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// An agent that can hear.
#[derive(Clone, PartialEq)]
pub enum Ear {
    Claude(ClaudeCode),
    Codex(Codex),
}

/// It stopped working (no network, signed out): tried again after this long.
const AGAIN: Duration = Duration::from_secs(300);
pub(crate) const TICK: Duration = Duration::from_millis(30);

pub(crate) enum Msg {
    Start,
    Soon,
    Next,
    Stop,
    Cancel,
    Use(Option<Ear>),
    Apple(VoiceEvent),
    /// From Claude Code's session number `.0`: what it drew, the words it was about to send, its
    /// end.
    Drew(u64, String),
    /// What its prompt shows now: the words so far, as it hears them.
    Shows(u64, String),
    Heard(u64, String),
    Gone(u64),
    /// From Codex's session number `.0`.
    Codex(u64, Said),
}

pub struct WithAgent {
    apple: Arc<AppleSpeech>,
    tx: Sender<Msg>,
}

impl WithAgent {
    pub fn wrap(apple: AppleSpeech, events: Receiver<VoiceEvent>) -> Result<(Self, Receiver<VoiceEvent>), String> {
        let apple = Arc::new(apple);
        let (tx, rx) = channel();
        let (out, out_rx) = channel();
        let from_apple = tx.clone();
        let spawn = |name: &str, f: Box<dyn FnOnce() + Send>| std::thread::Builder::new().name(name.into()).spawn(f).map_err(|e| e.to_string());
        spawn("glide-voice-apple", Box::new(move || while events.recv().is_ok_and(|ev| from_apple.send(Msg::Apple(ev)).is_ok()) {}))?;
        let worker = Worker {
            apple: apple.clone(),
            tx: tx.clone(),
            out,
            relay: Relay::default(),
            live: Live::default(),
            with: None,
            claude: None,
            codex: None,
            number: 0,
            language: None,
            tried: None,
            started: Instant::now(),
        };
        spawn("glide-voice-agent", Box::new(move || worker.run(&rx)))?;
        Ok((Self { apple, tx }, out_rx))
    }

    fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
    }
}

impl Recognizer for WithAgent {
    fn start(&self) {
        self.send(Msg::Start);
    }
    fn soon(&self) {
        self.send(Msg::Soon);
    }
    fn next(&self) {
        self.send(Msg::Next);
    }
    fn stop(&self) {
        self.send(Msg::Stop);
    }
    fn cancel(&self) {
        self.send(Msg::Cancel);
    }
    fn shutdown(&self) {
        self.send(Msg::Use(None));
        self.apple.shutdown();
    }
    fn judge_turn(&self) {
        self.apple.judge_turn();
    }
    fn set_context(&self, words: &[String]) {
        self.apple.set_context(words);
    }
    fn use_agent(&self, with: Option<Ear>) {
        self.send(Msg::Use(with));
    }
}

struct Worker {
    apple: Arc<AppleSpeech>,
    tx: Sender<Msg>,
    out: Sender<VoiceEvent>,
    /// With Codex, `live` decides; with Claude (or neither), `relay`.
    relay: Relay,
    live: Live,
    with: Option<Ear>,
    claude: Option<claude::Session>,
    codex: Option<codex::Session>,
    number: u64,
    /// The language Apple listens in, once it's up.
    language: Option<String>,
    /// When the agent's ear was last started.
    tried: Option<Instant>,
    started: Instant,
}

impl Worker {
    fn run(mut self, rx: &Receiver<Msg>) {
        loop {
            let msg = if self.relay.waits() && self.live.waits() {
                match rx.recv() {
                    Ok(m) => Some(m),
                    Err(_) => return,
                }
            } else {
                match rx.recv_timeout(TICK) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            };
            let now = self.now();
            let exited = matches!(msg, Some(Msg::Apple(VoiceEvent::Exited)));
            let heard = match msg {
                None => self.relay(|r| r.time(now)) && self.live(|l| l.time(now)),
                Some(m) => self.take(m, now),
            };
            if !heard || exited {
                return;
            }
            self.bring_up();
        }
    }

    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn on_codex(&self) -> bool {
        matches!(self.with, Some(Ear::Codex(_)))
    }

    /// Both ears' answer to the same thing: only the one in use has one. `false`: nobody listens
    /// to the events any more.
    fn either(&mut self, relay: impl FnOnce(&mut Relay) -> Vec<relay::Do>, live: impl FnOnce(&mut Live) -> Vec<live::Do>) -> bool {
        if self.on_codex() {
            self.live(live)
        } else {
            self.relay(relay)
        }
    }

    fn take(&mut self, m: Msg, now: u64) -> bool {
        match m {
            Msg::Start => self.apple.start(),
            Msg::Soon => return self.either(|r| r.soon(now), |_| vec![]),
            // The agent first: its recording ends where Apple's utterance does.
            Msg::Next => {
                let go_on = self.either(|r| r.cut(now), |l| l.cut(now));
                self.apple.next();
                return go_on;
            }
            Msg::Stop => {
                let go_on = self.either(|r| r.cut(now), |l| l.cut(now));
                self.apple.stop();
                return go_on;
            }
            Msg::Cancel => {
                let go_on = self.either(|r| r.cancelled(now), |l| l.cancelled(now));
                self.apple.cancel();
                return go_on;
            }
            Msg::Use(with) => {
                if with != self.with {
                    self.tried = None;
                    (self.claude, self.codex) = (None, None);
                    let go_on = self.relay(Relay::let_go) && self.live(|l| l.gone(None));
                    self.with = with;
                    // The mic's sound is encoded for Codex only while there is one to hear it.
                    self.apple.send_audio(false);
                    return go_on;
                }
            }
            Msg::Apple(VoiceEvent::Audio(packet)) => return !self.on_codex() || self.live(|l| l.audio(packet, now)),
            Msg::Apple(ev) => {
                if let VoiceEvent::Ready { locale } = &ev {
                    self.language = locale.split(['_', '-']).next().map(str::to_lowercase);
                }
                let again = ev.clone();
                return self.either(|r| r.heard_by_apple(ev, now), |l| l.heard_by_apple(again, now));
            }
            Msg::Drew(n, text) if n == self.number => return self.relay(|r| r.drew(&text, now)),
            Msg::Shows(n, text) if n == self.number => return self.relay(|r| r.shows(&text, now)),
            Msg::Heard(n, text) if n == self.number => return self.relay(|r| r.heard_by_claude(&text, now)),
            Msg::Gone(n) if n == self.number => {
                self.claude = None;
                return self.relay(|r| r.gone(now));
            }
            Msg::Codex(n, said) if n == self.number => return self.codex_said(said, now),
            Msg::Drew(..) | Msg::Shows(..) | Msg::Heard(..) | Msg::Gone(_) | Msg::Codex(..) => {}
        }
        true
    }

    fn codex_said(&mut self, said: Said, now: u64) -> bool {
        match said {
            Said::Ready if self.live.is_off() => self.live.ready(),
            Said::Ready => {}
            Said::Answered => self.live.answered(),
            Said::Heard(more) => return self.live(|l| l.heard_by_codex(&more, now)),
            Said::Done(text) => return self.live(|l| l.codex_done(&text, now)),
            Said::Dropped(why) => {
                self.codex = None;
                self.status(format!("Codex's live voice: {why}"));
                let go_on = self.live(|l| l.dropped(now));
                if !self.live.is_off() {
                    self.start_codex();
                }
                return go_on;
            }
            Said::Gone(why) => {
                self.stop_codex();
                self.status(format!("Codex's live voice: {why}; using Apple's speech recognition"));
                return self.live(|l| l.gone(Some(why)));
            }
        }
        true
    }

    /// `false`: nobody listens to the events any more.
    fn relay(&mut self, f: impl FnOnce(&mut Relay) -> Vec<relay::Do>) -> bool {
        for d in f(&mut self.relay) {
            match d {
                relay::Do::Emit(ev) => {
                    if self.out.send(ev).is_err() {
                        return false;
                    }
                }
                relay::Do::Keys(k) => {
                    if let Some(s) = &mut self.claude {
                        s.press(k);
                    }
                }
                relay::Do::GiveUp(why) => {
                    self.claude = None;
                    self.status(format!("{why}; using Apple's speech recognition"));
                }
            }
        }
        true
    }

    fn live(&mut self, f: impl FnOnce(&mut Live) -> Vec<live::Do>) -> bool {
        for d in f(&mut self.live) {
            match d {
                live::Do::Emit(ev) => {
                    if self.out.send(ev).is_err() {
                        return false;
                    }
                }
                live::Do::Dial => {
                    if let Some(s) = &self.codex {
                        s.dial();
                    }
                }
                live::Do::Send(packet) => {
                    if let Some(s) = &self.codex {
                        s.audio(packet);
                    }
                }
                // A session is good for one call: the next one is made ready.
                live::Do::HangUp => self.start_codex(),
                live::Do::GiveUp(why) => {
                    self.stop_codex();
                    self.status(format!("{why}; using Apple's speech recognition"));
                }
            }
        }
        true
    }

    fn status(&self, text: String) {
        let _ = self.out.send(VoiceEvent::Status(text));
    }

    /// Start the agent's ear if it's wanted and isn't there: Claude's at launch, so it hears the
    /// first sentence too (its mic opens only with Glide's), Codex's once the mic is first used.
    /// And again a while after it stopped working.
    fn bring_up(&mut self) {
        let due = self.tried.is_none_or(|t| t.elapsed() > AGAIN);
        let Some(language) = self.language.clone().filter(|_| due) else { return };
        match &self.with {
            Some(Ear::Claude(with)) if self.claude.is_none() && self.relay.is_off() && claude::LANGUAGES.contains(&language.as_str()) => {
                self.tried = Some(Instant::now());
                self.number += 1;
                match claude::Session::start(with, &language, self.number, &self.tx) {
                    Ok(s) => {
                        self.claude = Some(s);
                        self.relay.started(self.started.elapsed().as_millis() as u64);
                    }
                    Err(e) => self.status(format!("Claude Code's dictation: {e}")),
                }
            }
            Some(Ear::Codex(_)) if self.codex.is_none() && self.live.is_off() && self.live.listening() => {
                self.tried = Some(Instant::now());
                self.start_codex();
            }
            _ => {}
        }
    }

    /// Codex doesn't hear the user for now: tried again only after a while (a new session would
    /// start with a clean slate, and fail the same way at once).
    fn stop_codex(&mut self) {
        self.codex = None;
        self.tried = Some(Instant::now());
        self.apple.send_audio(false);
    }

    fn start_codex(&mut self) {
        let Some(Ear::Codex(with)) = &self.with else { return };
        self.number += 1;
        // The one before ends here, and its call with it.
        self.codex = match codex::Session::start(with, self.number, &self.tx) {
            Ok(s) => {
                self.apple.send_audio(true);
                Some(s)
            }
            Err(e) => {
                self.status(format!("Codex's live voice: {e}"));
                None
            }
        };
    }
}
