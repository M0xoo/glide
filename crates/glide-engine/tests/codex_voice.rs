//! The user's own Codex, launched as Glide launches it for voice, calling the real OpenAI with a
//! recording (nothing is played): on a plan with live voice Codex writes it down, on one without,
//! Apple does and the log says why. It counts against the plan for half a minute.
//!
//! `cargo test -p glide-engine --test codex_voice -- --ignored --nocapture`

use glide_provider::{Dictation, Provider};
use glide_voice::agent::{Ear, WithAgent};
use glide_voice::apple::AppleSpeech;
use glide_voice::codex::{Codex, Launch};
use glide_voice::{Recognizer, VoiceEvent};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
#[ignore = "calls OpenAI on the user's ChatGPT plan"]
fn the_users_codex_hears_a_recording() {
    let wav = std::env::temp_dir().join(format!("glide-codex-voice-{}.aiff", std::process::id()));
    let said = "[[slnc 4000]] Open the Figma file and send it to Saoirse on Slack. [[slnc 1500]]";
    assert!(Command::new("say").args(["-o", wav.to_str().unwrap(), said]).status().unwrap().success());
    let Some(Dictation::CodexLive { binary, launch }) = glide_provider::codex::CodexCli::default().dictation() else { panic!("no voice") };
    let launch = move || launch().map(|l| Launch { args: l.args, env: l.env, cwd: l.cwd });
    let helper = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/debug/glide-voice"));
    let (apple, events) = AppleSpeech::spawn_at(helper, &["--file", wav.to_str().unwrap(), "--audio"]).unwrap();
    let (rec, events) = WithAgent::wrap(apple, events).unwrap();
    rec.use_agent(Some(Ear::Codex(Codex { binary, launch: Arc::new(launch) })));
    let (began, mut by) = (Instant::now(), None);
    while let Ok(ev) = events.recv_timeout(Duration::from_secs(20)) {
        match ev {
            VoiceEvent::Status(s) => println!("{:?} status: {s}", began.elapsed()),
            VoiceEvent::Source(s) => by = Some(s),
            VoiceEvent::Final { text, .. } => println!("{:?} {by:?}: {text}", began.elapsed()),
            VoiceEvent::Ended { .. } => break,
            _ => {}
        }
    }
    let _ = std::fs::remove_file(wav);
    assert!(by.is_some(), "the log says who heard it");
}
