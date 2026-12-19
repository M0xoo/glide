//! The whole Glide app, listening hands-free: what reaches Claude.
//!
//! Claude is replaced by a stub that records and never answers, so nothing happens on screen.

use std::time::Duration;

use glide_e2e::app::GlideApp;
use glide_e2e::fixtures::{self, MEDIA_SPEECH, USER_REQUEST};
use glide_e2e::metrics::{leaked_words, wer, Heard};
use glide_e2e::report::record;
use glide_e2e::speakers::{self, Volume};
use glide_e2e::wait_for;
use serde_json::json;

const VOLUME: u8 = 70;

#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn control_without_echo_cancellation_a_video_becomes_a_request() {
    if glide_e2e::quiet() {
        return println!("skipped when quiet: it needs the speakers");
    }
    // Proves the rig: with echo cancellation off, the old bug shows (the video is sent to Claude).
    let _v = Volume::set(VOLUME);
    let g = GlideApp::launch("control", &[("GLIDE_VOICE_AEC", "0".into())]);
    speakers::play(&fixtures::media_speech());
    let sent = wait_for(Duration::from_secs(15), || {
        let s = g.requests();
        (!s.is_empty()).then_some(s)
    })
    .unwrap_or_default();
    record("app control: echo cancellation off, video sent to Claude", !sent.is_empty(), json!({ "sent": sent }));
    assert!(!sent.is_empty(), "with echo cancellation off the video should reach Claude");
}

#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn a_video_playing_never_becomes_a_request() {
    if glide_e2e::quiet() {
        return println!("skipped when quiet: it needs the speakers");
    }
    let _v = Volume::set(VOLUME);
    let g = GlideApp::launch("media", &[]);
    speakers::play(&fixtures::media_speech());
    speakers::play(&fixtures::music_with_speech());
    std::thread::sleep(Duration::from_secs(6)); // longer than any end-of-turn wait
    let sent = g.requests();
    let heard = Heard::from(&g.voice_events());
    let mut m = heard.summary();
    m["sent"] = json!(sent);
    record("app: a video and music playing are never sent to Claude", sent.is_empty(), m);
    assert!(sent.is_empty(), "Glide acted on the speakers: {sent:?}");
}

#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn the_persons_request_over_a_video_reaches_claude_once() {
    if glide_e2e::quiet() {
        return println!("skipped when quiet: it needs the speakers");
    }
    let _v = Volume::set(VOLUME);
    let user = fixtures::user_request();
    let g = GlideApp::launch("request", &[("GLIDE_VOICE_INJECT", format!("{}@2.0", user.display()))]);
    let mut video = speakers::play_async(&fixtures::media_speech());
    wait_for(Duration::from_secs(30), || (!g.requests().is_empty()).then_some(()));
    let _ = video.wait();
    std::thread::sleep(Duration::from_secs(4)); // anything sent late would show now
    let sent = g.sent_to_claude();
    let events = g.voice_events();
    let speech_end = events.iter().find(|e| e.kind() == "injected").map(|e| e.t());
    let turn_ms = speech_end.zip(sent.first()).map(|(end, (t, _))| *t as i64 - end as i64);
    let texts: Vec<String> = sent.into_iter().map(|(_, t)| t).collect();
    let text = texts.join(" ");
    let w = wer(USER_REQUEST, &text);
    let leaked = leaked_words(MEDIA_SPEECH, &text);
    // App names the recognizer splits are joined back before sending: exact, or nearly.
    let ok = texts.len() == 1 && w <= 0.1 && leaked.is_empty();
    record(
        "app: the person's request over a video reaches Claude once",
        ok,
        json!({ "sent": texts, "wer": w, "leaked_words": leaked, "end_of_speech_to_sent_ms": turn_ms }),
    );
    assert_eq!(texts.len(), 1, "expected one request: {texts:?}");
    assert!(leaked.is_empty(), "the video got into the request: {text:?}");
    assert!(w <= 0.1, "misheard the request (wer {w}): {text:?}");
}

