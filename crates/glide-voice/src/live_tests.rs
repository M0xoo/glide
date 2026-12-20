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
    assert_eq!(sent(&l.time(3_300)), [""; 0], "a word fewer than Apple's: its last may still come");
    let d = l.time(3_600);
    assert_eq!((sent(&d), source(&d)), (vec!["Open the Figma file.".into()], "codex, 600 ms".into()));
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


#[test]
fn a_short_turns_late_codex_words_are_not_sent_again_with_the_next() {
    let mut l = up();
    let d = say(&mut l, 1, 1_000, "Stop.", &[]);
    assert_eq!(sent(&d), ["Stop."]);
    // Codex's transcript of "Stop." comes after Apple's went out (it always lags).
    l.heard_by_codex("Stop.", 3_200);
    l.codex_done("Stop.", 3_300);
    let mut d = say(&mut l, 2, 5_000, "open the big report", &[" Open the big report."]);
    d.extend(l.codex_done("Open the big report.", 7_100));
    d.extend(l.time(8_500));
    assert_eq!(sent(&d), ["Open the big report."], "\"Stop.\" went out twice");
}

#[test]
fn a_cancelled_utterances_words_never_go_out() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "delete all my files"), 1_300);
    l.answered();
    l.cancelled(1_800);
    l.heard_by_apple(VoiceEvent::Cancelled { u: 1 }, 1_810);
    // Codex's words for it arrive after the cancel.
    l.heard_by_codex("Delete all", 2_000);
    l.codex_done("Delete all.", 2_200);
    let mut d = say(&mut l, 2, 5_000, "open the big report now please", &[" Open the big report now, please."]);
    d.extend(l.codex_done("Open the big report now, please.", 7_100));
    d.extend(l.time(8_500));
    assert_eq!(sent(&d).len(), 1);
    assert!(!sent(&d)[0].to_lowercase().contains("delete"), "cancelled words sent: {:?}", sent(&d));
}

#[test]
fn codex_lagging_by_one_word_doesnt_lose_the_last_word() {
    let mut l = up();
    // Codex's deltas stop for 300 ms before its last word.
    let d = say(&mut l, 1, 1_000, "go to the home page", &["go to the home"]);
    assert_eq!(sent(&d), [""; 0]);
    let mut d = l.time(3_300);
    d.extend(l.heard_by_codex(" page", 3_400));
    d.extend(l.time(4_300));
    assert_eq!(sent(&d), ["go to the home page"], "the last word was lost");
}

#[test]
fn listening_said_again_keeps_the_held_words() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(fin(1, "open the big report"), 1_300);
    // Glide calls start() again; the helper says it's still listening to 1.
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 1_400);
    let mut d = l.cut(2_000);
    d.extend(l.heard_by_apple(ended(1), 2_060));
    d.extend(l.time(3_500));
    assert_eq!(sent(&d), ["open the big report"], "the held Final was dropped");
}

#[test]
fn an_error_after_next_keeps_the_settling_turns_words() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "open the big report"), 1_300);
    let mut d = l.cut(2_000);
    d.extend(l.heard_by_apple(fin(1, "Open the big report."), 2_050));
    // helper's next(): attachNext fails -> error, then the detached finish ends 1.
    d.extend(l.heard_by_apple(VoiceEvent::Error { message: "Couldn't keep listening".into(), permission: false }, 2_055));
    d.extend(l.heard_by_apple(ended(1), 2_060));
    d.extend(l.time(3_500));
    assert_eq!(sent(&d), ["Open the big report."], "Apple's Final was dropped");
}


