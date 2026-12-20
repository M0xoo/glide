use super::*;

fn fin(u: u64, text: &str) -> VoiceEvent {
    VoiceEvent::Final { u, text: text.into(), loudness: None, alts: vec![], words: vec![] }
}
fn partial(u: u64, text: &str) -> VoiceEvent {
    VoiceEvent::Partial { u, text: text.into(), loudness: None }
}
fn ended(u: u64) -> VoiceEvent {
    VoiceEvent::Ended { u, finalize_ms: 100 }
}
fn sent(d: &[Do]) -> Vec<String> {
    d.iter().filter_map(|d| if let Do::Emit(VoiceEvent::Final { text, .. }) = d { Some(text.clone()) } else { None }).collect()
}
fn source(d: &[Do]) -> String {
    d.iter().find_map(|d| if let Do::Emit(VoiceEvent::Source(s)) = d { Some(s.clone()) } else { None }).unwrap_or_default()
}
fn packets(d: &[Do]) -> Vec<u8> {
    d.iter().filter_map(|d| if let Do::Send(p) = d { Some(p[0]) } else { None }).collect()
}

/// Utterance `u` is said from `t` on (words from t + 300) and cut at t + 2 000, Apple done 60 ms later.
fn say(l: &mut Live, u: u64, t: u64, apple: &str, codex: &[&str]) -> Vec<Do> {
    l.heard_by_apple(VoiceEvent::Listening { u }, t - 10);
    l.heard_by_apple(VoiceEvent::Level(0.05), t);
    l.heard_by_apple(partial(u, apple), t + 300);
    l.answered();
    l.heard_by_apple(VoiceEvent::Level(0.05), t + 1_200);
    for c in codex {
        l.heard_by_codex(c, t + 1_300);
    }
    let mut d = l.cut(t + 2_000);
    d.extend(l.heard_by_apple(fin(u, apple), t + 2_050));
    d.extend(l.heard_by_apple(ended(u), t + 2_060));
    d
}

fn up() -> Live {
    let mut l = Live::default();
    l.ready();
    l
}

#[test]
fn a_call_is_made_for_words_not_for_noise_and_starts_with_what_came_before() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 900);
    for i in 0..100 {
        assert_eq!(l.audio(vec![i], 1_000), vec![]);
    }
    assert!(!l.heard_by_apple(VoiceEvent::Level(0.1), 2_000).contains(&Do::Dial), "a bang");
    l.audio(vec![100], 2_010);
    let d = l.heard_by_apple(partial(1, "open"), 2_300);
    assert_eq!(d[0], Do::Dial);
    assert_eq!(packets(&d), (75..=100).collect::<Vec<_>>(), "half a second from before, and all since");
    assert_eq!(packets(&l.audio(vec![101], 2_310)), [101]);
    // Quiet isn't sent.
    assert_eq!(packets(&l.audio(vec![102], 2_800)), [0u8; 0]);
}

#[test]
fn someone_across_the_room_makes_no_call() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 0);
    l.heard_by_apple(VoiceEvent::Level(0.008), 1_000);
    assert_eq!(l.heard_by_apple(partial(1, "and now the news"), 1_200), vec![Do::Emit(partial(1, "and now the news"))]);
}

#[test]
fn codexs_words_go_out_at_once_with_apples_as_the_other_reading() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "Reply to Sir Sean on Slack"), 1_300);
    l.answered();
    l.heard_by_codex("Reply to", 1_500);
    l.heard_by_codex(" Saoirse on Slack", 1_900);
    l.codex_done("Reply to Saoirse on Slack.", 2_400);
    assert_eq!(sent(&l.cut(2_600)), [""; 0]);
    l.heard_by_apple(fin(1, "Reply to Sir Sean on Slack."), 2_640);
    let d = l.heard_by_apple(ended(1), 2_650);
    assert_eq!(source(&d), "codex, 50 ms");
    let Some(Do::Emit(VoiceEvent::Final { alts, .. })) = d.iter().find(|d| matches!(d, Do::Emit(VoiceEvent::Final { .. }))) else { panic!("{d:?}") };
    assert_eq!((sent(&d), alts.as_slice()), (vec!["Reply to Saoirse on Slack.".into()], &["Reply to Sir Sean on Slack.".to_string()][..]));
    assert!(matches!(d.last(), Some(Do::Emit(VoiceEvent::Ended { u: 1, .. }))));
}

#[test]
fn without_its_end_of_turn_the_words_go_once_they_stop_coming() {
    let mut l = up();
    let d = say(&mut l, 1, 1_000, "open the fig my file", &["Open the Figma", " file."]);
    assert_eq!(sent(&d), [""; 0], "more may come");
    let d = l.time(3_300);
    assert_eq!((sent(&d), source(&d)), (vec!["Open the Figma file.".into()], "codex, 300 ms".into()));
}