#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn a_tv_in_the_room_stays_out_of_the_request() {
    use glide_e2e::fixtures::{duration_ms, room_mix, speech, ROOM_REQUEST, TV_SPEECH};
    let user_ms = duration_ms(&speech("room-user", "Samantha", ROOM_REQUEST));
    let tv0_ms = duration_ms(&speech("room-tv0", "Daniel", TV_SPEECH[0]));
    // (case, TV voice, TV starts, the person starts), ms into the recording.
    let cases = [
        ("tv-before", 0, 600, 600 + tv0_ms + 400),
        ("tv-after", 1, 600 + user_ms + 300, 600),
        ("tv-under", 0, 600, 1_600),
    ];
    let mut failed = vec![];
    for (name, tv, tv_at, user_at) in cases {
        let clip = room_mix(name, tv, tv_at, user_at);
        let g = GlideApp::launch(
            &format!("room-{name}"),
            &[("GLIDE_VOICE_INJECT", format!("{}@1.0", clip.display())), ("GLIDE_VOICE_INJECT_SOLO", "1".into())],
        );
        let done = wait_for(Duration::from_secs(40), || g.voice_events().iter().any(|e| e.kind() == "injected").then_some(()));
        assert!(done.is_some(), "the recording never finished playing");
        wait_for(Duration::from_secs(10), || (!g.requests().is_empty()).then_some(()));
        std::thread::sleep(Duration::from_secs(3)); // anything sent late would show now
        let sent = g.sent_to_claude();
        let events = g.voice_events();
        let user_end = events.iter().find(|e| e.kind() == "injecting").map(|e| e.t() + user_at + user_ms);
        let turn_ms = user_end.zip(sent.first()).map(|(end, (t, _))| *t as i64 - end as i64);
        let texts: Vec<String> = sent.into_iter().map(|(_, t)| t).collect();
        let text = texts.join(" ");
        let w = wer(ROOM_REQUEST, &text);
        let leaked = leaked_words(TV_SPEECH[tv], &text);
        // On time too: a TV talking on after the person used to hold their turn open (5 s).
        let ok = texts.len() == 1 && w <= 0.15 && leaked.is_empty() && turn_ms.is_some_and(|ms| ms < 2_500);
        record(
            &format!("app: a TV in the room stays out of the request ({name})"),
            ok,
            json!({ "sent": texts, "wer": w, "leaked_words": leaked, "end_of_speech_to_sent_ms": turn_ms }),
        );
        println!("{name}: sent {texts:?} wer {w:.2} leaked {leaked:?} end of speech → sent {turn_ms:?} ms");
        if !ok {
            failed.push(name);
        }
    }
    assert!(failed.is_empty(), "the TV got into (or held up) the request: {failed:?}");
}

#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn a_pause_mid_request_keeps_it_whole() {
    // A finished sentence goes to the agent before the turn ends; a pause mid-thought must not
    // send half of it on its own, and nothing said may be lost.
    let (clip, said_end) = glide_e2e::fixtures::paused_request(800);
    let g = GlideApp::launch("paused", &[("GLIDE_VOICE_INJECT", format!("{}@1.0", clip.display())), ("GLIDE_VOICE_INJECT_SOLO", "1".into())]);
    let done = wait_for(Duration::from_secs(40), || g.voice_events().iter().any(|e| e.kind() == "injected").then_some(()));
    assert!(done.is_some(), "the recording never finished playing");
    wait_for(Duration::from_secs(10), || (!g.requests().is_empty()).then_some(()));
    std::thread::sleep(Duration::from_secs(4));
    let sent = g.sent_to_claude();
    let events = g.voice_events();
    let end = events.iter().find(|e| e.kind() == "injecting").map(|e| e.t() + said_end);
    let last_ms = end.zip(sent.last()).map(|(end, (t, _))| *t as i64 - end as i64);
    let texts: Vec<String> = sent.into_iter().map(|(_, t)| t).collect();
    let all = texts.join(" ");
    let w = wer("Open Safari and search for the weather in Lisbon.", &all);
    // "Open Safari." may go ahead on its own (it sounded finished): what matters is that the
    // rest reaches the agent before its turn ends (actions wait for that), with nothing lost.
    let ok = !texts.is_empty() && texts.len() <= 2 && w <= 0.15;
    record("app: a pause mid-request keeps it whole", ok, json!({ "sent": texts, "wer": w, "end_of_speech_to_sent_ms": last_ms }));
    println!("paused: sent {texts:?} wer {w:.2} end of speech → last sent {last_ms:?} ms");
    assert!(ok, "the request was split or lost words: {texts:?}");
}

#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn a_user_who_pauses_long_is_waited_for() {
    // "Open Safari and look up the", 3 s of quiet, "weather in Lisbon.": longer than Glide
    // waits after "the…" for most people, so it splits. For a user Glide has heard pause that
    // long before (pauses.tsv), it waits, and the request goes whole.
    let (clip, _) = glide_e2e::fixtures::trailing_request(3_000);
    let long_pauser: String = (0..24).map(|i| format!("trailing\t{}\n", 2_900 + i * 15)).collect();
    let run = |label: &str, support: &[(&str, String)]| {
        let env = [("GLIDE_VOICE_INJECT", format!("{}@1.0", clip.display())), ("GLIDE_VOICE_INJECT_SOLO", "1".into())];
        let g = GlideApp::launch_seeded(label, &env, support);
        let done = wait_for(Duration::from_secs(40), || g.voice_events().iter().any(|e| e.kind() == "injected").then_some(()));
        assert!(done.is_some(), "the recording never finished playing");
        wait_for(Duration::from_secs(10), || (!g.requests().is_empty()).then_some(()));
        std::thread::sleep(Duration::from_secs(5));
        g.requests()
    };
    let as_most = run("pacing-default", &[]);
    let learned = run("pacing-learned", &[("pauses.tsv", long_pauser)]);
    let w = wer("Open Safari and look up the weather in Lisbon.", &learned.join(" "));
    let ok = as_most.len() == 2 && learned.len() == 1 && w <= 0.15;
    record("app: a user who pauses long is waited for", ok, json!({ "default": as_most, "learned": learned, "wer": w }));
    println!("pacing: default waits sent {as_most:?}; learned waits sent {learned:?} (wer {w:.2})");
    assert!(ok, "default {as_most:?}, learned {learned:?}");
}

