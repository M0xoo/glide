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
fn a_softly_said_ending_reaches_the_agent() {
    // People's voices drop at the end of a sentence. Those words are the user's, not a voice
    // from across the room: all of them go to the agent, in one request.
    let (clip, said_end) = glide_e2e::fixtures::soft_ending_request();
    // What is heard, whole: the stand-in agent never ends a turn, so a head start would keep the rest.
    let g = GlideApp::launch("soft-ending", &[("GLIDE_HEAD_START", "0".into()), ("GLIDE_VOICE_INJECT", format!("{}@1.0", clip.display())), ("GLIDE_VOICE_INJECT_SOLO", "1".into())]);
    let done = wait_for(Duration::from_secs(40), || g.voice_events().iter().any(|e| e.kind() == "injected").then_some(()));
    assert!(done.is_some(), "the recording never finished playing");
    wait_for(Duration::from_secs(10), || (!g.requests().is_empty()).then_some(()));
    std::thread::sleep(Duration::from_secs(4));
    let sent = g.sent_to_claude();
    let end = g.voice_events().iter().find(|e| e.kind() == "injecting").map(|e| e.t() + said_end);
    let last_ms = end.zip(sent.last()).map(|(end, (t, _))| *t as i64 - end as i64);
    let texts: Vec<String> = sent.into_iter().map(|(_, t)| t).collect();
    let w = wer("Remove the content and write this is a new note.", &texts.join(" "));
    let ok = texts.len() == 1 && w <= 0.15;
    record("app: a softly said ending reaches the agent", ok, json!({ "sent": texts, "wer": w, "end_of_speech_to_sent_ms": last_ms }));
    println!("soft ending: sent {texts:?} wer {w:.2} end of speech → sent {last_ms:?} ms");
    assert!(ok, "words were lost or the request was split: {texts:?}");
}

/// The user's words in what the agent was sent, without Glide's notes under them.
fn words(sent: &[String]) -> String {
    sent.iter().filter_map(|t| t.split("\n\n(").next()).collect::<Vec<_>>().join(" ")
}

