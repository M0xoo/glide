//! Audio the tests play or inject, made on the fly with `say` and `ffmpeg` and cached in
//! `target/e2e/fixtures`.

use std::path::PathBuf;
use std::process::Command;

use crate::{out_dir, run};

/// What a video on the Mac says (played from the speakers: Glide must not hear it).
pub const MEDIA_SPEECH: &str = "Welcome back to the channel. Today we are reviewing the new camera, and honestly the battery life surprised everyone on the team.";
/// What the person says into the mic (injected: Glide must hear it).
pub const USER_REQUEST: &str = "Open TextEdit and write a note about the meeting.";

fn dir() -> PathBuf {
    let d = out_dir().join("fixtures");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `text` spoken by `voice`, as AIFF.
pub fn speech(name: &str, voice: &str, text: &str) -> PathBuf {
    // Named by what's said too: a clip whose words changed is made again, not reused.
    let path = dir().join(format!("{name}-{:08x}.aiff", said_hash(voice, text)));
    if !path.exists() {
        run("say", &["-v", voice, "-o", path.to_str().unwrap(), text]);
    }
    path
}

/// A short, stable hash (FNV-1a) of a voice and its words, for clip names.
fn said_hash(voice: &str, text: &str) -> u32 {
    voice.bytes().chain([0]).chain(text.bytes()).fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// A video's soundtrack: someone talking.
pub fn media_speech() -> PathBuf {
    speech("media-speech", "Samantha", MEDIA_SPEECH)
}

/// The person's request, in a different voice from the media.
pub fn user_request() -> PathBuf {
    speech("user-request", "Daniel", USER_REQUEST)
}

/// Music (chords with a pulse, and noise) with the media voice on top, 10 s.
pub fn music_with_speech() -> PathBuf {
    let path = dir().join("music-speech.wav");
    if !path.exists() {
        let voice = media_speech();
        let status = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", "sine=f=220:d=10", "-f", "lavfi", "-i", "sine=f=277:d=10"])
            .args(["-f", "lavfi", "-i", "sine=f=330:d=10", "-f", "lavfi", "-i", "anoisesrc=d=10:c=pink:a=0.05"])
            .arg("-i")
            .arg(&voice)
            .args([
                "-filter_complex",
                "[0][1][2]amix=3,volume=0.6,tremolo=f=2:d=0.7[m];[3]highpass=f=3000[h];[m][h][4]amix=3:normalize=0,volume=1.2",
                "-ac",
                "2",
                "-ar",
                "44100",
            ])
            .arg(&path)
            .status()
            .expect("ffmpeg (brew install ffmpeg)");
        assert!(status.success(), "ffmpeg failed");
    }
    path
}

/// How long a recording is, in ms.
pub fn duration_ms(path: &std::path::Path) -> u64 {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .expect("ffprobe (brew install ffmpeg)");
    let secs: f64 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("a duration");
    (secs * 1000.0) as u64
}

/// A request said in two parts with a pause between ("Open Safari", 0.8 s, "and search
/// for the weather in Lisbon."), as people do mid-thought. Returns the clip and when the second
/// part ends, in ms into it.
pub fn paused_request(pause_ms: u64) -> (PathBuf, u64) {
    two_parts("paused-request", ("pause-a", "Open Safari"), ("pause-b", "and search for the weather in Lisbon."), pause_ms, 0)
}

/// A thought trailing off and taken up again: "Open Safari and look up the", `pause_ms` of
/// quiet, "weather in Lisbon." Returns the clip and when the second part ends, in ms into it.
pub fn trailing_request(pause_ms: u64) -> (PathBuf, u64) {
    two_parts("trailing-request", ("trail-a", "Open Safari and look up the"), ("trail-b", "weather in Lisbon."), pause_ms, 0)
}

/// A request whose end is said softly, as people's voices drop at the end of a sentence:
/// "Remove the content and write", 300 ms, "this is a new note." 16 dB down (measured at a
/// MacBook: the user's last words peaked at a fifth to a third of their first). Returns the
/// clip and when it ends, in ms into it.
pub fn soft_ending_request() -> (PathBuf, u64) {
    two_parts("soft-ending", ("soft-a", "Remove the content and write"), ("soft-b", "this is a new note."), 300, 16)
}

/// `softer_db`: how much more quietly the second part is said.
fn two_parts(name: &str, a: (&str, &str), b: (&str, &str), pause_ms: u64, softer_db: u32) -> (PathBuf, u64) {
    let first = speech(a.0, "Samantha", a.1);
    let second = speech(b.0, "Samantha", b.1);
    let path = dir().join(format!("{name}-{pause_ms}-{softer_db}-{:08x}.wav", said_hash(a.1, b.1)));
    if !path.exists() {
        let graph = format!("[0]volume=-10dB[a];[1]volume=-{}dB,adelay={}[b];[a][b]amix=inputs=2:normalize=0:duration=longest,apad=pad_dur=1.5", 10 + softer_db, duration_ms(&first) + pause_ms);
        let status = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(&first)
            .arg("-i")
            .arg(&second)
            .args(["-filter_complex", &graph, "-ac", "1", "-ar", "48000"])
            .arg(&path)
            .status()
            .expect("ffmpeg (brew install ffmpeg)");
        assert!(status.success(), "ffmpeg failed");
    }
    let end = duration_ms(&first) + pause_ms + duration_ms(&second);
    (path, end)
}