/// A short turn goes out on Apple's words while Codex hasn't ended its previous turn yet. That
/// turn's `codex_done` zeroes `owed`, so the short turn's words, which Codex says in its next
/// turn, are prepended to the turn after.
#[test]
fn codex_ending_its_previous_turn_doesnt_cancel_what_a_short_turn_is_owed() {
    let mut l = up();
    say(&mut l, 1, 1_000, "open the big report", &["open the big report"]);
    assert_eq!(sent(&l.time(3_300)), ["open the big report"], "on Codex's words, before its turn ends");
    // "Stop." goes out at once, before Codex has said it.
    assert_eq!(sent(&say(&mut l, 2, 4_000, "Stop.", &[])), ["Stop."]);
    // Only now does Codex end its first turn, then say "Stop." as a turn of its own.
    l.codex_done("Open the big report.", 6_200);
    l.heard_by_codex("Stop.", 6_300);
    l.codex_done("Stop.", 6_400);
    let mut d = say(&mut l, 3, 8_000, "open the mail app please", &[" Open the mail app please."]);
    d.extend(l.codex_done("Open the mail app please.", 10_100));
    d.extend(l.time(11_500));
    assert_eq!(sent(&d), ["Open the mail app please."], "\"Stop.\" went out twice");
}

/// The usual flush: the next turn is cut while the first still settles. `close()` takes the live
/// turn before `flush()`, so `spend` sees no live turn, uses `until = now`, and gives every Codex
/// word so far (the next turn's) to the flushed one.
#[test]
fn a_flush_on_the_next_cut_leaves_the_next_turns_codex_words_alone() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "open the big report"), 1_300);
    l.answered();
    l.cut(2_000);
    l.heard_by_apple(fin(1, "Open the big report."), 2_050);
    l.heard_by_apple(ended(1), 2_060);
    // Turn 2 starts at 2 200; Codex missed turn 1 but hears turn 2.
    l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 2_100);
    l.heard_by_apple(VoiceEvent::Level(0.05), 2_200);
    l.heard_by_apple(partial(2, "and email it to Sir Sean"), 2_500);
    l.heard_by_codex("and email it to Saoirse", 2_700);
    let mut d = l.cut(2_900);
    assert_eq!(sent(&d), ["Open the big report."], "turn 1 flushed on Apple's words");
    d = l.heard_by_apple(fin(2, "and email it to Sir Sean"), 2_950);
    d.extend(l.heard_by_apple(ended(2), 2_960));
    d.extend(l.time(3_300));
    d.extend(l.time(4_200));
    assert_eq!(sent(&d), ["and email it to Saoirse"], "turn 2's Codex words went to turn 1 ({})", source(&d));
}

/// `spend` adds to `owed` but doesn't `pay()`: Codex words already there (after the next turn's
/// start + 300 ms) stay unpaid, and the next turn gets them in front of its own.
#[test]
fn words_owed_are_paid_from_what_codex_already_said() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "open the big report"), 1_300);
    l.answered();
    l.cut(2_000);
    l.heard_by_apple(fin(1, "Open the big report."), 2_050);
    l.heard_by_apple(ended(1), 2_060);
    l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 2_100);
    l.heard_by_apple(VoiceEvent::Level(0.05), 2_200);
    l.heard_by_apple(partial(2, "and email it to Sir Sean"), 2_500);
    // Codex mishears turn 1 (lagging), then hears turn 2, all before turn 1 runs out of time.
    l.heard_by_codex("Oprah a bigger pot.", 2_700);
    l.heard_by_codex(" And email it to Saoirse", 2_900);
    assert_eq!(sent(&l.time(3_200)), ["Open the big report."], "turn 1 on Apple's words");
    l.heard_by_apple(VoiceEvent::Level(0.05), 3_250);
    let mut d = l.cut(3_300);
    d.extend(l.heard_by_apple(fin(2, "and email it to Sir Sean"), 3_350));
    d.extend(l.heard_by_apple(ended(2), 3_360));
    d.extend(l.time(3_700));
    d.extend(l.time(4_600));
    assert_eq!(sent(&d), ["And email it to Saoirse"], "turn 1's words were left for turn 2");
}

/// Delivered on one word fewer after 600 ms (the "Figma" rule), Codex's last word comes later
/// still: nothing marks it as the old turn's, and it starts the next turn.
#[test]
fn a_last_word_later_than_600_ms_doesnt_start_the_next_turn() {
    let mut l = up();
    say(&mut l, 1, 1_000, "go to the home page", &["go to the home"]);
    l.time(3_300);
    l.time(3_600);
    l.heard_by_codex(" page", 3_700);
    l.codex_done("Go to the home page.", 3_800);
    let mut d = say(&mut l, 2, 5_000, "open the mail app please", &[" Open the mail app please."]);
    d.extend(l.codex_done("Open the mail app please.", 7_100));
    d.extend(l.time(8_500));
    assert_eq!(sent(&d), ["Open the mail app please."], "\"page\" went to the next turn");
}