/// "Open Calculator and…": the app opens while the user is still saying the rest, and the agent
/// still gets every word, once, with a note that the app is open.
#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn the_app_opens_while_the_rest_is_said() {
    const SAID: &str = "Open Calculator and work out twelve times twelve, then copy the result.";
    let clip = glide_e2e::fixtures::speech("head-calc", "Samantha", SAID);
    let said_ms = glide_e2e::fixtures::duration_ms(&clip);
    let g = GlideApp::launch("head-start", &[("GLIDE_VOICE_INJECT", format!("{}@8.0", clip.display())), ("GLIDE_VOICE_INJECT_SOLO", "1".into())]);
    let done = wait_for(Duration::from_secs(40), || g.voice_events().iter().any(|e| e.kind() == "injected").then_some(()));
    assert!(done.is_some(), "the recording never finished playing");
    wait_for(Duration::from_secs(10), || (!g.requests().is_empty()).then_some(()));
    std::thread::sleep(Duration::from_secs(3));
    let start = g.voice_events().iter().find(|e| e.kind() == "injecting").map(|e| e.t()).unwrap_or(0);
    let trace: Vec<serde_json::Value> =
        std::fs::read_to_string(g.dir().join("trace.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let opened = trace.iter().find(|e| e["kind"] == "tool" && e["name"] == "open_app_now").and_then(|e| e["t"].as_u64());
    let open_ms = opened.map(|t| t as i64 - start as i64);
    let sent = g.sent_to_claude();
    let sent_ms = sent.first().map(|(t, _)| *t as i64 - start as i64);
    let raw = std::fs::read_to_string(g.dir().join("claude.jsonl")).unwrap_or_default();
    let texts: Vec<String> = sent.into_iter().map(|(_, t)| t).collect();
    let w = wer("Open Calculator and work out 12 times 12, then copy the result.", &words(&texts).replace("workout", "work out"));
    let told = raw.contains("Glide opened Calculator for them") || raw.contains("Glide opened Calculator as soon as it heard");
    // Opened before the user finished talking, and the agent told. The
    // recording starts 8 s in: by then the head-start judge is warm, as it is in real use.
    // "…then copy": the sum may start on its own too. The stand-in agent never ends that, so the
    // whole waits behind it (delivering it is the unit tests' and the simulator's to check).
    let part = texts.first().is_some_and(|t| t.contains("12 times 12") && t.contains("They are still talking") && !t.to_lowercase().contains("calculator\n"));
    let ok = open_ms.is_some_and(|ms| ms < said_ms as i64) && texts.len() == 1 && (w <= 0.15 || part) && told;
    record("app: the app opens while the rest is said", ok, json!({ "sent": texts, "wer": w, "said_ms": said_ms, "open_ms": open_ms, "sent_ms": sent_ms, "told": told }));
    println!("head start: said {said_ms} ms, Calculator open at {open_ms:?} ms, sent at {sent_ms:?} ms: {texts:?} wer {w:.2} told {told}");
    assert!(ok, "opened at {open_ms:?} of {said_ms} ms; sent {texts:?}; told {told}");
}

/// "Make a folder… and then open TextEdit…": the first thing to do goes to the agent while the
/// rest is still being said.
#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn the_first_thing_to_do_goes_while_the_rest_is_said() {
    const SAID: &str = "Make a new folder called Trips in my Documents folder, and then open TextEdit and write packing list for Lisbon.";
    let clip = glide_e2e::fixtures::speech("head-do", "Samantha", SAID);
    let said_ms = glide_e2e::fixtures::duration_ms(&clip);
    let g = GlideApp::launch("head-do", &[("GLIDE_VOICE_INJECT", format!("{}@8.0", clip.display())), ("GLIDE_VOICE_INJECT_SOLO", "1".into())]);
    let done = wait_for(Duration::from_secs(40), || g.voice_events().iter().any(|e| e.kind() == "injected").then_some(()));
    assert!(done.is_some(), "the recording never finished playing");
    std::thread::sleep(Duration::from_secs(4));
    let start = g.voice_events().iter().find(|e| e.kind() == "injecting").map(|e| e.t()).unwrap_or(0);
    let sent = g.sent_to_claude();
    let first_ms = sent.first().map(|(t, _)| *t as i64 - start as i64);
    let texts: Vec<String> = sent.into_iter().map(|(_, t)| t).collect();
    // The stand-in agent never ends its turn: the whole request waits for it (delivering it is
    // the unit tests' and the simulator's to check).
    let early = texts.len() == 1 && texts[0].to_lowercase().contains("folder called trips") && !texts[0].to_lowercase().contains("lisbon");
    // Its first part went before the user finished talking.
    let ok = early && first_ms.is_some_and(|ms| ms < said_ms as i64);
    record("app: the first thing to do goes while the rest is said", ok, json!({ "sent": texts, "said_ms": said_ms, "first_ms": first_ms }));
    println!("head start: said {said_ms} ms, first part sent at {first_ms:?} ms: {texts:?}");
    assert!(ok, "first part at {first_ms:?} of {said_ms} ms; sent {texts:?}");
}

#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn a_pause_mid_request_keeps_it_whole() {
    // A pause mid-thought must not send half of it on its own, and nothing said may be lost.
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
    let all = words(&texts);
    let w = wer("Open Safari and search for the weather in Lisbon.", &all);
    // One request, whole: half a thought sent ahead makes the agent act on it.
    let ok = texts.len() == 1 && w <= 0.15;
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
    // What is heard, whole: the stand-in agent never ends a turn, so a head start would keep the rest.
    let g = GlideApp::launch("learn", &[("GLIDE_HEAD_START", "0".into()), ("GLIDE_VOICE_INJECT_DIR", inbox.display().to_string()), ("GLIDE_VOICE_INJECT_SOLO", "1".into())]);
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

/// Requests with what Apple's recognizer tends to miss (names), and what it doesn't.
const SAID: &[&str] = &[
    "Reply to Saoirse on Slack and tell her the Figma file is ready.",
    "Open Safari and search for flights to Lisbon next Friday.",
    "Close all Chrome tabs except the Jira board.",
    "Ask Siobhan whether the Kubernetes deploy finished.",
    "Open the quarterly report and email it to Niamh.",
    "Open Notes.",
    // Claude Code doesn't send one this short by itself.
    "Reload the page.",
    "Move the Grafana dashboard to the second desktop.",
];

