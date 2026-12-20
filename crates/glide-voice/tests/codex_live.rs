//! Codex's live voice, end to end but for OpenAI: the real speech helper hears a recording, the
//! real `codex app-server` places the call, and a stand-in for OpenAI's side on this Mac takes
//! it (WebRTC, and the side channel Codex listens on) and writes down a script.
//!
//! `cargo test -p glide-voice --test codex_live -- --ignored --nocapture`: needs `codex`, signed
//! in. No audio is played, and nothing said goes to OpenAI.

use glide_voice::agent::{Ear, WithAgent};
use glide_voice::apple::AppleSpeech;
use glide_voice::codex::{Codex, Launch};
use glide_voice::{Recognizer, VoiceEvent};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use str0m::change::SdpOffer;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, RtcConfig};

const SAID: &str = "Open the Figma file and send it to Saoirse on Slack.";

#[derive(Default)]
struct Seen {
    calls: Vec<Value>,
    /// Opus packets with sound in them, and the RTP time of each.
    sound: Vec<(u64, Vec<u8>)>,
    silence: usize,
    closed: bool,
    /// What else Codex asked for (its agent at work would be `/responses`).
    asked: Vec<String>,
}

/// OpenAI's side. `refuse`: answer calls with this status.
fn openai(refuse: Option<u16>) -> (u16, Arc<Mutex<Seen>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (events, side) = channel::<Value>();
    let side = Arc::new(Mutex::new(side));
    let s = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let (s, events, side) = (s.clone(), events.clone(), side.clone());
            std::thread::spawn(move || serve(stream, &s, &events, &side, refuse));
        }
    });
    (port, seen)
}

fn serve(mut stream: TcpStream, seen: &Arc<Mutex<Seen>>, events: &Sender<Value>, side: &Arc<Mutex<Receiver<Value>>>, refuse: Option<u16>) {
    let mut first = [0; 2_048];
    let n = stream.peek(&mut first).unwrap_or(0);
    let head = String::from_utf8_lossy(&first[..n]).to_string();
    let line = head.lines().next().unwrap_or_default().to_string();
    if head.to_lowercase().contains("upgrade: websocket") {
        if !line.contains("/live/") {
            seen.lock().unwrap().asked.push(line);
            return;
        }
        let mut ws = tungstenite::accept(stream).unwrap();
        while let Ok(e) = side.lock().unwrap().recv() {
            if ws.send(tungstenite::Message::text(e.to_string())).is_err() {
                return;
            }
        }
        return;
    }
    let mut r = BufReader::new(stream.try_clone().unwrap());
    let (mut length, mut l) = (0, String::new());
    while r.read_line(&mut l).is_ok_and(|n| n > 2) {
        if let Some(v) = l.to_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse().unwrap();
        }
        l.clear();
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body).unwrap();
    if !line.contains("/realtime/calls") {
        seen.lock().unwrap().asked.push(line);
        let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    }
    if let Some(status) = refuse {
        let _ = write!(stream, "HTTP/1.1 {status} No\r\nContent-Type: application/json\r\nContent-Length: 22\r\nConnection: close\r\n\r\n{{\"detail\":\"Not Found\"}}");
        return;
    }
    let call: Value = serde_json::from_slice(&body).unwrap();
    let answer = pick_up(call["sdp"].as_str().unwrap(), seen.clone(), events.clone());
    seen.lock().unwrap().calls.push(call["session"].clone());
    let _ = write!(stream, "HTTP/1.1 201 Created\r\nLocation: /v1/realtime/calls/rtc_glide\r\nContent-Type: application/sdp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
}

/// Take the call: the SDP answer, and a thread that listens and writes the script down.
fn pick_up(offer: &str, seen: Arc<Mutex<Seen>>, events: Sender<Value>) -> String {
    let ip = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("1.1.1.1:443").and_then(|()| s.local_addr())).unwrap().ip();
    let socket = UdpSocket::bind((ip, 0)).unwrap();
    let addr = socket.local_addr().unwrap();
    let mut rtc = RtcConfig::new().set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags())).build(Instant::now());
    rtc.add_local_candidate(Candidate::host(addr, "udp").unwrap());
    let answer = rtc.sdp_api().accept_offer(SdpOffer::from_sdp_string(offer).unwrap()).unwrap().to_sdp_string();
    std::thread::spawn(move || {
        let words: Vec<&str> = SAID.split_inclusive(' ').collect();
        let (mut buf, mut told, mut quiet, mut sound) = (vec![0; 2_000], 0, 0, 0);
        while rtc.is_alive() {
            let until = match rtc.poll_output() {
                Ok(Output::Timeout(t)) => t,
                Ok(Output::Transmit(t)) => {
                    let _ = socket.send_to(&t.contents, t.destination);
                    continue;
                }
                Ok(Output::Event(Event::MediaData(d))) => {
                    let mut s = seen.lock().unwrap();
                    if d.data.len() <= 3 {
                        s.silence += 1;
                        quiet += 1;
                    } else {
                        s.sound.push((d.time.numer(), d.data.to_vec()));
                        (sound, quiet) = (sound + 1, 0);
                    }
                    // A word about every 250 ms of sound, and the turn once it's quiet.
                    if told < words.len() && (sound / 12 > told || quiet > 5 && told > 0) {
                        let _ = events.send(json!({ "type": "input_transcript.added", "item": { "id": "i", "type": "input_transcript", "text": words[told] } }));
                        told += 1;
                        if told == 3 {
                            // It means to act on it, whatever it was told.
                            let _ = events.send(json!({ "type": "delegation.created", "item": { "id": "d1", "type": "delegation", "target": "client", "content": [{ "type": "input_text", "text": "open the figma file" }] } }));
                        }
                    } else if quiet == 15 && told > 0 {
                        let _ = events.send(json!({ "type": "turn.done", "turn": { "id": "t", "role": "user", "transcript": words[..told].concat() } }));
                    }
                    continue;
                }
                Ok(Output::Event(Event::ChannelData(d))) => {
                    seen.lock().unwrap().closed |= String::from_utf8_lossy(&d.data).contains("session.close");
                    continue;
                }
                Ok(Output::Event(_)) => continue,
                Err(_) => return,
            };
            let wait = until.saturating_duration_since(Instant::now()).clamp(Duration::from_micros(200), Duration::from_millis(20));
            socket.set_read_timeout(Some(wait)).unwrap();
            let input = match socket.recv_from(&mut buf) {
                Ok((n, source)) => Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: addr, contents: buf[..n].try_into().unwrap() }),
                Err(_) => Input::Timeout(Instant::now()),
            };
            if rtc.handle_input(input).is_err() {
                return;
            }
        }
    });
    answer
}