/// a soft debt made while the next turn already talks is never dropped (the
/// Level handler only drops them when a turn *starts* talking), so it eats that turn's first word.
#[test]
fn soft_debt_made_while_the_next_turn_talks_eats_its_first_word() {
    let mut l = up();
    // "Figma" case: Codex one word short ("fig my" -> "Figma"), its turn not ended yet.
    say(&mut l, 1, 1_000, "open the fig my file", &["Open the Figma file"]);
    // The user goes on at once, before turn 1 goes out on Codex's words (cut + 600).
    l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 3_100);
    l.heard_by_apple(VoiceEvent::Level(0.05), 3_200);
    l.time(3_300);
    let d = l.time(3_600);
    assert_eq!(sent(&d), ["Open the Figma file"], "turn 1 on Codex's words, one short");
    // Codex runs both into one turn of its own: no `codex_done` in between.
    l.heard_by_apple(partial(2, "and share it with Sam"), 3_500);
    l.heard_by_codex(" and share it with Sam.", 4_300);
    let mut d = l.cut(5_000);
    d.extend(l.heard_by_apple(fin(2, "and share it with Sam"), 5_050));
    d.extend(l.heard_by_apple(ended(2), 5_060));
    d.extend(l.codex_done("Open the Figma file and share it with Sam.", 5_100));
    d.extend(l.time(6_500));
    assert_eq!((sent(&d), source(&d)), (vec!["and share it with Sam.".into()], "codex, 100 ms".into()));
}

/// a turn that goes out on Apple's words after Codex already ended its own turn
/// for it owes words that no later `codex_done` settles before the next turn's words pay them. The
/// next turn then misses its first words, goes out on Apple's after the full wait, owes in turn,
/// and so on: Codex is never used again.
#[test]
fn debt_owed_after_codex_ended_its_turn_eats_every_next_turn() {
    let mut l = up();
    // Turn 1: Codex mishears it in fewer words and ends its turn before Apple's.
    say(&mut l, 1, 1_000, "open the big report", &["Oprah bigger pot."]);
    l.codex_done("Oprah bigger pot.", 3_070);
    let d = l.time(4_300);
    assert_eq!(source(&d), "apple: Codex heard something else");
    // Turns 2 and 3: Codex hears each right, and ends its turn before Apple's.
    let mut sources = vec![];
    for t in [5_000, 9_000] {
        let mut d = say(&mut l, t / 4_000, t, "and email it to Sam", &[" And email it to Sam."]);
        d.extend(l.codex_done("And email it to Sam.", t + 2_070));
        d.extend(l.time(t + 2_400));
        d.extend(l.time(t + 3_300));
        sources.push(source(&d));
    }
    assert_eq!(sources, ["codex, 70 ms", "codex, 70 ms"]);
}

/// the soft debt is dropped as soon as the user talks again, but Codex's late
/// last word may come just after: it is then sent again, at the start of the next turn.
#[test]
fn a_late_last_word_after_the_next_turn_starts_is_sent_twice() {
    let mut l = up();
    say(&mut l, 1, 1_000, "go to the home page", &["go to the home"]);
    l.time(3_300);
    assert_eq!(sent(&l.time(3_600)), ["go to the home"]);
    // The user goes on 100 ms later; Codex's "page" comes 200 ms after that.
    l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 3_690);
    l.heard_by_apple(VoiceEvent::Level(0.05), 3_700);
    l.heard_by_codex(" page", 3_900);
    l.codex_done("Go to the home page.", 4_000);
    l.heard_by_apple(partial(2, "open the mail app please"), 4_000);
    l.heard_by_codex(" Open the mail app please.", 5_000);
    let mut d = l.cut(5_700);
    d.extend(l.heard_by_apple(fin(2, "open the mail app please"), 5_750));
    d.extend(l.heard_by_apple(ended(2), 5_760));
    d.extend(l.codex_done("Open the mail app please.", 5_800));
    d.extend(l.time(7_500));
    assert_eq!(sent(&d), ["Open the mail app please."], "\"page\" went out twice");
}