/// With Claude as the agent, Claude Code's dictation has the last word. Each request is fed to
/// Glide's own mic path and, at the same time, played in the room for Claude Code's mic (Glide
/// takes what the Mac plays out of its own). Once with Claude Code's dictation, once without.
#[test]
#[ignore = "runs the real Glide.app on this Mac: scripts/e2e.sh"]
fn claude_codes_dictation_has_the_last_word() {
    if glide_e2e::quiet() {
        return println!("skipped when quiet: it needs the speakers");
    }
    let claude = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".local/bin/claude");
    if !claude.exists() {
        return println!("skipped: no Claude Code at {}", claude.display());
    }
    let _v = Volume::set(VOLUME);
    let mut wers = vec![];
    for (name, voice) in [("claude-voice", claude.display().to_string()), ("claude-voice-off", "off".to_string())] {
        let drop = glide_e2e::out_dir().join(format!("{name}-inject"));
        let _ = std::fs::remove_dir_all(&drop);
        std::fs::create_dir_all(&drop).unwrap();
        let trace = glide_e2e::out_dir().join(format!("{name}-trace.jsonl"));
        let _ = std::fs::remove_file(&trace);
        let g = GlideApp::launch(name, &[("GLIDE_VOICE_INJECT_DIR", drop.display().to_string()), ("GLIDE_VOICE_INJECT_SOLO", "1".into()), ("GLIDE_AGENT_VOICE", voice.clone()), ("GLIDE_TRACE", trace.display().to_string())]);
        // Claude Code starts with the mic, and tries a recording first.
        std::thread::sleep(Duration::from_secs(10));
        let (mut got, mut waits) = (vec![], vec![]);
        for (i, said) in SAID.iter().enumerate() {
            let before = g.requests().len();
            let audio = fixtures::speech(&format!("claude-voice-{i}"), "Daniel", said);
            let count = |kind: &str| g.voice_events().iter().filter(|e| e.kind() == kind).count();
            let (began, done) = (count("injecting"), count("injected"));
            // Whole at once: the helper picks up whatever it finds.
            let part = drop.join("part");
            std::fs::copy(&audio, &part).unwrap();
            std::fs::rename(&part, drop.join(format!("{i}.aiff"))).unwrap();
            wait_for(Duration::from_secs(5), || (count("injecting") > began).then_some(())).expect("the recording wasn't fed in");
            let mut room = speakers::play_async(&audio);
            wait_for(Duration::from_secs(15), || (count("injected") > done).then_some(())).expect("the recording didn't end");
            let end = g.voice_events().iter().rev().find(|e| e.kind() == "injected").map(|e| e.t()).unwrap();
            wait_for(Duration::from_secs(6), || (g.requests().len() > before).then_some(()));
            let _ = room.wait();
            std::thread::sleep(Duration::from_millis(2_500));
            let sent = g.sent_to_claude();
            waits.extend(sent.get(before).map(|(t, _)| *t as i64 - end as i64));
            got.push(sent[before.min(sent.len())..].iter().map(|(_, t)| t.clone()).collect::<Vec<_>>().join(" "));
        }
        let each: Vec<f64> = SAID.iter().zip(&got).map(|(said, got)| wer(said, got)).collect();
        let answered = std::fs::read_to_string(&trace).unwrap_or_default().lines().filter(|l| l.contains("\"status\"") && l.contains("claude, ")).count();
        waits.sort();
        let mean = each.iter().sum::<f64>() / each.len() as f64;
        let ok = got.iter().all(|t| !t.is_empty()) && (voice == "off" || answered >= SAID.len() - 1);
        record(&format!("app: {name}"), ok, json!({ "sent": got, "wer": mean, "each_wer": each, "from_claude": answered, "end_of_speech_to_sent_ms": waits.get(waits.len() / 2), "all_ms": waits }));
        assert!(ok, "{name}: {answered} from Claude; sent {got:?}");
        wers.push(mean);
    }
    assert!(wers[0] <= wers[1], "Claude Code's dictation heard worse than Apple's: {wers:?}");
}