#[test]
fn words_that_went_out_never_go_out_again() {
    let mut l = up();
    say(&mut l, 1, 1_000, "go to the home page", &["go to the home page"]);
    assert_eq!(sent(&l.time(3_300)), ["go to the home page"]);
    // Codex ends its turn later, and puts it a little differently.
    assert_eq!(sent(&l.codex_done("Go to the home page.", 3_400)), [""; 0]);
    assert_eq!(sent(&say(&mut l, 2, 5_000, "go back to wisp", &[])), [""; 0]);
    let d = l.time(8_200);
    assert_eq!((sent(&d), source(&d)), (vec!["go back to wisp".into()], "apple: no answer from Codex".into()));
}

#[test]
fn two_requests_in_one_of_codexs_turns_are_two_requests() {
    let mut l = up();
    say(&mut l, 1, 1_000, "open the figma file", &["open the figma file"]);
    assert_eq!(sent(&l.time(3_300)), ["open the figma file"]);
    say(&mut l, 2, 3_500, "then share it with Sam", &[" then share it with Sam"]);
    let d = l.codex_done("Open the Figma file, then share it with Sam.", 5_600);
    assert_eq!(sent(&d), ["then share it with Sam."]);
}

#[test]
fn a_call_still_being_made_is_waited_for_then_apples_words_go() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "open the report"), 1_300);
    l.cut(2_000);
    l.heard_by_apple(fin(1, "Open the report."), 2_050);
    assert_eq!(sent(&l.heard_by_apple(ended(1), 2_060)), [""; 0]);
    let d = l.time(3_200);
    assert_eq!((sent(&d), source(&d)), (vec!["Open the report.".into()], "apple: still calling Codex".into()));
}

#[test]
fn short_commands_never_wait() {
    let mut l = up();
    let d = say(&mut l, 1, 1_000, "Stop.", &[]);
    assert_eq!((sent(&d), source(&d)), (vec!["Stop.".into()], "apple: too short to wait for Codex".into()));
}

#[test]
fn the_call_ends_when_nobody_talks_and_the_next_words_make_another() {
    let mut l = up();
    say(&mut l, 1, 1_000, "open the report please", &["open the report please"]);
    l.time(3_300);
    assert!(!l.waits());
    assert_eq!(l.time(22_100), vec![]);
    assert_eq!(l.time(22_300), vec![Do::HangUp]);
    assert!(l.waits());
    l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 30_000);
    l.heard_by_apple(VoiceEvent::Level(0.05), 30_100);
    assert!(l.heard_by_apple(partial(2, "close"), 30_400).contains(&Do::Dial));
}

#[test]
fn three_turns_without_an_answer_and_it_is_left_alone() {
    let mut l = up();
    for n in 1..=3 {
        say(&mut l, n, n * 10_000, "open the big report", &[]);
        let d = l.time(n * 10_000 + 3_300);
        assert_eq!(sent(&d), ["open the big report"]);
        assert_eq!(d.iter().any(|d| matches!(d, Do::GiveUp(_))), n == 3, "{n}");
    }
    assert!(l.is_off());
}

#[test]
fn when_codex_goes_what_was_held_still_goes_out() {
    let mut l = up();
    say(&mut l, 1, 1_000, "open the big report", &[]);
    let d = l.gone(None);
    assert_eq!(sent(&d), ["open the big report"]);
    assert!(matches!(d.last(), Some(Do::Emit(VoiceEvent::Ended { u: 1, .. }))));
}

#[test]
fn codex_coming_up_halfway_through_a_sentence_leaves_it_to_apple() {
    let mut l = Live::default();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(fin(1, "Open the report"), 1_300);
    l.ready();
    assert_eq!(l.heard_by_apple(fin(1, "and email it."), 1_900), vec![Do::Emit(fin(1, "and email it."))]);
}

#[test]
fn the_log_says_why_codex_isnt_heard() {
    let mut l = up();
    l.gone(Some("live voice isn't on this ChatGPT plan (404)".into()));
    let d = say(&mut l, 1, 1_000, "open the big report", &[]);
    assert_eq!((sent(&d), source(&d)), (vec!["open the big report".into()], "apple: live voice isn't on this ChatGPT plan (404)".into()));
}

#[test]
fn off_everything_passes_through() {
    let mut l = Live::default();
    for ev in [VoiceEvent::Listening { u: 1 }, VoiceEvent::Level(0.05), partial(1, "open"), fin(1, "Open Safari now."), ended(1), VoiceEvent::Exited] {
        assert_eq!(l.heard_by_apple(ev.clone(), 10), vec![Do::Emit(ev)]);
    }
    assert_eq!(l.audio(vec![1], 20), vec![]);
}