/// Turn 1 pending; the user goes on, Apple hears turn 2's start, and Codex
/// streams it in the same Codex turn (no `codex_done` between).
fn turn_then_next(l: &mut Live, apple1: &str, codex1: &str, apple2: &str, codex2: &str) -> Vec<Do> {
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, apple1), 1_300);
    l.answered();
    l.heard_by_codex(codex1, 2_300);
    let mut d = l.cut(3_000);
    d.extend(l.heard_by_apple(fin(1, apple1), 3_050));
    d.extend(l.heard_by_apple(ended(1), 3_060));
    d.extend(l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 3_090));
    d.extend(l.heard_by_apple(VoiceEvent::Level(0.05), 3_100));
    d.extend(l.heard_by_apple(partial(2, apple2), 3_250));
    d.extend(l.heard_by_codex(codex2, 3_280));
    d.extend(l.time(3_700));
    d.extend(l.time(4_300));
    d
}

/// Codex hears turn 1 in one word fewer than Apple ("open mail" for "open the mail"). The stretch
/// that ends on turn 1's last word and the one that runs on through turn 2's "Open Safari" are both
/// one word off Apple's count; the tie goes to the larger `j`, so turn 1 takes turn 2's words.
#[test]
fn a_tie_on_count_leaves_the_next_turns_words_to_it() {
    let mut l = up();
    let d = turn_then_next(&mut l, "open the file and open the mail", " Open the file and open mail.", "open safari", " Open Safari.");
    assert_eq!(sent(&d), ["Open the file and open mail."], "turn 1 took turn 2's \"Open Safari.\"");
}

/// Codex gets the name Apple mishears at the start of turn 2 ("Saoirse" / "Sir Sean"): no word of
/// Codex's matches Apple's next first word, so `j` can only be the end, and turn 1 (6 words, room
/// 2) takes "Saoirse," along.
#[test]
fn the_next_turns_first_word_stays_there_when_apple_hears_it_differently() {
    let mut l = up();
    let d = turn_then_next(&mut l, "send the report to the team", " Send the report to the team.", "sir sean can you check it", " Saoirse,");
    assert_eq!(sent(&d), ["Send the report to the team."], "turn 1 took turn 2's first word");
}

/// Apple's helper misses the first word ("go"); Codex has it. The stretch starting on Apple's first
/// word wins over the one with Codex's real first word, so Codex's "Go" is thrown away as if left
/// over from an earlier turn.
#[test]
fn a_leading_word_only_codex_heard_is_kept() {
    let mut l = up();
    say(&mut l, 1, 1_000, "to the home page", &[" Go to the home page."]);
    let d = l.time(3_600);
    assert_eq!(sent(&d), ["Go to the home page."]);
}

/// Codex hears what's played near the mic (music, a video) while no turn is held: the call stays up
/// (sound keeps `last_talk` fresh) and its words pile up in `heard`. The next turn then runs `fit`
/// over all of them on every tick (each 20 ms audio packet): O(n²) stretches, O(n³) when the next
/// turn's first word is a common one.
#[test]
fn a_long_backlog_stays_fast() {
    let mut l = up();
    let filler = ["the", "night", "is", "young", "and", "the", "lights", "are", "bright"];
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "open safari please now"), 1_300);
    l.answered();
    // Two minutes or so of lyrics. (2 000 words: 33 s for one tick, release build.)
    let text: Vec<&str> = (0..400).map(|i| filler[i % filler.len()]).collect();
    l.codex_done(&text.join(" "), 1_400);
    l.cut(3_000);
    l.heard_by_apple(fin(1, "open safari please now"), 3_050);
    l.heard_by_apple(ended(1), 3_060);
    // Turn 2 begins with "the": every "the" in the backlog is a candidate end.
    l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 3_090);
    l.heard_by_apple(VoiceEvent::Level(0.05), 3_100);
    l.heard_by_apple(partial(2, "the next one please"), 3_250);
    let start = std::time::Instant::now();
    l.time(3_300);
    let took = start.elapsed();
    assert!(took.as_millis() < 20, "one tick took {took:?}");
}