#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn names_glide_heard_ahead_of_time_come_out_right() {
    // Glide has the system voices say names the recognizer doesn't know (here given; in use,
    // recent files and apps) and learns how they come out. Then someone in another voice says
    // them: they go out spelled right. The control run has no names to learn.
    let say = |name: &str, text: &str| fixtures::speech(name, "Karen", text);
    let clips = [say("names-1", "Message Saoirse Walsh and Kwame Mensah about lunch.")];
    let run = |label: &str, names: &str| {
        let inbox = std::env::temp_dir().join(format!("glide-names-say-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&inbox);
        std::fs::create_dir_all(&inbox).unwrap();
        let env = [
            ("GLIDE_VOICE_INJECT_DIR", inbox.display().to_string()),
            ("GLIDE_VOICE_INJECT_SOLO", "1".into()),
            ("GLIDE_NAMES", names.to_string()),
            ("GLIDE_NAMES_AFTER_MS", "0".into()),
        ];
        let g = GlideApp::launch(label, &env);
        let heard_file = g.dir().join("support/heard-names.tsv");
        let mut learned = String::new();
        if !names.is_empty() {
            let done = wait_for(Duration::from_secs(60), || {
                let t = std::fs::read_to_string(&heard_file).unwrap_or_default();
                names.lines().all(|n| t.contains(&format!("{n}\t"))).then_some(t)
            });
            learned = done.expect("the names were never heard");
        }
        for (i, clip) in clips.iter().enumerate() {
            std::fs::copy(clip, inbox.join(format!("{i}.aiff"))).unwrap();
            let got = wait_for(Duration::from_secs(20), || (g.requests().len() > i).then_some(()));
            assert!(got.is_some(), "turn {} never reached Claude: {:?}", i + 1, g.requests());
        }
        let _ = std::fs::remove_dir_all(&inbox);
        (g.requests(), learned)
    };
    let (plain, _) = run("names-none", "");
    let (fixed, learned) = run("names-heard", "Saoirse Walsh\nKwame Mensah");
    let right = |sent: &[String]| ["Saoirse Walsh", "Kwame Mensah"].iter().filter(|n| sent.iter().any(|t| t.contains(*n))).count();
    let ok = right(&fixed) == 2;
    record(
        "app: names Glide heard ahead of time come out right",
        ok,
        json!({ "without": plain, "with": fixed, "right_without": right(&plain), "right_with": right(&fixed), "learned": learned }),
    );
    println!("names: without {plain:?} ({}/2); with {fixed:?} ({}/2)\nlearned:\n{learned}", right(&plain), right(&fixed));
    assert!(ok, "without {plain:?}, with {fixed:?}, learned {learned:?}");
}

#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn a_correction_teaches_glide_the_word() {
    // "Open Sigma." (a mishearing, as far as Glide can tell), then "No, I said Figma.": the next
    // "Open Sigma." goes out as what the user meant, with no model call to fix it.
    let say = |name: &str, text: &str| fixtures::speech(name, "Daniel", text);
    let clips = [say("learn-1", "Open Sigma."), say("learn-2", "No, I said Figma."), say("learn-3", "Open Sigma.")];
    let inbox = std::env::temp_dir().join(format!("glide-learn-say-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&inbox);
    std::fs::create_dir_all(&inbox).unwrap();
    let g = GlideApp::launch("learn", &[("GLIDE_VOICE_INJECT_DIR", inbox.display().to_string()), ("GLIDE_VOICE_INJECT_SOLO", "1".into())]);
    for (i, clip) in clips.iter().enumerate() {
        std::fs::copy(clip, inbox.join(format!("{i}.aiff"))).unwrap();
        let got = wait_for(Duration::from_secs(20), || (g.requests().len() > i).then_some(()));
        assert!(got.is_some(), "turn {} never reached Claude: {:?}", i + 1, g.requests());
    }
    std::thread::sleep(Duration::from_secs(1));
    let sent = g.requests();
    let learned = std::fs::read_to_string(g.dir().join("support/learned-words.tsv")).unwrap_or_default();
    let last = sent.last().cloned().unwrap_or_default();
    let ok = sent.len() == 3 && last.to_lowercase().contains("figma") && learned.to_lowercase().contains("sigma\tfigma");
    record("app: a correction teaches Glide the word", ok, json!({ "sent": sent, "learned": learned }));
    println!("learn: sent {sent:?}, learned {learned:?}");
    let _ = std::fs::remove_dir_all(&inbox);
    assert!(ok, "not learned: sent {sent:?}, learned {learned:?}");
}
