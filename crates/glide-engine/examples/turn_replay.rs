//! Would Smart Turn have cut the user off? Replays the model on the user's own recorded speech
//! and Glide's trace of the same session, and prints what an acoustic end-of-turn check would
//! have changed (docs/full-duplex.md, step 1).
//!
//! `cargo run -p glide-engine --example turn_replay -- <trace.jsonl> <audio dir> [helper]`
//! (audio from `GLIDE_VOICE_RECORD`, the helper defaults to the installed Glide's; the model from
//! `GLIDE_TURN_MODEL`).
//!
//! Every pause in the user's speech (quiet for at least `PROBE_MS`) is one of:
//! - **end**: Glide sent the turn before the user spoke again: waiting less there saves time;
//! - **mid**: the user went on with the same turn: ending it there would have cut them off.
//!
//! The model hears the turn up to `PROBE_MS` into the pause. The policy tried: when the words
//! don't trail off (`pause_kind` is a sentence or open) and the model says finished (≥ θ), end
//! the turn after `short` ms of quiet instead of the learned wait.

use glide_core::pacing::PauseKind;
use glide_core::{pause_kind, Pause};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

/// Quiet under this (RMS) is a pause: Glide's own "loud" level.
const LOUD: f32 = 0.006;
/// A pause is probed this far in.
const PROBE_MS: u64 = 200;
/// Shorter bursts of sound are a click, not speech.
const MIN_SPEECH_MS: u64 = 80;
/// A turn sent longer than this after a pause didn't end at it.
const MAX_END_GAP_MS: u64 = 4_000;
const FRAME_MS: u64 = 10;
/// The shortened waits tried (ms of quiet before the turn ends).
const SHORTS: [u64; 3] = [300, 400, 600];

struct Audio {
    path: String,
    start_ms: u64,
    rms: Vec<f32>,
}

#[derive(Debug)]
struct Probe {
    file: usize,
    at_ms: u64,
    pause_ms: u64,
    /// The words Glide had at each of `SHORTS` into the pause, and how they sounded.
    text: [String; 3],
    kind: [Pause; 3],
    end: bool,
    waited_ms: u64,
    p: f32,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (trace, dir) = (&args[1], &args[2]);
    let helper = args.get(3).cloned().unwrap_or("/Applications/Glide.app/Contents/MacOS/glide-voice".into());
    let events = read_trace(trace);
    let audio = read_audio(dir);
    let sends: Vec<(u64, u64, String)> = events.iter().filter(|e| e.kind == "heard").map(|e| (e.t, e.quiet_ms, e.text.clone())).collect();

    let mut probes = vec![];
    for (fi, a) in audio.iter().enumerate() {
        for (start, end, next) in pauses(&a.rms) {
            let at = a.start_ms + start;
            let Some(&(sent, quiet, _)) = sends.iter().find(|s| s.0 >= at) else { continue };
            let resumed = next.map(|n| a.start_ms + n);
            let end_here = resumed.is_none_or(|r| r >= sent);
            if end_here && sent - at > MAX_END_GAP_MS {
                continue; // nothing was sent for it: noise, or words Glide didn't take
            }
            let text = SHORTS.map(|short| text_at(&events, at + short));
            if text.iter().all(|t| t.trim().is_empty()) {
                continue;
            }
            probes.push(Probe {
                file: fi,
                at_ms: at,
                pause_ms: (end - start).max(PROBE_MS),
                kind: [0, 1, 2].map(|i| pause_kind(&text[i], false)),
                text,
                end: end_here,
                waited_ms: if end_here { quiet } else { 0 },
                p: -1.0,
            });
        }
    }
    score(&helper, &audio, &sends, &mut probes);
    report(&probes);
}

/// (pause start, pause end, next speech start) in ms from the file's start.
fn pauses(rms: &[f32]) -> Vec<(u64, u64, Option<u64>)> {
    // Speech runs, short clicks dropped.
    let mut runs: Vec<(usize, usize)> = vec![];
    let mut i = 0;
    while i < rms.len() {
        if rms[i] >= LOUD {
            let s = i;
            while i < rms.len() && rms[i] >= LOUD {
                i += 1;
            }
            // Gaps under 150 ms are within a word.
            if let Some(last) = runs.last_mut() {
                if (s - last.1) as u64 * FRAME_MS < 150 {
                    last.1 = i;
                    continue;
                }
            }
            runs.push((s, i));
        } else {
            i += 1;
        }
    }
    runs.retain(|r| (r.1 - r.0) as u64 * FRAME_MS >= MIN_SPEECH_MS);
    let mut out = vec![];
    for (k, r) in runs.iter().enumerate() {
        let next = runs.get(k + 1).map(|n| n.0);
        let end = next.unwrap_or(rms.len());
        if ((end - r.1) as u64 * FRAME_MS) >= PROBE_MS {
            out.push((r.1 as u64 * FRAME_MS, end as u64 * FRAME_MS, next.map(|n| n as u64 * FRAME_MS)));
        }
    }
    out
}

/// What Glide had heard of the turn by `t`: finals since the last send, then the live partial.
fn text_at(events: &[Event], t: u64) -> String {
    let mut finals = String::new();
    let mut partial = String::new();
    for e in events.iter().take_while(|e| e.t <= t) {
        match e.kind.as_str() {
            "heard" => {
                finals.clear();
                partial.clear();
            }
            "final" => {
                finals.push_str(e.text.split(" | ").next().unwrap_or(""));
                partial.clear();
            }
            "partial" => partial = e.text.clone(),
            _ => {}
        }
    }
    format!("{finals}{partial}").trim().to_string()
}