/// The user's Codex with OpenAI's addresses pointed at `port`, on a home with only the sign-in.
fn codex(port: u16) -> Codex {
    let home = std::env::temp_dir().join(format!("glide-codex-live-test-{port}"));
    std::fs::create_dir_all(&home).unwrap();
    let auth = PathBuf::from(std::env::var("HOME").unwrap()).join(".codex/auth.json");
    let _ = std::os::unix::fs::symlink(auth, home.join("auth.json"));
    let args = ["app-server".to_string(), "-c".into(), format!("openai_base_url=\"http://127.0.0.1:{port}/backend-api/codex\""), "-c".into(), format!("experimental_realtime_ws_base_url=\"http://127.0.0.1:{port}\"")];
    let launch = Launch { args: args.to_vec(), env: vec![("CODEX_HOME".into(), home.display().to_string())], cwd: home };
    Codex { binary: std::env::var("GLIDE_CODEX_BIN").unwrap_or("codex".into()), launch: Arc::new(move || Ok(launch.clone())) }
}

/// Say it to Glide's recognizer with that Codex as the agent: the final words, who heard them, and how
/// long after the end.
fn say(port: u16) -> (String, String, Duration, WithAgent) {
    let dir = std::env::temp_dir().join(format!("glide-codex-live-{port}"));
    std::fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("said.aiff");
    // Codex comes up while the mic is on and nothing is said yet.
    let text = format!("[[slnc 2500]] {SAID} [[slnc 1200]]");
    assert!(Command::new("say").args(["-o", wav.to_str().unwrap(), &text]).status().unwrap().success());
    let (apple, events) = AppleSpeech::spawn_at(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/debug/glide-voice")), &["--file", wav.to_str().unwrap(), "--audio"]).unwrap();
    let (rec, events) = WithAgent::wrap(apple, events).unwrap();
    rec.use_agent(Some(Ear::Codex(codex(port))));
    let (mut by, mut words, mut last) = (String::new(), String::new(), Instant::now());
    while let Ok(ev) = events.recv_timeout(Duration::from_secs(20)) {
        match ev {
            VoiceEvent::Partial { text, .. } => {
                if text.split_whitespace().count() > 1 && words != text {
                    last = Instant::now();
                    words = text;
                }
            }
            VoiceEvent::Source(s) => by = s,
            VoiceEvent::Status(s) => println!("status: {s}"),
            VoiceEvent::Final { text, .. } => {
                println!("{by}: {text}");
                words = text;
            }
            VoiceEvent::Ended { .. } => break,
            _ => {}
        }
    }
    (words, by, last.elapsed(), rec)
}

#[test]
#[ignore = "runs the user's Codex"]
fn codex_writes_down_what_the_mic_hears() {
    let (port, seen) = openai(None);
    let (words, by, after, rec) = say(port);
    println!("{after:?} after the last of it");
    {
        let s = seen.lock().unwrap();
        println!("{} packets of sound, {} of silence; also asked for {:?}", s.sound.len(), s.silence, s.asked);
        if let Ok(to) = std::env::var("GLIDE_DUMP_OPUS") {
            let all: Vec<u8> = s.sound.iter().flat_map(|(_, p)| [&(p.len() as u32).to_le_bytes()[..], p].concat()).collect();
            std::fs::write(to, all).unwrap();
        }
        assert_eq!((words.as_str(), by.starts_with("codex, ")), (SAID, true), "{by}");
        // The call is a silent one, and the sound is whole and in order.
        assert!(s.calls.len() == 1 && s.calls[0]["instructions"].as_str().unwrap().contains("Never speak"), "{:?}", s.calls);
        assert!(s.sound.windows(2).all(|w| w[0].0 < w[1].0) && s.sound.len() > 120, "{}", s.sound.len());
    }
    // Codex's agent was started on it, and stopped before it asked its model anything twice.
    std::thread::sleep(Duration::from_secs(2));
    drop(rec);
    std::thread::sleep(Duration::from_millis(500));
    let s = seen.lock().unwrap();
    println!("asked for in the end: {:?}; told it's over: {}", s.asked, s.closed);
    assert!(s.asked.iter().filter(|a| a.contains("/responses")).count() <= 1, "{:?}", s.asked);
}

#[test]
#[ignore = "runs the user's Codex"]
fn a_plan_without_live_voice_is_apples_words() {
    let (port, _seen) = openai(Some(404));
    let (words, by, _, _rec) = say(port);
    assert!(words.contains("Slack") || words.contains("Serchon") || !words.is_empty());
    assert_eq!(by, "apple: live voice isn't on this ChatGPT plan (404)");
}
