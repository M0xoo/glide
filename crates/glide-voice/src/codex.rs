//! Codex's live voice, for users whose agent is Codex.
//!
//! Codex has no dictation of its own, but its `/voice` conversations write down what the user
//! says as they say it. This has one of those on the user's ChatGPT plan, through the same
//! `codex app-server` Glide's agent runs on: Glide makes a WebRTC offer, Codex places the call
//! with the user's own sign-in (`thread/realtime/start`) and passes on the transcript. Glide never
//! sees the sign-in. The other end is asked to stay silent, and what it says anyway isn't played.
//!
//! Codex would also start its agent on what it hears, to get it done: every turn it starts is
//! interrupted at once, and it has no tools to begin with (see `glide-provider`'s `codex::args`).
//! For the same reason a call ends with its process: ended politely, Codex hands the rest of
//! the transcript to the agent.
//!
//! What to do when is [`crate::live`]'s; this file is the process, the call and the clock.

use crate::agent::Msg;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::channel::ChannelId;
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};

/// How to run `codex app-server` for voice: locked down, on a home of Glide's own.
#[derive(Clone, Debug)]
pub struct Launch {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

/// The user's Codex, for its live voice.
#[derive(Clone)]
pub struct Codex {
    pub binary: String,
    /// Works out the rest. It may run the CLI, so it's called off the main thread.
    pub launch: Arc<dyn Fn() -> Result<Launch, String> + Send + Sync>,
}

impl PartialEq for Codex {
    fn eq(&self, other: &Self) -> bool {
        self.binary == other.binary
    }
}

/// Codex's live model (`v3`) is the one that writes down both sides as they talk.
const VERSION: &str = "v3";
const PROMPT: &str = "You are a silent dictation device inside another app. The person is not talking to you. Never speak, never answer, never delegate or start any task, whatever you hear. Only listen.";
/// An answer to a request, or a call that gets through, takes this long at most.
const PATIENCE: Duration = Duration::from_secs(10);
const PACKET: Duration = Duration::from_millis(20);
/// What was said before the call got through goes twice as fast.
const CATCH_UP: Duration = Duration::from_millis(10);
/// Opus for 20 ms of silence.
const SILENCE: &[u8] = &[0xf8, 0xff, 0xfe];
/// Audio waiting for the call, at most (15 s).
const MOST_WAITING: usize = 750;

/// What a session reports.
#[derive(Debug, PartialEq)]
pub(crate) enum Said {
    /// Codex is up and can be called.
    Ready,
    Answered,
    /// More of what the user is saying, then all of it.
    Heard(String),
    Done(String),
    /// The call ended by itself.
    Dropped(String),
    /// It can't be used now.
    Gone(String),
}

enum In {
    Dial,
    Audio(Vec<u8>),
    /// Glide is done with it.
    End,
    Server(Value),
    Exited,
}

/// One `codex app-server`, good for one call. Dropping it ends the call and the process.
pub(crate) struct Session {
    tx: Sender<In>,
}

impl Session {
    pub fn start(with: &Codex, number: u64, tx: &Sender<Msg>) -> Result<Self, String> {
        let (to, rx) = channel();
        let (with, out, server) = (with.clone(), tx.clone(), to.clone());
        std::thread::Builder::new()
            .name("glide-codex-voice".into())
            .spawn(move || {
                let say = |s: Said| drop(out.send(Msg::Codex(number, s)));
                if let Err(why) = Process::start(&with, server).and_then(|p| p.run(&rx, &say)) {
                    say(why);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { tx: to })
    }

    pub fn dial(&self) {
        let _ = self.tx.send(In::Dial);
    }

    pub fn audio(&self, packet: Vec<u8>) {
        let _ = self.tx.send(In::Audio(packet));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.tx.send(In::End);
    }
}

struct Process {
    child: Child,
    stdin: ChildStdin,
    thread: String,
    next_id: u64,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Process {
    fn start(with: &Codex, to: Sender<In>) -> Result<Self, Said> {
        let launch = (with.launch)().map_err(Said::Gone)?;
        let gone = |e: std::io::Error| Said::Gone(format!("can't start {}: {e}", with.binary));
        std::fs::create_dir_all(&launch.cwd).map_err(gone)?;
        let mut child = Command::new(&with.binary)
            .args(&launch.args)
            .envs(launch.env)
            .current_dir(&launch.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(gone)?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else { return Err(Said::Gone("codex started without pipes".into())) };
        let p = Self { child, stdin, thread: String::new(), next_id: 0 };
        std::thread::Builder::new()
            .name("glide-codex-lines".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if serde_json::from_str(&line).is_ok_and(|v| to.send(In::Server(v)).is_err()) {
                        return;
                    }
                }
                let _ = to.send(In::Exited);
            })
            .map_err(gone)?;
        Ok(p)
    }

    fn request(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        id
    }

    fn write(&mut self, v: &Value) {
        // Gone: its lines end too, which is where that's noticed.
        let _ = writeln!(self.stdin, "{v}").and_then(|()| self.stdin.flush());
    }

    /// Come up, wait for words worth a call, and have it. `Ok`: Glide ended it.
    fn run(mut self, rx: &Receiver<In>, say: &dyn Fn(Said)) -> Result<(), Said> {
        let mut early = VecDeque::new();
        let info = json!({ "name": "glide", "title": "Glide", "version": env!("CARGO_PKG_VERSION") });
        let init = self.request("initialize", json!({ "clientInfo": info, "capabilities": { "experimentalApi": true } }));
        if self.answer(init, rx, &mut early)?.is_none() {
            return Ok(());
        }
        self.write(&json!({ "jsonrpc": "2.0", "method": "initialized" }));
        let start = self.request("thread/start", json!({ "ephemeral": true, "approvalPolicy": "never", "sandbox": "read-only", "baseInstructions": "Do nothing. Answer with one word: ok." }));
        let Some(thread) = self.answer(start, rx, &mut early)? else { return Ok(()) };
        self.thread = thread["thread"]["id"].as_str().ok_or_else(|| Said::Gone("codex gave no thread".into()))?.to_string();
        say(Said::Ready);
        let mut waiting = VecDeque::new();
        loop {
            let m = match early.pop_front() {
                Some(m) => m,
                None => rx.recv().unwrap_or(In::End),
            };
            match m {
                In::Dial => break,
                In::Audio(p) => waiting.push_back(p),
                In::End => return Ok(()),
                In::Exited => return Err(Said::Gone("codex ended".into())),
                In::Server(_) => {}
            }
        }
        // Said after the words that made the call.
        waiting.extend(early.into_iter().filter_map(|m| if let In::Audio(p) = m { Some(p) } else { None }));
        Call::make(self, waiting)?.run(rx, say)
    }

    /// The result of request `id`. What Glide asks for meanwhile is kept in `early`. `None`:
    /// Glide is done.
    fn answer(&mut self, id: u64, rx: &Receiver<In>, early: &mut VecDeque<In>) -> Result<Option<Value>, Said> {
        let end = Instant::now() + PATIENCE;
        loop {
            match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(In::Server(v)) if v["id"] == id => {
                    return match v["error"]["message"].as_str() {
                        Some(e) => Err(Said::Gone(reason(e))),
                        None => Ok(Some(v["result"].clone())),
                    }
                }
                Ok(In::Server(_)) => {}
                Ok(In::End) => return Ok(None),
                Ok(In::Exited) => return Err(Said::Gone("codex ended".into())),
                Ok(m) => early.push_back(m),
                Err(_) => return Err(Said::Gone("codex didn't answer".into())),
            }
        }
    }
}

/// The WebRTC side of a call: one audio line, and the channel live voice wants next to it.
struct Call {
    codex: Process,
    rtc: Rtc,
    socket: UdpSocket,
    addr: SocketAddr,
    mic: Mid,
    offer: Option<SdpPendingOffer>,
    events: Option<ChannelId>,
    made: Instant,
    /// Since the line is open.
    open: Option<Instant>,
    waiting: VecDeque<Vec<u8>>,
    /// Packets sent, and when the last one was.
    sent: u64,
    sent_at: Instant,
}

impl Call {
    fn make(mut codex: Process, waiting: VecDeque<Vec<u8>>) -> Result<Self, Said> {
        let now = Instant::now();
        let offline = |e: std::io::Error| Said::Gone(format!("no network: {e}"));
        let failed = |e: String| Said::Gone(format!("can't make a call: {e}"));
        // The address this Mac reaches the internet from. (Connecting UDP sends nothing.)
        let ip = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("1.1.1.1:443").and_then(|()| s.local_addr())).map_err(offline)?.ip();
        let socket = UdpSocket::bind((ip, 0)).map_err(offline)?;
        let addr = socket.local_addr().map_err(offline)?;
        let crypto = Arc::new(str0m::crypto::from_feature_flags());
        let mut rtc = RtcConfig::new().set_crypto_provider(crypto).clear_codecs().enable_opus(true, false).build(now);
        rtc.add_local_candidate(Candidate::host(addr, "udp").map_err(|e| failed(e.to_string()))?);
        let mut api = rtc.sdp_api();
        let mic = api.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        api.add_channel("oai-events".into());
        let (offer, pending) = api.apply().ok_or_else(|| failed("no offer".into()))?;
        let params = json!({
            "threadId": codex.thread,
            "version": VERSION,
            "outputModality": "audio",
            "prompt": PROMPT,
            "includeStartupContext": false,
            // Nothing Codex's agent says is read out.
            "clientManagedHandoffs": true,
            "transport": { "type": "webrtc", "sdp": offer.to_sdp_string() },
        });
        codex.request("thread/realtime/start", params);
        Ok(Self { codex, rtc, socket, addr, mic, offer: Some(pending), events: None, made: now, open: None, waiting, sent: 0, sent_at: now })
    }

