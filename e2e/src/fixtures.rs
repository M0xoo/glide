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

/// What a TV across the room says, in two voices, for the room cases.
pub const TV_SPEECH: [&str; 2] = [
    "Coming up after the break, the latest from the markets and a look at tomorrow's forecast.",
    "And that's why the council decided to postpone the vote until next month.",
];
/// The person's request in the room cases.
pub const ROOM_REQUEST: &str = "Open Safari and search for the weather in Lisbon.";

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

/// The person at the Mac and a TV across the room, as the mic hears them: the person at a
/// normal speaking level, the TV 10 dB down with the echo of a room (as measured, its peaks up
/// to a third of the person's). `tv_at_ms`/`user_at_ms`: when each starts. Ends with 1.5 s of
/// quiet.
pub fn room_mix(name: &str, tv: usize, tv_at_ms: u64, user_at_ms: u64) -> PathBuf {
    let path = dir().join(format!("room-{name}.wav"));
    if !path.exists() {
        let user = speech("room-user", "Samantha", ROOM_REQUEST);
        let tv_clip = speech(&format!("room-tv{tv}"), ["Daniel", "Karen"][tv], TV_SPEECH[tv]);
        let graph = format!(
            "[0]aecho=0.8:0.7:40|70:0.4|0.25,volume=-20dB,adelay={tv_at_ms}[t];[1]volume=-10dB,adelay={user_at_ms}[u];\
             [t][u]amix=inputs=2:normalize=0:duration=longest,apad=pad_dur=1.5"
        );
        let status = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-i"])
            .arg(&tv_clip)
            .arg("-i")
            .arg(&user)
            .args(["-filter_complex", &graph, "-ac", "1", "-ar", "48000"])
            .arg(&path)
            .status()
            .expect("ffmpeg (brew install ffmpeg)");
        assert!(status.success(), "ffmpeg failed");
    }
    path
}

/// The room request said in two parts with a pause between ("Open Safari", 0.8 s, "and search
/// for the weather in Lisbon."), as people do mid-thought. Returns the clip and when the second
/// part ends, in ms into it.
pub fn paused_request(pause_ms: u64) -> (PathBuf, u64) {
    two_parts("paused-request", ("pause-a", "Open Safari"), ("pause-b", "and search for the weather in Lisbon."), pause_ms)
}

/// A thought trailing off and taken up again: "Open Safari and look up the", `pause_ms` of
/// quiet, "weather in Lisbon." Returns the clip and when the second part ends, in ms into it.
pub fn trailing_request(pause_ms: u64) -> (PathBuf, u64) {
    two_parts("trailing-request", ("trail-a", "Open Safari and look up the"), ("trail-b", "weather in Lisbon."), pause_ms)
}

fn two_parts(name: &str, a: (&str, &str), b: (&str, &str), pause_ms: u64) -> (PathBuf, u64) {
    let first = speech(a.0, "Samantha", a.1);
    let second = speech(b.0, "Samantha", b.1);
    let path = dir().join(format!("{name}-{pause_ms}-{:08x}.wav", said_hash(a.1, b.1)));
    if !path.exists() {
        let graph = format!("[0]volume=-10dB[a];[1]volume=-10dB,adelay={}[b];[a][b]amix=inputs=2:normalize=0:duration=longest,apad=pad_dur=1.5", duration_ms(&first) + pause_ms);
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