/// Codex hears what the Mac plays (Apple's helper has that taken out): here a podcast, while the
/// user's "open the file" is lost under it. Whole, Codex's text is far longer than Apple's and was
/// turned down; `fit` now tries every tail of it, and `same_sentence` lets a 3-word sentence match
/// any 2–5 words sharing one word with it ("the market fell sharply"). That goes out as the user's.
#[test]
fn a_podcasts_words_never_go_out_as_the_users_short_sentence() {
    let mut l = up();
    let mut d = say(&mut l, 1, 1_000, "open the file", &[" And then the market fell sharply."]);
    d.extend(l.codex_done("And then the market fell sharply.", 3_070));
    d.extend(l.time(4_300));
    assert_eq!((sent(&d), source(&d)), (vec!["open the file".into()], "apple: Codex heard something else".into()));
}

/// A short turn ("Yes.") goes out on Apple's words at once; Codex's
/// "Yes." comes after and stays in `heard`. The next turn starts with a word Apple and Codex spell
/// differently ("OK" / "Okay,"): no `i > 0` starts on Apple's first word, so only `i = 0` is tried,
/// and "Yes. Okay, open the big report." passes `same_sentence` (one word over, room 2). "Yes" goes
/// out twice.
#[test]
fn a_short_turns_late_word_isnt_sent_again_when_the_next_starts_with_okay() {
    let mut l = up();
    let d = say(&mut l, 1, 1_000, "Yes.", &[]);
    assert_eq!(sent(&d), ["Yes."]);
    l.heard_by_codex("Yes.", 3_200);
    l.codex_done("Yes.", 3_300);
    let mut d = say(&mut l, 2, 5_000, "OK open the big report", &[" Okay, open the big report."]);
    d.extend(l.codex_done("Okay, open the big report.", 7_100));
    d.extend(l.time(8_500));
    assert_eq!(sent(&d), ["Okay, open the big report."], "\"Yes.\" went out twice");
}

/// Same as above with the name Codex gets right and Apple mishears as the next turn's first word.
#[test]
fn a_short_turns_late_word_isnt_sent_again_before_a_name() {
    let mut l = up();
    say(&mut l, 1, 1_000, "Thanks.", &[]);
    l.heard_by_codex("Thanks.", 3_200);
    l.codex_done("Thanks.", 3_300);
    let mut d = say(&mut l, 2, 5_000, "Sir Sean can you call me back", &[" Saoirse, can you call me back?"]);
    d.extend(l.codex_done("Saoirse, can you call me back?", 7_100));
    d.extend(l.time(8_500));
    assert_eq!(sent(&d), ["Saoirse, can you call me back?"], "\"Thanks.\" went out twice");
}

/// Two requests run together: the user goes on 100 ms after turn 1 is
/// cut, and Codex streams turn 2's words every 200 ms in the same Codex turn. Codex has all of turn
/// 1 right ("Saoirse") and `fit` finds it (it ends where turn 2's "and" starts), but `quiet` needs
/// 300 ms without any new word, and turn 2's keep coming: at 1 200 ms Apple's "Sir Sean" goes out.
#[test]
fn turn_ones_codex_words_go_out_while_codex_streams_the_next_turn() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "reply to Sir Sean on Slack"), 1_300);
    l.answered();
    let mut d = l.heard_by_codex("Reply to", 2_500);
    d.extend(l.cut(3_000));
    d.extend(l.heard_by_apple(fin(1, "reply to Sir Sean on Slack"), 3_050));
    d.extend(l.heard_by_apple(ended(1), 3_060));
    d.extend(l.heard_by_codex(" Saoirse on Slack", 3_080));
    d.extend(l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 3_090));
    d.extend(l.heard_by_apple(VoiceEvent::Level(0.05), 3_100));
    d.extend(l.heard_by_apple(partial(2, "and tell her"), 3_250));
    let mut now = 3_100;
    for w in [" and", " tell", " her", " I'm", " running", " late"] {
        now += 200;
        d.extend(l.heard_by_codex(w, now));
        d.extend(l.time(now + 100));
    }
    d.extend(l.time(4_300));
    assert_eq!(sent(&d), ["Reply to Saoirse on Slack"], "{}", source(&d));
}

