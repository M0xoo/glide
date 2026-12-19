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
    let path = dir().join(format!("{name}.aiff"));
    if !path.exists() {
        run("say", &["-v", voice, "-o", path.to_str().unwrap(), text]);
    }
    path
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
