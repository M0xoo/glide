//! The speech helper on the real mic and speakers.
//!
//! Glide must hear the person and not what the Mac plays. Sound "from the person" is injected
//! into the mic signal (`GLIDE_VOICE_INJECT`), since anything the speakers play is, by design,
//! cancelled.

use std::time::Duration;

use glide_e2e::fixtures::{self, MEDIA_SPEECH, USER_REQUEST};
use glide_e2e::helper::Helper;
use glide_e2e::metrics::{leaked_words, wer, Heard};
use glide_e2e::report::record;
use glide_e2e::speakers::{self, Volume};
use serde_json::json;

/// Test volume: a typical laptop setting; the same every run so levels compare.
const VOLUME: u8 = 70;

/// Listens while `media` plays from the speakers; returns what was heard.
fn listen_during(h: &mut Helper, media: &std::path::Path) -> Heard {
    h.start_listening();
    std::thread::sleep(Duration::from_millis(800));
    speakers::play(media);
    std::thread::sleep(Duration::from_millis(800));
    h.stop_listening();
    Heard::from(&h.events())
}

#[test]
#[ignore = "needs the mic, the speakers and Glide's mic permission: scripts/e2e.sh"]
fn voices_in_the_room_do_not_pass_as_the_user() {
    // What the mic hears with nothing playing on the Mac: a TV or people talking nearby.
    let mut h = Helper::launch("ambient", &[]);
    h.start_listening();
    std::thread::sleep(Duration::from_secs(5));
    h.stop_listening();
    let heard = Heard::from(&h.events());
    // Voices in the room may be heard, but none may pass as the user's.
    record("ambient room: nothing passes as the user (5 s)", heard.accepted().is_empty(), heard.summary());
    assert!(heard.accepted().is_empty(), "would act on the room: {:?}", heard.accepted());
}

#[test]
#[ignore = "needs the mic, the speakers and Glide's mic permission: scripts/e2e.sh"]
fn control_without_echo_cancellation_the_speakers_are_heard() {
    // Proves the rig works (the mic is live and the speakers reach it), so the cases below
    // passing means something.
    let _v = Volume::set(VOLUME);
    let mut h = Helper::launch("control", &[("GLIDE_VOICE_AEC", "0".into())]);
    let heard = listen_during(&mut h, &fixtures::media_speech());
    let w = wer(MEDIA_SPEECH, &heard.text);
    let mut m = heard.summary();
    m["wer_vs_media"] = json!(w);
    m["output"] = json!(speakers::output_device());
    record("control: echo cancellation off, video speech heard", w < 0.4, m);
    assert!(w < 0.4, "without echo cancellation the media should be heard (wer {w}): {:?}", heard.text);
}

#[test]
#[ignore = "needs the mic, the speakers and Glide's mic permission: scripts/e2e.sh"]
fn speech_from_the_speakers_is_not_heard() {
    let _v = Volume::set(VOLUME);
    let mut h = Helper::launch("media-speech", &[]);
    let heard = listen_during(&mut h, &fixtures::media_speech());
    // The recognizer can make out words in the faint echo left after cancellation; what counts
    // is that none of it passes as the user's.
    let leaked = leaked_words(MEDIA_SPEECH, &heard.accepted());
    let mut m = heard.summary();
    m["leaked_words"] = json!(leaked);
    m["heard_media_words"] = json!(leaked_words(MEDIA_SPEECH, &heard.text));
    let ok = leaked.is_empty() && heard.accepted().is_empty();
    record("video speech from the speakers is ignored", ok, m);
    assert!(leaked.is_empty(), "took the video as the user: {:?}", heard.accepted());
    assert!(heard.accepted().is_empty(), "would act on: {:?}", heard.accepted());
}

#[test]
#[ignore = "needs the mic, the speakers and Glide's mic permission: scripts/e2e.sh"]
fn music_from_the_speakers_is_not_heard() {
    let _v = Volume::set(VOLUME);
    let mut h = Helper::launch("music", &[]);
    let heard = listen_during(&mut h, &fixtures::music_with_speech());
    // The recognizer can make out words in the faint echo left after cancellation; what counts
    // is that none of it passes as the user's.
    let leaked = leaked_words(MEDIA_SPEECH, &heard.accepted());
    let mut m = heard.summary();
    m["leaked_words"] = json!(leaked);
    m["heard_media_words"] = json!(leaked_words(MEDIA_SPEECH, &heard.text));
    let ok = leaked.is_empty() && heard.accepted().is_empty();
    record("music with singing from the speakers is ignored", ok, m);
    assert!(leaked.is_empty(), "took the music as the user: {:?}", heard.accepted());
    assert!(heard.accepted().is_empty(), "would act on: {:?}", heard.accepted());
}