/// Codex is slow once (over 1 200 ms): turn 1 goes out
/// on Apple's words and Codex's "Open the big report." comes after, left in `heard`. Turn 2 starts
/// with the name Apple mishears, so only `i = 0` is tried: turn 1's four words plus turn 2's seven
/// are too many for `same_sentence`, and Codex's "Saoirse" is thrown away for Apple's "Sir Sean".
#[test]
fn a_slow_turns_late_words_dont_cost_the_next_turn_its_name() {
    let mut l = up();
    let d = say(&mut l, 1, 1_000, "open the big report", &[]);
    assert_eq!(sent(&d), [""; 0]);
    assert_eq!(sent(&l.time(4_300)), ["open the big report"]);
    l.heard_by_codex("Open the big report.", 4_500);
    l.codex_done("Open the big report.", 4_600);
    let mut d = say(&mut l, 2, 5_000, "Sir Sean can you call me back", &[" Saoirse, can you call me back?"]);
    d.extend(l.codex_done("Saoirse, can you call me back?", 7_100));
    d.extend(l.time(8_500));
    assert_eq!(sent(&d), ["Saoirse, can you call me back?"], "{}", source(&d));
}

/// Turn 1's last word ("report") reaches Codex's stream after the user
/// began turn 2 (Codex lags), so `next_at` ends a stretch just before it. Turn 2 starts with a name
/// Apple hears differently, so no stretch ends on Apple's next first word: "open the big" and the
/// whole stream (with "Saoirse") are both one word off, and the tie goes to the shorter one. Codex
/// pauses 300 ms, the "Figma" rule (one word fewer, 600 ms) sends it: "report" is lost.
#[test]
fn turn_ones_last_word_isnt_cut_when_it_comes_after_turn_two_began() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "open the big report"), 1_300);
    l.answered();
    let mut d = l.heard_by_codex("Open the big", 2_300);
    d.extend(l.cut(3_000));
    d.extend(l.heard_by_apple(fin(1, "open the big report"), 3_050));
    d.extend(l.heard_by_apple(ended(1), 3_060));
    d.extend(l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 3_090));
    d.extend(l.heard_by_apple(VoiceEvent::Level(0.05), 3_100));
    d.extend(l.heard_by_codex(" report.", 3_300));
    d.extend(l.heard_by_apple(partial(2, "Sir Sean needs it too"), 3_350));
    d.extend(l.heard_by_codex(" Saoirse", 3_400));
    d.extend(l.time(3_700));
    d.extend(l.time(4_300));
    assert_eq!(sent(&d), ["Open the big report."], "{}", source(&d));
}

/// Codex merges two of Apple's words ("fig my" / "Figma"), so turn 1 goes out
/// on Codex's words one short (the "Figma" rule), leaving `behind` set and `unsaid = 1`. Codex has
/// in fact said all of it and ends its turn with nothing more, but nothing clears `unsaid`. For the
/// next turn `owed_end = 1`, so a start at `i = 1` counts as good as Apple's first word. Turn 2
/// starts with a name Apple hears differently, and Apple writes "five" where Codex writes "5", so
/// "call me at 5." isn't a mere tail of Apple's sentence and passes `same_sentence`: `i = 1` beats
/// `i = 0` and "Saoirse" is dropped. (Before e24dd84, `i > 0` needed Apple's first word.) The same
/// happens after a turn Codex misheard and ended ("Oprah bigger pot."): `spend` leaves `unsaid = 1`.
#[test]
fn a_figma_turn_doesnt_cost_the_next_turn_its_first_word() {
    let mut l = up();
    say(&mut l, 1, 1_000, "open the fig my file", &["Open the Figma file"]);
    l.time(3_300);
    assert_eq!(sent(&l.time(3_600)), ["Open the Figma file"]);
    l.codex_done("Open the Figma file.", 3_700);
    let mut d = say(&mut l, 2, 5_000, "Sir Sean call me at five", &[" Saoirse, call me at 5."]);
    d.extend(l.codex_done("Saoirse, call me at 5.", 7_100));
    d.extend(l.time(8_500));
    assert_eq!(sent(&d), ["Saoirse, call me at 5."], "{}", source(&d));
}

