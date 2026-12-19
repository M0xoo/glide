//! End to end through the real helper: synthesize speech with `say`, stream it through Apple's
//! recognizer in real time, and check the words and the order of events. Skips (passes) where
//! there's no helper or no `say` (not macOS, no Swift toolchain).

use glide_voice::apple::AppleSpeech;
use glide_voice::VoiceEvent;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

fn helper() -> Option<PathBuf> {
    // Test binaries run from somewhere under target/<profile>/ (deps/ or build/…); the helper
    // sits in target/<profile>.
    let exe = std::env::current_exe().ok()?;
    let profile = exe.ancestors().find(|p| p.file_name().is_some_and(|n| n == "deps" || n == "build"))?.parent()?;
    let p = profile.join("glide-voice");
    p.exists().then_some(p)
}

#[test]
fn transcribes_streamed_speech() {
    let Some(helper) = helper() else { return eprintln!("skipped: no glide-voice helper") };
    let dir = std::env::temp_dir().join(format!("glide-voice-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let audio = dir.join("speech.aiff");
    let said = Command::new("say").args(["-o"]).arg(&audio).arg("Open Safari and search for the weather.").status();
    if !said.is_ok_and(|s| s.success()) {
        return eprintln!("skipped: no `say`");
    }

    let (_voice, events) = AppleSpeech::spawn_at(helper, &["--file", audio.to_str().unwrap()]).expect("spawn helper");
    let started = Instant::now();
    let (mut first_partial, mut finals, mut ended) = (None, String::new(), None);
    while let Ok(ev) = events.recv_timeout(Duration::from_secs(30)) {
        match ev {
            VoiceEvent::Partial { .. } if first_partial.is_none() => first_partial = Some(started.elapsed()),
            VoiceEvent::Final { text: t, .. } => finals.push_str(&t),
            VoiceEvent::Ended { finalize_ms, .. } => ended = Some(finalize_ms),
            VoiceEvent::Error { message, .. } => panic!("recognizer error: {message}"),
            VoiceEvent::Exited => break,
            _ => {}
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    eprintln!("first partial after {first_partial:?}, finalize {ended:?} ms, text {finals:?}");
    assert!(first_partial.is_some(), "volatile results stream in while speaking");
    let lower = finals.to_lowercase();
    assert!(lower.contains("safari") && lower.contains("weather"), "heard {finals:?}");
    assert!(ended.is_some_and(|ms| ms < 1500), "finalizing after the last word is quick: {ended:?}");
}

/// Seconds of audio in `path`, from `afinfo`.
fn duration(path: &std::path::Path) -> Option<f64> {
    let out = Command::new("afinfo").arg(path).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("estimated duration"))?;
    line.split(':').nth(1)?.split_whitespace().next()?.parse().ok()
}

/// Hands-free: one stream, cut at a pause with `next`. The two turns come out as two
/// utterances, and the second has its first word: the mic never closed, nothing was clipped.
#[test]
fn next_splits_turns_without_losing_words() {
    let Some(helper) = helper() else { return eprintln!("skipped: no glide-voice helper") };
    let dir = std::env::temp_dir().join(format!("glide-voice-next-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (first, both) = (dir.join("first.aiff"), dir.join("both.aiff"));
    let say = |out: &PathBuf, text: &str| Command::new("say").arg("-o").arg(out).arg(text).status().is_ok_and(|s| s.success());
    if !say(&first, "Open Safari.") || !say(&both, "Open Safari. [[slnc 1400]] Then search for the weather in Porto.") {
        return eprintln!("skipped: no `say`");
    }
    let Some(cut) = duration(&first).map(|d| d + 0.6) else { return eprintln!("skipped: no afinfo") };

    let cut_arg = format!("{cut:.2}");
    let (_voice, events) = AppleSpeech::spawn_at(helper, &["--file", both.to_str().unwrap(), "--cut-at", &cut_arg]).expect("spawn helper");
    let mut turns: Vec<(u64, String, bool)> = Vec::new(); // (utterance, settled words, ended)
    let turn = |turns: &mut Vec<(u64, String, bool)>, u: u64| -> usize {
        turns.iter().position(|t| t.0 == u).unwrap_or_else(|| {
            turns.push((u, String::new(), false));
            turns.len() - 1
        })
    };
    while let Ok(ev) = events.recv_timeout(Duration::from_secs(30)) {
        match ev {
            VoiceEvent::Final { u, text, .. } => {
                let i = turn(&mut turns, u);
                turns[i].1.push_str(&text);
            }
            VoiceEvent::Ended { u, .. } => {
                let i = turn(&mut turns, u);
                turns[i].2 = true;
            }
            VoiceEvent::Error { message, .. } => panic!("recognizer error: {message}"),
            VoiceEvent::Exited => break,
            _ => {}
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    eprintln!("cut at {cut_arg}s: {turns:?}");
    assert_eq!(turns.len(), 2, "two turns: {turns:?}");
    let (a, b) = (turns[0].1.to_lowercase(), turns[1].1.to_lowercase());
    assert!(a.contains("safari") && !a.contains("weather"), "first turn: {a:?}");
    assert!(b.contains("then") && b.contains("weather") && b.contains("porto"), "second turn, from its first word: {b:?}");
    assert!(turns.iter().all(|t| t.2), "both turns ended: {turns:?}");
}