fn score(helper: &str, audio: &[Audio], sends: &[(u64, u64, String)], probes: &mut [Probe]) {
    let mut child = Command::new(helper).arg("--turn-replay").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("helper");
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    for p in probes.iter_mut() {
        let a = &audio[p.file];
        // The turn's audio: from the last send before it (or the file's start).
        let from = sends.iter().rev().find(|s| s.0 < p.at_ms).map_or(a.start_ms, |s| s.0.max(a.start_ms));
        let to = p.at_ms + PROBE_MS;
        writeln!(stdin, "{}\t{:.3}\t{:.3}", a.path, (from - a.start_ms) as f64 / 1000.0, (to - a.start_ms) as f64 / 1000.0).unwrap();
        stdin.flush().unwrap();
        p.p = lines.next().and_then(|l| l.ok()).and_then(|l| l.trim().parse().ok()).unwrap_or(-1.0);
    }
    drop(stdin);
    let _ = child.wait();
}

/// Words that don't trail off by then (the `i`th of `SHORTS`): where the model is asked.
fn consulted(p: &Probe, i: usize) -> bool {
    !p.text[i].trim().is_empty() && matches!(p.kind[i], Pause::Learned(PauseKind::Sentence | PauseKind::Open))
}

fn report(probes: &[Probe]) {
    let ends: Vec<&Probe> = probes.iter().filter(|p| p.end).collect();
    let mids: Vec<&Probe> = probes.iter().filter(|p| !p.end).collect();
    println!("pauses: {} ends ({} the model would be asked about), {} mid-turn ({} asked)", ends.len(), ends.iter().filter(|p| consulted(p, 1)).count(), mids.len(), mids.iter().filter(|p| consulted(p, 1)).count());
    println!();
    println!("  θ     short  ends sped up  saved (total, median)   cut-offs");
    for theta in [0.5, 0.7, 0.8, 0.9, 0.95] {
        for (i, short) in SHORTS.into_iter().enumerate() {
            let fired = |p: &&&Probe| consulted(p, i) && f64::from(p.p) >= theta && p.pause_ms >= short;
            let sped: Vec<u64> = ends.iter().filter(fired).filter(|p| p.waited_ms > short).map(|p| p.waited_ms - short).collect();
            let cut = mids.iter().filter(fired).count();
            let mut s = sped.clone();
            s.sort();
            println!("  {theta:<5} {short:>5}  {:>4}/{:<4}     {:>7} ms, {:>5} ms    {cut}", sped.len(), ends.len(), sped.iter().sum::<u64>(), s.get(s.len() / 2).copied().unwrap_or(0));
        }
    }
    println!();
    println!("each pause (E = Glide sent the turn there, M = the user went on), model p, kind, words so far:");
    for p in probes {
        println!(
            "  {} p={:.2} {:>5}ms quiet  waited {:>5}  {:<10} {}",
            if p.end { "E" } else { "M" },
            p.p,
            p.pause_ms,
            p.waited_ms,
            match p.kind[1] {
                Pause::Command => "command",
                Pause::Arrow => "arrow",
                Pause::Learned(PauseKind::Sentence) => "sentence",
                Pause::Learned(PauseKind::Open) => "open",
                Pause::Learned(PauseKind::Trailing) => "trailing",
            },
            p.text[1].chars().take(70).collect::<String>()
        );
    }
}

struct Event {
    t: u64,
    kind: String,
    text: String,
    quiet_ms: u64,
}

fn read_trace(path: &str) -> Vec<Event> {
    let text = std::fs::read_to_string(path).expect("trace");
    let mut out: Vec<Event> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| {
            let kind = v.get("event").or_else(|| v.get("kind"))?.as_str()?.to_string();
            Some(Event {
                t: v.get("t")?.as_u64()?,
                text: v.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string(),
                quiet_ms: v.get("quiet_ms").and_then(|q| q.as_u64()).unwrap_or(0),
                kind,
            })
        })
        .collect();
    out.sort_by_key(|e| e.t);
    out
}

/// `mic-<ms>.caf` files: 16-bit PCM, 16 kHz mono, as the helper writes them; RMS per 10 ms.
fn read_audio(dir: &str) -> Vec<Audio> {
    let mut out = vec![];
    for entry in std::fs::read_dir(dir).expect("audio dir").flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(ms) = name.strip_prefix("mic-").and_then(|n| n.strip_suffix(".caf")).and_then(|n| n.parse().ok()) else { continue };
        let bytes = std::fs::read(entry.path()).expect("read");
        let Some(samples) = caf_samples(&bytes) else { continue };
        let per = (16 * FRAME_MS) as usize;
        let rms = samples.chunks(per).map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt()).collect();
        out.push(Audio { path: entry.path().to_string_lossy().to_string(), start_ms: ms, rms });
    }
    out.sort_by_key(|a| a.start_ms);
    out
}

fn caf_samples(b: &[u8]) -> Option<Vec<f32>> {
    if b.get(0..4)? != b"caff" {
        return None;
    }
    let mut i = 8;
    let mut little = false;
    while i + 12 <= b.len() {
        let kind = &b[i..i + 4];
        let size = i64::from_be_bytes(b[i + 4..i + 12].try_into().ok()?);
        let body = i + 12;
        if kind == b"desc" {
            let flags = u32::from_be_bytes(b[body + 12..body + 16].try_into().ok()?);
            little = flags & 2 != 0;
        }
        if kind == b"data" {
            let end = if size < 0 { b.len() } else { (body + size as usize).min(b.len()) };
            let pcm = &b[body + 4..end];
            return Some(
                pcm.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| if little { i16::from_le_bytes([c[0], c[1]]) } else { i16::from_be_bytes([c[0], c[1]]) } as f32 / 32768.0)
                    .collect(),
            );
        }
        i = body + size.max(0) as usize;
    }
    None
}