/// Turn 1 goes out one short ("go to the home"), Codex's "page" comes later.
/// `owed_end` looks for `text(0, i)` making `behind`'s sentence, but `same_sentence` turns down a
/// mere tail ("page" of "go to the home page"), so `i = 1` (exactly `unsaid`) is never a
/// candidate. With a name next, only `i = 0` fits, and "page." goes out again in front of it.
#[test]
fn a_late_last_word_isnt_sent_again_before_a_name() {
    let mut l = up();
    say(&mut l, 1, 1_000, "go to the home page", &["go to the home"]);
    l.time(3_300);
    assert_eq!(sent(&l.time(3_600)), ["go to the home"]);
    l.heard_by_codex(" page", 3_700);
    l.codex_done("Go to the home page.", 3_800);
    let mut d = say(&mut l, 2, 5_000, "Sir Sean can you call me back", &[" Saoirse, can you call me back?"]);
    d.extend(l.codex_done("Saoirse, can you call me back?", 7_100));
    d.extend(l.time(8_500));
    assert_eq!(sent(&d), ["Saoirse, can you call me back?"], "\"page\" went out twice: {}", source(&d));
}

/// The user lets go of the key as they say the last word: Apple's final misses
/// it ("reply to Sam on"), Codex (sent 700 ms more audio) has it. `ends_on_last` adds the stretch
/// ending on Apple's last word, "on", which has Apple's count exactly and beats the whole one, and
/// `quiet` holds at once since Codex has a word past it. "Reply to Sam on" goes out, "Slack" is lost.
#[test]
fn a_last_word_only_codex_heard_is_kept() {
    let mut l = up();
    let mut d = say(&mut l, 1, 1_000, "reply to Sam on", &[" Reply to Sam on Slack."]);
    d.extend(l.time(3_300));
    d.extend(l.time(4_300));
    assert_eq!(sent(&d), ["Reply to Sam on Slack."], "{}", source(&d));
}


/// One long request with a breath in it. Codex ends a turn of its own at the pause (`done`), and
/// its words for the part after it only start coming a moment after the key is let go. Until the
/// first of them, `done` still holds from the first part, and the first part alone passes
/// `same_sentence` (room is 35% of Apple's words): `all` is true at once and the request goes out
/// without its end.
#[test]
fn a_long_request_with_a_pause_keeps_its_end() {
    let mut l = up();
    let first = "can you open the quarterly sales report from last week and";
    let all = "can you open the quarterly sales report from last week and email it to Sam";
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, first), 2_500);
    l.answered();
    l.heard_by_codex(" Can you open the quarterly sales report from last week and", 3_000);
    l.codex_done("Can you open the quarterly sales report from last week and", 3_300);
    l.heard_by_apple(VoiceEvent::Level(0.05), 3_600);
    l.heard_by_apple(partial(1, all), 4_200);
    let mut d = l.cut(4_500);
    d.extend(l.heard_by_apple(fin(1, all), 4_550));
    d.extend(l.heard_by_apple(ended(1), 4_560));
    d.extend(l.heard_by_codex(" email it to Sam.", 4_900));
    d.extend(l.codex_done("email it to Sam.", 5_000));
    d.extend(l.time(6_000));
    assert_eq!(sent(&d), ["Can you open the quarterly sales report from last week and email it to Sam."], "{}", source(&d));
}