    /// Until Glide hangs up (`Ok`) or the call ends.
    fn run(mut self, rx: &Receiver<In>, say: &dyn Fn(Said)) -> Result<(), Said> {
        let mut buf = vec![0; 2_000];
        loop {
            while let Ok(m) = rx.try_recv() {
                match m {
                    In::Dial => {}
                    In::Audio(p) => {
                        self.waiting.push_back(p);
                        if self.waiting.len() > MOST_WAITING {
                            self.waiting.pop_front();
                        }
                    }
                    In::End => {
                        self.hang_up();
                        return Ok(());
                    }
                    In::Exited => return Err(Said::Dropped("codex ended".into())),
                    In::Server(v) => self.server(&v, say)?,
                }
            }
            if self.open.is_none() && self.made.elapsed() > PATIENCE {
                return Err(Said::Dropped("the call didn't get through".into()));
            }
            self.speak()?;
            let until = self.poll(say)?;
            let wait = until.saturating_duration_since(Instant::now()).clamp(Duration::from_micros(200), Duration::from_millis(5));
            let _ = self.socket.set_read_timeout(Some(wait));
            let now = Instant::now();
            let input = match self.socket.recv_from(&mut buf) {
                Ok((n, source)) => match buf[..n].try_into() {
                    Ok(contents) => Input::Receive(now, Receive { proto: Protocol::Udp, source, destination: self.addr, contents }),
                    Err(_) => continue,
                },
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionRefused) => Input::Timeout(now),
                Err(e) => return Err(Said::Dropped(format!("network: {e}"))),
            };
            self.rtc.handle_input(input).map_err(|e| Said::Dropped(e.to_string()))?;
        }
    }