/// The time of the first event of `kind`.
fn time_of(events: &[glide_e2e::helper::Event], kind: &str) -> Option<u64> {
    events.iter().find(|e| e.kind() == kind).map(|e| e.t())
}

/// Speech timing for an injected utterance: onset (speech starts → Glide sees the person
/// talking) and settle (speech ends → its last final text).
fn timing(events: &[glide_e2e::helper::Event], heard: &Heard) -> serde_json::Value {
    let (start, end) = (time_of(events, "injecting"), time_of(events, "injected"));
    let onset = start.and_then(|s| Some(heard.first_loud_after(s)?.saturating_sub(s)));
    // The last words Glide would take as the user's (a TV's later words don't count).
    let near = |e: &&glide_e2e::helper::Event| {
        glide_e2e::metrics::near(e.json["loud"].as_f64().unwrap_or(-1.0), e.json["peak"].as_f64().unwrap_or(0.0))
    };
    let last_final = events.iter().filter(|e| e.kind() == "final").filter(near).map(|e| e.t()).max();
    let settle = end.zip(last_final).map(|(e, f)| f as i64 - e as i64);
    // The first live word Glide would show: a partial that passes as the user's.
    let first_word = start.and_then(|s| {
        let t = events.iter().filter(|e| e.kind() == "partial" && e.t() >= s).find(near)?.t();
        Some(t - s)
    });
    let dropped_partials = events.iter().filter(|e| e.kind() == "partial" && start.is_some_and(|s| e.t() >= s) && !near(e)).count();
    json!({ "onset_ms": onset, "first_word_ms": first_word, "dropped_partials": dropped_partials, "speech_end_to_final_ms": settle })
}

#[test]
#[ignore = "needs the mic, the speakers and Glide's mic permission: scripts/e2e.sh"]
fn the_person_is_heard_in_a_quiet_room() {
    let user = fixtures::user_request();
    let delay = 1.0;
    let mut h = Helper::launch("user-quiet", &[("GLIDE_VOICE_INJECT", format!("{}@{delay}", user.display()))]);
    h.send_app_hints();
    h.start_listening();
    h.wait(Duration::from_secs(20), |e| e.kind() == "injected").expect("the injected speech never ended");
    std::thread::sleep(Duration::from_millis(1500));
    h.stop_listening();
    let events = h.events();
    let heard = Heard::from(&events);
    let w = wer(USER_REQUEST, &heard.accepted());
    let mut m = heard.summary();
    m["wer"] = json!(w);
    for (k, v) in timing(&events, &heard).as_object().unwrap() {
        m[k] = v.clone();
    }
    // 0.25: "TextEdit" still comes out as "text, edit" (two of nine words).
    record("the person is heard (nothing playing)", w <= 0.25, m);
    assert!(w <= 0.25, "misheard the person (wer {w}): {:?}", heard.accepted());
}

#[test]
#[ignore = "needs the mic, the speakers and Glide's mic permission: scripts/e2e.sh"]
fn the_person_is_heard_while_a_video_plays() {
    let _v = Volume::set(VOLUME);
    let user = fixtures::user_request();
    let media = fixtures::media_speech();
    let delay = 1.5;
    let mut h = Helper::launch("user-over-media", &[("GLIDE_VOICE_INJECT", format!("{}@{delay}", user.display()))]);
    h.send_app_hints();
    h.start_listening();
    let mut video = speakers::play_async(&media);
    h.wait(Duration::from_secs(20), |e| e.kind() == "injected").expect("the injected speech never ended");
    let _ = video.wait();
    std::thread::sleep(Duration::from_millis(1500));
    h.stop_listening();
    let events = h.events();
    let heard = Heard::from(&events);
    let w = wer(USER_REQUEST, &heard.accepted());
    let leaked = leaked_words(MEDIA_SPEECH, &heard.accepted());
    let mut m = heard.summary();
    m["wer"] = json!(w);
    m["leaked_words"] = json!(leaked);
    for (k, v) in timing(&events, &heard).as_object().unwrap() {
        m[k] = v.clone();
    }
    let ok = w <= 0.25 && leaked.is_empty();
    record("the person is heard while a video plays", ok, m);
    assert!(leaked.is_empty(), "heard the video too: {:?}", heard.accepted());
    assert!(w <= 0.25, "misheard the person over the video (wer {w}): {:?}", heard.accepted());
}