/// "open the big report … and email it": Codex ends a turn at the pause, and its words for the
/// rest come after Apple's went out (Codex slow, over 1 200 ms) and after the user began the next
/// request. `spend` now clears `behind` since `done && used > 0` (the done turn was only the first
/// half), so nothing marks "And email it." as owed: it goes out again in front of the next request.
#[test]
fn the_rest_after_a_pause_isnt_sent_again_with_the_next_request() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "open the big report"), 1_300);
    l.answered();
    l.heard_by_codex("Open the big report.", 1_800);
    l.codex_done("Open the big report.", 1_900);
    l.heard_by_apple(VoiceEvent::Level(0.05), 2_200);
    l.heard_by_apple(partial(1, "open the big report and email it"), 2_500);
    l.cut(3_000);
    l.heard_by_apple(fin(1, "open the big report and email it"), 3_050);
    l.heard_by_apple(ended(1), 3_060);
    assert_eq!(sent(&l.time(4_300)), ["open the big report and email it"]);
    // The next request begins; Codex's rest of turn 1 comes just after.
    let next = "can you ask Sir Sean to send me the slides before the meeting";
    l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 4_390);
    l.heard_by_apple(VoiceEvent::Level(0.05), 4_400);
    l.heard_by_codex(" And email it.", 4_600);
    l.codex_done("And email it.", 4_700);
    l.heard_by_apple(partial(2, next), 5_000);
    l.heard_by_apple(VoiceEvent::Level(0.05), 6_000);
    l.heard_by_codex(" Can you ask Saoirse to send me the slides before the meeting?", 6_300);
    let mut d = l.cut(6_600);
    d.extend(l.heard_by_apple(fin(2, next), 6_650));
    d.extend(l.heard_by_apple(ended(2), 6_660));
    d.extend(l.codex_done("Can you ask Saoirse to send me the slides before the meeting?", 6_700));
    d.extend(l.time(8_000));
    assert_eq!(sent(&d), ["Can you ask Saoirse to send me the slides before the meeting?"], "{}", source(&d));
}

/// Two requests in a row, the key let go as the last word of the first is said: Apple misses
/// "Slack", Codex has it, but (it lags) its "Slack" comes after the user began the next request.
/// `past` lets that word be an end again, and "reply to Sam on" (Apple's count) wins: "Slack." goes
/// with the next request instead.
#[test]
fn a_last_word_only_codex_heard_stays_with_its_turn_when_the_next_follows() {
    let mut l = up();
    l.heard_by_apple(VoiceEvent::Listening { u: 1 }, 990);
    l.heard_by_apple(VoiceEvent::Level(0.05), 1_000);
    l.heard_by_apple(partial(1, "reply to Sam on"), 1_300);
    l.answered();
    let mut d = l.heard_by_codex(" Reply to Sam on", 2_500);
    d.extend(l.cut(3_000));
    d.extend(l.heard_by_apple(fin(1, "reply to Sam on"), 3_050));
    d.extend(l.heard_by_apple(ended(1), 3_060));
    d.extend(l.heard_by_apple(VoiceEvent::Listening { u: 2 }, 3_090));
    d.extend(l.heard_by_apple(VoiceEvent::Level(0.05), 3_100));
    d.extend(l.heard_by_codex(" Slack.", 3_200));
    d.extend(l.time(3_400));
    d.extend(l.heard_by_apple(partial(2, "and tell him I'm late"), 3_500));
    d.extend(l.time(4_300));
    assert_eq!(sent(&d), ["Reply to Sam on Slack."], "{}", source(&d));
}

/// Turn 1 is slow on Codex (Apple's go out), then "Stop." goes out at once, then a request that
/// starts on a word Apple and Codex spell differently ("OK" / "Okay,"). "Stop." goes out twice.
#[test]
fn stop_after_a_slow_turn_isnt_sent_twice_before_okay() {
    let mut l = up();
    say(&mut l, 1, 1_000, "open the big report", &[]);
    assert_eq!(sent(&l.time(4_300)), ["open the big report"]);
    l.heard_by_codex("Open the big report.", 4_500);
    l.codex_done("Open the big report.", 4_600);
    assert_eq!(sent(&say(&mut l, 2, 5_000, "Stop.", &[])), ["Stop."]);
    l.heard_by_codex("Stop.", 7_300);
    l.codex_done("Stop.", 7_400);
    let mut d = say(&mut l, 3, 9_000, "OK open the mail app", &[" Okay, open the mail app."]);
    d.extend(l.codex_done("Okay, open the mail app.", 11_100));
    d.extend(l.time(12_500));
    assert_eq!(sent(&d), ["Okay, open the mail app."], "{}", source(&d));
}