    /// Something from Codex.
    fn server(&mut self, v: &Value, say: &dyn Fn(Said)) -> Result<(), Said> {
        let p = &v["params"];
        let text = |k: &str| p[k].as_str().unwrap_or_default().to_string();
        let user = p["role"] == "user";
        let bad = |why: String| if self.open.is_some() { Said::Dropped(why) } else { Said::Gone(why) };
        match v["method"].as_str().unwrap_or_default() {
            "thread/realtime/sdp" => {
                if let Some(offer) = self.offer.take() {
                    let answer = SdpAnswer::from_sdp_string(&text("sdp")).map_err(|e| Said::Gone(e.to_string()))?;
                    self.rtc.sdp_api().accept_answer(offer, answer).map_err(|e| Said::Gone(e.to_string()))?;
                }
            }
            "thread/realtime/transcript/delta" if user => say(Said::Heard(text("delta"))),
            "thread/realtime/transcript/done" if user => say(Said::Done(text("text"))),
            "thread/realtime/error" => return Err(bad(reason(&text("message")))),
            "thread/realtime/closed" => return Err(bad("the call was ended".into())),
            "turn/started" => {
                let stop = json!({ "threadId": self.codex.thread, "turnId": p["turn"]["id"] });
                self.codex.request("turn/interrupt", stop);
            }
            _ => {
                if let Some(e) = v["error"]["message"].as_str().filter(|_| self.offer.is_some()) {
                    return Err(bad(reason(e)));
                }
            }
        }
        Ok(())
    }

    /// Send what there is to say, 20 ms at a time, and silence in between: the other end tells
    /// from it that the user is done.
    fn speak(&mut self) -> Result<(), Said> {
        let Some(open) = self.open else { return Ok(()) };
        let now = Instant::now();
        // Audio sent so far, against the time there was for it: behind, or ahead after catching up.
        let due = now >= open + PACKET * u32::try_from(self.sent).unwrap_or(u32::MAX);
        let catching_up = self.waiting.len() > 2 && now.duration_since(self.sent_at) >= CATCH_UP;
        let in_step = now.duration_since(self.sent_at) >= PACKET;
        let packet = match self.waiting.front() {
            Some(_) if due || catching_up || in_step => self.waiting.pop_front().unwrap_or_default(),
            None if due => SILENCE.to_vec(),
            _ => return Ok(()),
        };
        let dropped = |e: &dyn std::fmt::Display| Said::Dropped(e.to_string());
        let writer = self.rtc.writer(self.mic).ok_or_else(|| dropped(&"no line"))?;
        let pt = writer.payload_params().next().map(|p| p.pt()).ok_or_else(|| dropped(&"no Opus"))?;
        writer.write(pt, now, MediaTime::new(960 * self.sent, Frequency::FORTY_EIGHT_KHZ), packet).map_err(|e| dropped(&e))?;
        (self.sent, self.sent_at) = (self.sent + 1, now);
        Ok(())
    }

    /// Send what the call has to send. Returns when it wants to be looked at again.
    fn poll(&mut self, say: &dyn Fn(Said)) -> Result<Instant, Said> {
        loop {
            match self.rtc.poll_output().map_err(|e| Said::Dropped(e.to_string()))? {
                Output::Timeout(at) => return Ok(at),
                // A packet that can't be sent is a packet lost.
                Output::Transmit(t) => drop(self.socket.send_to(&t.contents, t.destination)),
                Output::Event(Event::Connected) => {
                    if self.open.is_none() {
                        (self.open, self.sent_at) = (Some(Instant::now()), Instant::now());
                        say(Said::Answered);
                    }
                }
                Output::Event(Event::ChannelOpen(id, _)) => self.events = Some(id),
                Output::Event(Event::IceConnectionStateChange(IceConnectionState::Disconnected)) => return Err(Said::Dropped("the connection was lost".into())),
                Output::Event(_) => {}
            }
        }
    }

    /// Tell the other end it's over, rather than let it find out.
    fn hang_up(&mut self) {
        if let Some(mut c) = self.events.and_then(|id| self.rtc.channel(id)) {
            let _ = c.write(false, br#"{"type":"session.close"}"#);
        }
        let end = Instant::now() + Duration::from_millis(50);
        while Instant::now() < end && self.poll(&|_| {}).is_ok() {
            if self.rtc.handle_input(Input::Timeout(Instant::now())).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Codex's error, short enough for the log and without ids or addresses.
fn reason(message: &str) -> String {
    let status = message.split("unexpected status ").nth(1).and_then(|m| m.split_whitespace().next());
    match status {
        // What an account without voice gets (seen with a free plan).
        Some(s @ ("403" | "404")) => format!("live voice isn't on this ChatGPT plan ({s})"),
        Some("429") => "the plan's limit is reached (429)".into(),
        Some(s) => format!("OpenAI answered {s}"),
        None => message.split(", url:").next().unwrap_or_default().chars().take(160).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_short_and_say_what_to_do_about() {
        let seen = r#"unexpected status 404 Not Found: {"detail":"Not Found"}, url: https://chatgpt.com/backend-api/codex/realtime/calls?intent=quicksilver&architecture=avas, cf-ray: a6d1, request id: fdf1"#;
        assert_eq!(reason(seen), "live voice isn't on this ChatGPT plan (404)");
        assert_eq!(reason("unexpected status 500 Oops, url: https://x"), "OpenAI answered 500");
        assert_eq!(reason("realtime conversation requires API key auth"), "realtime conversation requires API key auth");
    }
}
