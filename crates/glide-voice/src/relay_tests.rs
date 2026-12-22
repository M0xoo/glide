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
fn keys(d: &[Do]) -> String {
    d.iter().filter_map(|d| if let Do::Keys(k) = d { Some(*k) } else { None }).collect()
}
/// The final words that went out, and whether the turn ended.
fn sent(d: &[Do]) -> (Vec<String>, bool) {
    let text = d.iter().filter_map(|d| if let Do::Emit(VoiceEvent::Final { text, .. }) = d { Some(text.clone()) } else { None }).collect();
    (text, d.iter().any(|d| matches!(d, Do::Emit(VoiceEvent::Ended { .. }))))
}

/// Claude Code up and tried, utterance 1 listening, at t = 10 000.
fn ready() -> Relay {
    let mut r = Relay::default();
    r.heard_by_apple(VoiceEvent::Listening { u: 1 }, 0);
    r.started(0);
    r.drew("❯ Try something", 100);
    assert_eq!(keys(&r.time(800)), "");
    assert_eq!(keys(&r.time(801)), TAP, "tries a recording");
    assert_eq!(keys(&r.drew("● REC · tap to send", 900)), ESC);
    assert_eq!(keys(&r.time(1_100)), CLEAR);
    r.time(1_300);
    assert_eq!(r.rec, Rec::Idle);
    r
}

/// A sentence said from t = 10 000, cut at 12 000.
fn said(r: &mut Relay, u: u64, text: &str) -> Vec<Do> {
    assert_eq!(keys(&r.heard_by_apple(VoiceEvent::Level(0.03), 10_000)), TAP);
    r.drew("● REC · tap to send", 10_100);
    r.heard_by_apple(partial(u, text), 11_000);
    r.cut(12_000)
}

#[test]
fn claudes_words_go_out_with_apples_as_the_other_reading() {
    let mut r = ready();
    assert_eq!(keys(&said(&mut r, 1, "Reply to Sir Sean on Slack")), TAP);
    r.heard_by_apple(VoiceEvent::Listening { u: 2 }, 12_010);
    assert_eq!(sent(&r.heard_by_apple(fin(1, "Reply to Sir Sean on Slack."), 12_100)), (vec![], false));
    assert_eq!(sent(&r.heard_by_apple(ended(1), 12_110)), (vec![], false), "held for Claude's");
    let d = r.heard_by_claude("Reply to Saoirse on Slack.", 12_300);
    let Some(Do::Emit(VoiceEvent::Final { u: 1, text, alts, .. })) = d.iter().find(|d| matches!(d, Do::Emit(VoiceEvent::Final { .. }))) else { panic!("{d:?}") };
    assert_eq!((text.as_str(), alts.as_slice()), ("Reply to Saoirse on Slack.", &["Reply to Sir Sean on Slack.".to_string()][..]));
    assert!(sent(&d).1);
    // The blocked prompt is put back, then emptied, and the next sentence can be recorded.
    assert_eq!(keys(&r.drew("operation blocked by hook", 12_350)), CLEAR);
    r.time(12_550);
    assert_eq!(keys(&r.heard_by_apple(VoiceEvent::Level(0.03), 14_000)), TAP);
}

#[test]
fn claudes_words_may_come_before_apple_is_done() {
    let mut r = ready();
    said(&mut r, 1, "close all the tabs");
    assert_eq!(sent(&r.heard_by_claude("Close all the tabs.", 12_200)), (vec![], false));
    r.heard_by_apple(fin(1, "close all the tabs"), 12_250);
    assert_eq!(sent(&r.heard_by_apple(ended(1), 12_260)), (vec!["Close all the tabs.".into()], true));
}

#[test]
fn short_turns_are_apples_at_once() {
    let mut r = ready();
    assert_eq!(keys(&said(&mut r, 1, "stop")), ESC);
    r.heard_by_apple(fin(1, "Stop."), 12_050);
    assert_eq!(sent(&r.heard_by_apple(ended(1), 12_060)), (vec!["Stop.".into()], true));
}

#[test]
fn without_an_answer_apples_words_go_and_after_three_it_gives_up() {
    let mut r = ready();
    for (n, at) in [(1, 10_000u64), (2, 20_000), (3, 30_000)] {
        if n > 1 {
            r.heard_by_apple(VoiceEvent::Listening { u: n }, at - 1);
        }
        assert_eq!(keys(&r.heard_by_apple(VoiceEvent::Level(0.03), at)), TAP);
        r.drew("● REC · tap to send", at + 100);
        r.heard_by_apple(partial(n, "open the big report"), at + 500);
        r.cut(at + 1_000);
        r.heard_by_apple(fin(n, "Open the big report."), at + 1_100);
        assert_eq!(sent(&r.heard_by_apple(ended(n), at + 1_110)).0.len(), 0);
        let d = r.time(at + 2_201);
        assert_eq!(sent(&d), (vec!["Open the big report.".into()], true));
        assert_eq!(d.iter().any(|d| matches!(d, Do::GiveUp(_))), n == 3);
        r.time(at + 2_400);
        r.time(at + 2_600);
    }
    assert!(r.is_off());
}

#[test]
fn a_late_answer_is_not_taken_for_the_next_turn() {
    let mut r = ready();
    said(&mut r, 1, "open the big report");
    r.heard_by_apple(ended(1), 12_100);
    r.time(13_300);
    let d = r.heard_by_claude("Open the big report.", 13_350);
    assert_eq!(sent(&d), (vec![], false));
    r.time(13_900);
    r.time(14_500);
    r.time(14_700);
    assert_eq!(r.rec, Rec::Idle);
}

#[test]
fn a_sound_without_words_closes_the_mic_again() {
    let mut r = ready();
    assert_eq!(keys(&r.heard_by_apple(VoiceEvent::Level(0.03), 10_000)), TAP);
    assert_eq!(keys(&r.time(11_400)), "");
    assert_eq!(keys(&r.time(11_600)), ESC);
    r.time(11_800);
    r.time(12_000);
    // The next one is recorded from its own start.
    assert_eq!(keys(&r.heard_by_apple(VoiceEvent::Level(0.03), 15_000)), TAP);
}

#[test]
fn quiet_never_opens_claudes_mic() {
    let mut r = ready();
    for t in 0..200 {
        assert_eq!(keys(&r.heard_by_apple(VoiceEvent::Level(0.0006), 10_000 + t * 50)), "");
    }
}

#[test]
fn speech_claude_missed_the_start_of_is_apples_as_before() {
    let mut r = ready();
    said(&mut r, 1, "open the big report");
    r.heard_by_apple(VoiceEvent::Listening { u: 2 }, 12_010);
    r.heard_by_apple(ended(1), 12_100);
    // Talking again while the last words are still on their way.
    for t in (12_700..14_000).step_by(50) {
        assert!(!keys(&r.heard_by_apple(VoiceEvent::Level(0.03), t)).contains(TAP), "{t}");
    }
    assert_eq!(r.heard_by_apple(partial(2, "and then email it"), 14_000)[0], Do::Emit(partial(2, "and then email it")));
    r.cut(14_500);
    assert_eq!(sent(&r.heard_by_apple(fin(2, "And then email it."), 14_600)).0, ["And then email it."]);
    assert!(sent(&r.heard_by_apple(ended(2), 14_610)).1);
}

#[test]
fn off_everything_passes_through() {
    let mut r = Relay::default();
    for ev in [VoiceEvent::Listening { u: 1 }, VoiceEvent::Level(0.05), partial(1, "open"), fin(1, "Open Safari now."), ended(1), VoiceEvent::Exited] {
        assert_eq!(r.heard_by_apple(ev.clone(), 10), [Do::Emit(ev)]);
        assert!(r.waits());
    }
}

#[test]
fn claude_code_dying_mid_sentence_loses_nothing() {
    let mut r = ready();
    said(&mut r, 1, "open the big report");
    r.heard_by_apple(fin(1, "Open the big report."), 12_100);
    r.heard_by_apple(ended(1), 12_110);
    assert_eq!(sent(&r.gone(12_200)), (vec!["Open the big report.".into()], true));
    // And before the cut.
    let mut r = ready();
    r.heard_by_apple(VoiceEvent::Level(0.03), 10_000);
    r.heard_by_apple(fin(1, "Open the big"), 10_500);
    r.gone(10_600);
    r.cut(11_000);
    r.heard_by_apple(fin(1, "report."), 11_100);
    assert_eq!(sent(&r.heard_by_apple(ended(1), 11_110)), (vec!["Open the big".into(), "report.".into()], true));
}

#[test]
fn held_words_show_as_they_come() {
    let mut r = ready();
    r.heard_by_apple(VoiceEvent::Level(0.03), 10_000);
    assert_eq!(r.heard_by_apple(fin(1, "Open Safari"), 10_500), [Do::Emit(partial(1, "Open Safari"))]);
    assert_eq!(r.heard_by_apple(partial(1, "and search"), 10_700), [Do::Emit(partial(1, "Open Safari and search"))]);
}

#[test]
fn asked_just_before_the_cut_claudes_words_cost_no_time() {
    let mut r = ready();
    r.heard_by_apple(VoiceEvent::Level(0.03), 10_000);
    r.drew("● REC · tap to send", 10_100);
    r.heard_by_apple(partial(1, "Ask Siobhan about the cuba needs deploy"), 11_000);
    assert_eq!(keys(&r.soon(11_800)), TAP);
    assert_eq!(keys(&r.soon(11_840)), "", "once");
    assert_eq!(sent(&r.heard_by_claude("Ask Siobhan about the Kubernetes deploy.", 12_010)), (vec![], false), "the turn isn't over");
    assert_eq!(keys(&r.cut(12_100)), "");
    assert_eq!(sent(&r.heard_by_apple(ended(1), 12_130)), (vec!["Ask Siobhan about the Kubernetes deploy.".into()], true));
}

/// As seen on a real Mac: "Open Google Chrome" was never sent, and after three like it Glide
/// gave up on Claude Code.
#[test]
fn a_dictation_left_in_the_prompt_is_sent_with_return() {
    let mut r = ready();
    said(&mut r, 1, "open google chrome");
    r.heard_by_apple(ended(1), 12_050);
    assert_eq!(keys(&r.time(12_450)), "");
    assert_eq!(keys(&r.time(12_501)), ENTER);
    assert_eq!(keys(&r.time(12_550)), "", "once");
    let d = r.heard_by_claude("Open Google Chrome.", 12_580);
    assert_eq!(sent(&d), (vec!["Open Google Chrome.".into()], true));
    assert!(d.contains(&Do::Emit(VoiceEvent::Source("claude, 580 ms".into()))));
}

#[test]
fn going_on_after_it_was_asked_keeps_every_word() {
    let mut r = ready();
    r.heard_by_apple(VoiceEvent::Level(0.03), 10_000);
    r.drew("● REC · tap to send", 10_100);
    r.heard_by_apple(partial(1, "open the big report"), 11_000);
    r.soon(11_800);
    r.heard_by_apple(VoiceEvent::Level(0.03), 11_900);
    r.heard_by_claude("Open the big report.", 12_000);
    r.heard_by_apple(partial(1, "open the big report and email it"), 12_500);
    r.cut(13_600);
    r.heard_by_apple(fin(1, "Open the big report and email it."), 13_650);
    assert_eq!(sent(&r.heard_by_apple(ended(1), 13_660)), (vec!["Open the big report and email it.".into()], true));
}

/// As seen on a real Mac: the words settle in a burst during the pause. Shown one by one, each
/// looked like a new word, and every request went out a second late.
#[test]
fn words_settling_in_pieces_never_look_like_more_being_said() {
    let mut r = ready();
    r.heard_by_apple(VoiceEvent::Level(0.03), 10_000);
    r.heard_by_apple(partial(1, "Close all Chrome tabs except the Jira board."), 11_000);
    let mut settled = vec![];
    for piece in ["Close all Chrome", " tabs except", " the", " Jira board."] {
        for d in r.heard_by_apple(fin(1, piece), 12_300) {
            if let Do::Emit(VoiceEvent::Partial { text, .. }) = d {
                settled.push(text);
            }
        }
    }
    assert_eq!(settled, vec!["Close all Chrome tabs except the Jira board."; 4]);
}

#[test]
fn trusts_its_own_folder_and_only_presses_return_on_yes() {
    let mut r = Relay::default();
    r.started(0);
    assert_eq!(keys(&r.drew(" ❯ No, exit\r\n   Yes, I trust this folder", 100)), "", "still drawing");
    assert_eq!(keys(&r.time(800)), DOWN);
    r.drew("   No, exit\r\n ❯ Yes, I trust this folder", 850);
    // Drawn again from the start, back on No.
    r.drew(" ❯ No, exit\r\n   Yes, I trust this folder", 900);
    assert_eq!(keys(&r.time(1_600)), DOWN);
    r.drew("   No, exit\r\n ❯ Yes, I trust this folder", 1_650);
    assert_eq!(keys(&r.time(2_300)), ENTER);
    r.drew("❯ Try something", 2_500);
    r.time(3_200);
    assert_eq!(r.rec, Rec::Up);
    // With the mic off there's nothing to try it on.
    assert!(r.waits());
}

#[test]
fn no_dictation_on_this_account_gives_up_quietly() {
    let mut r = Relay::default();
    r.heard_by_apple(VoiceEvent::Listening { u: 1 }, 0);
    r.started(0);
    r.drew("❯", 100);
    r.time(800);
    r.drew("Voice mode needs a Claude.ai account", 900);
    assert!(matches!(r.time(3_500)[..], [Do::GiveUp(_)]));
}

#[test]
fn only_the_same_sentence_counts() {
    assert!(same_sentence("Reply to Sir Sean Slack and tell her the figma file is ready", "Reply to Saoirse on Slack and tell her the Figma file is ready."));
    assert!(same_sentence("set a timer for twenty five minutes", "Set a timer for 25 minutes."));
    assert!(same_sentence("email it to Machilzad", "Email it to Mokhles."));
    assert!(!same_sentence("open chrome and search flights", "Chrome and search flights."), "lost its start");
    assert!(!same_sentence("turn that down a bit", "and in other news tonight the minister said turn that down a bit that the talks would go on"));
    assert!(!same_sentence("open the big report", "thanks for watching"));
    assert!(!same_sentence("open the report", ""));
}

/// As seen on a real Mac: "Go to the home page." went out three times, for three different things
/// said. It was left in the prompt, so Space started no recording, and Return sent it again.
#[test]
fn what_was_said_before_never_goes_out_again() {
    let mut r = ready();
    // Space typed a space: nothing says it's recording.
    r.heard_by_apple(VoiceEvent::Level(0.03), 10_000);
    r.heard_by_apple(partial(1, "go back to wisp"), 11_000);
    assert_eq!(keys(&r.cut(12_000)), ESC, "neither sent nor waited for");
    r.heard_by_apple(fin(1, "Go back to wisp."), 12_050);
    let d = r.heard_by_apple(ended(1), 12_060);
    assert_eq!(sent(&d), (vec!["Go back to wisp.".into()], true));
    assert!(d.contains(&Do::Emit(VoiceEvent::Source("apple: Claude wasn't recording".into()))));
    // The prompt is emptied, so the next one is recorded.
    assert_eq!(keys(&r.time(12_200)), CLEAR);
    r.time(12_400);
    assert_eq!(r.rec, Rec::Idle);
}

#[test]
fn a_return_that_crossed_its_own_sending_empties_the_prompt_twice() {
    let mut r = ready();
    said(&mut r, 1, "go to the home page");
    r.heard_by_apple(ended(1), 12_100);
    assert_eq!(keys(&r.time(12_501)), ENTER);
    r.heard_by_claude("Go to the home page.", 12_510);
    assert_eq!(keys(&r.drew("operation blocked by hook", 12_550)), CLEAR);
    // Sent a second time: not an answer to anything.
    assert_eq!(sent(&r.heard_by_claude("Go to the home page.", 12_600)), (vec![], false));
    r.drew("operation blocked by hook", 12_650);
    r.time(13_200);
    r.time(13_400);
    assert_eq!(r.rec, Rec::Idle);
}

#[test]
fn a_first_word_claude_missed_is_put_back() {
    let with = |a: &str, c: &str| with_its_start(a, c.into());
    assert_eq!(with("Go to my homepage in X. Without the Mutop, please.", "to my home page in X without a new tab, please."), "Go to my home page in X without a new tab, please.");
    assert_eq!(with("Don't open the fig my file", "open the Figma file."), "Don't open the Figma file.");
    assert_eq!(with("Go to the home page", "Go to the home page."), "Go to the home page.");
    assert_eq!(with("#ah Greek and remove.", "click and remove"), "click and remove");
    assert_eq!(with("stop", "stop"), "stop");
}

#[test]
fn listening_said_again_keeps_the_held_words() {
    let mut r = ready();
    assert_eq!(keys(&r.heard_by_apple(VoiceEvent::Level(0.03), 10_000)), TAP);
    r.drew("● REC · tap to send", 10_100);
    r.heard_by_apple(partial(1, "close all the tabs"), 11_000);
    r.heard_by_apple(VoiceEvent::Listening { u: 1 }, 11_100);
    r.cut(12_000);
    r.heard_by_apple(fin(1, "close all the tabs"), 12_050);
    let mut d = r.heard_by_apple(ended(1), 12_060);
    d.extend(r.time(20_000));
    assert_eq!(sent(&d).0, ["close all the tabs"], "the held words were dropped");
}

#[test]
fn an_error_while_settling_keeps_apples_words() {
    let mut r = ready();
    said(&mut r, 1, "close all the tabs");
    r.heard_by_apple(fin(1, "Close all the tabs."), 12_050);
    let mut d = r.heard_by_apple(VoiceEvent::Error { message: "Couldn't keep listening".into(), permission: false }, 12_055);
    d.extend(r.heard_by_apple(ended(1), 12_060));
    d.extend(r.time(20_000));
    assert_eq!(sent(&d), (vec!["Close all the tabs.".into()], true));
}

/// What Apple and Claude had, as they had it, for "Open chess.com, then start a new game": the first
/// word is Apple's, the rest Claude's.
#[test]
fn the_words_so_far_are_claudes_with_its_clipped_start_back() {
    let mut r = ready();
    assert_eq!(keys(&r.heard_by_apple(VoiceEvent::Level(0.03), 10_000)), TAP);
    r.drew("● REC · tap to send", 10_100);
    let guess = |d: Vec<Do>| d.into_iter().rev().find_map(|d| if let Do::Emit(VoiceEvent::Partial { text, .. }) = d { Some(text) } else { None });
    assert_eq!(guess(r.heard_by_apple(partial(1, "Open"), 10_930)).as_deref(), Some("Open"));
    assert_eq!(guess(r.heard_by_apple(partial(1, "Open che.com"), 11_820)).as_deref(), Some("Open che.com"));
    let d = r.shows("chess.com.", 12_140);
    assert!(d.contains(&Do::Emit(VoiceEvent::Early { u: 1, text: String::new() })), "the quicker ear's guess goes: {d:?}");
    assert_eq!(guess(d).as_deref(), Some("Open chess.com"));
    assert!(r.heard_by_apple(VoiceEvent::Early { u: 1, text: "Open chef.com then".into() }, 12_200).is_empty());
    assert_eq!(guess(r.shows("chess.com. Then", 13_230)).as_deref(), Some("Open chess.com. Then"));
    r.heard_by_apple(partial(1, "Open che.com then start a new game"), 14_730);
    assert_eq!(guess(r.shows("chess.com. Then start a new game.", 15_040)).as_deref(), Some("Open chess.com. Then start a new game"));
}

#[test]
fn a_video_claude_hears_is_not_what_the_user_says() {
    let mut r = ready();
    r.heard_by_apple(VoiceEvent::Level(0.03), 10_000);
    r.drew("● REC · tap to send", 10_100);
    assert!(r.shows("welcome back everyone, open the box", 11_000).iter().all(|d| !matches!(d, Do::Emit(VoiceEvent::Partial { .. }))), "they said nothing");
    let d = r.heard_by_apple(partial(1, "Open Notes"), 11_500);
    assert!(d.contains(&Do::Emit(partial(1, "Open Notes"))), "{d:?}");
}

#[test]
fn when_claude_stops_keeping_up_apples_words_go_on() {
    let mut r = ready();
    r.heard_by_apple(VoiceEvent::Level(0.03), 10_000);
    r.drew("● REC · tap to send", 10_100);
    r.heard_by_apple(partial(1, "Go to"), 10_500);
    r.shows("Go to X", 11_000);
    let d = r.heard_by_apple(partial(1, "Go to X and then make a new folder"), 13_000);
    assert!(d.contains(&Do::Emit(partial(1, "Go to X and then make a new folder"))), "{d:?}");
}

/// Utterance 1, Claude recording it (or not yet: `rec`).
fn talking(rec: bool) -> Relay {
    let mut r = ready();
    r.heard_by_apple(VoiceEvent::Level(0.03), 10_000);
    if rec {
        r.drew("● REC · tap to send", 10_100);
    }
    r
}
/// The words so far that went out last.
fn live(d: &[Do]) -> Option<&str> {
    d.iter().rev().find_map(|d| if let Do::Emit(VoiceEvent::Partial { text, .. }) = d { Some(text.as_str()) } else { None })
}

#[test]
fn text_left_in_the_prompt_is_not_what_they_say_now() {
    // The words of the turn before are still there, so it isn't recording.
    let mut r = talking(false);
    r.shows("Close all the tabs", 10_200);
    assert_eq!(live(&r.heard_by_apple(partial(1, "Open Notes"), 10_900)), Some("Open Notes"));
}

#[test]
fn a_few_words_of_a_video_dont_replace_the_users() {
    let mut r = talking(true);
    r.shows("Go to Netflix", 10_900);
    assert_eq!(live(&r.heard_by_apple(partial(1, "What time is it"), 11_000)), Some("What time is it"));
}

#[test]
fn a_compound_apple_splits_doesnt_double_the_last_word() {
    let mut r = talking(true);
    r.heard_by_apple(partial(1, "Open base camp and write hello"), 11_000);
    let d = r.shows("Open Basecamp and write hello", 11_100);
    assert_eq!(live(&d), Some("Open Basecamp and write hello"));
    r.soon(11_500);
    // Nothing more was said: Apple settles the same words.
    let d = r.heard_by_apple(fin(1, "Open base camp and write hello"), 11_600);
    assert_eq!(live(&d), Some("Open Basecamp and write hello"));
}

#[test]
fn apples_tail_doesnt_repeat_words_claude_has() {
    let mut r = talking(true);
    r.shows("Go to chess.com then", 11_000);
    let d = r.heard_by_apple(partial(1, "Go to chess dot com then start a new game now"), 13_000);
    assert_eq!(live(&d), Some("Go to chess.com then start a new game now"));
}

#[test]
fn the_words_dont_go_back_while_apple_catches_up() {
    let mut r = talking(true);
    r.heard_by_apple(partial(1, "Open"), 10_900);
    assert_eq!(live(&r.shows("Open chess.com and go", 11_500)), Some("Open chess.com and go"));
    let d = r.shows("Open chess.com and go to", 11_700);
    assert!(live(&d).is_none_or(|t| t.starts_with("Open chess.com and go")), "one word more, and it's {:?}", live(&d));
}

#[test]
fn a_clipped_dont_isnt_lost_when_claude_mishears_the_next_word() {
    let mut r = talking(true);
    r.shows("Goto my inbox and", 11_000);
    let d = r.heard_by_apple(partial(1, "Don't go to my inbox and"), 11_100);
    assert!(live(&d).is_some_and(|t| t.starts_with("Don't")), "{:?}", live(&d));
}

#[test]
fn a_video_doesnt_silence_the_quicker_ear() {
    let mut r = talking(true);
    r.shows("welcome back everyone, open the box", 10_500);
    r.heard_by_apple(partial(1, "Open"), 10_900);
    let early = VoiceEvent::Early { u: 1, text: "Open Notes and".into() };
    assert!(r.heard_by_apple(early, 11_000).iter().any(|d| matches!(d, Do::Emit(VoiceEvent::Early { .. }))), "Claude's words aren't used, and the early ones are dropped for them");
}

// ---- Review of the fixes: each fails on the working tree over acc633f. ----

#[test]
fn a_last_word_apple_misheard_isnt_added_again() {
    for (claude, apple) in [("Go to X", "Go to ex"), ("Open Notes and write bye", "Open Notes and write goodbye"), ("How much is 5 + 90", "How much is five plus ninety")] {
        let mut r = talking(true);
        r.heard_by_apple(partial(1, apple), 11_000);
        assert_eq!(live(&r.shows(claude, 11_100)), Some(claude));
        r.soon(11_500);
        // Nothing more was said: Apple settles the same words.
        assert_eq!(live(&r.heard_by_apple(fin(1, apple), 11_600)), Some(claude));
    }
}

#[test]
fn one_word_of_claudes_doesnt_lose_the_two_before_it() {
    let mut r = talking(true);
    r.heard_by_apple(partial(1, "Don't open Slack"), 11_000);
    let d = r.shows("Slack", 11_100);
    assert!(live(&d).is_none_or(|t| t.starts_with("Don't open")), "{:?}", live(&d));
}

#[test]
fn a_few_words_of_a_video_dont_start_a_longer_sentence() {
    for (video, said) in [("Go to Reddit", "What time is it"), ("Go to Netflix", "How do I get to the airport from here")] {
        let mut r = talking(true);
        r.shows(video, 10_900);
        assert_eq!(live(&r.heard_by_apple(partial(1, said), 11_000)), Some(said));
    }
}

#[test]
fn claudes_words_dont_go_as_either_side_grows() {
    // As the two had it (docs/chunking.md): "open chess.com and go to my Gmail".
    let mut r = talking(true);
    r.heard_by_apple(partial(1, "You and"), 10_900);
    assert_eq!(live(&r.shows("Open chess.com and go to", 11_500)), Some("Open chess.com and go to"));
    let d = r.shows("Open chess.com and go to my", 11_700);
    assert!(live(&d).is_none_or(|t| t.starts_with("Open chess.com and go to")), "one word more of Claude's, and it's {:?}", live(&d));
}

#[test]
fn a_long_dictation_is_quick() {
    let all: Vec<String> = (0..500).map(|i| ["please", "write", "about", "seven", "folders"][i % 5].to_string() + &(i * 7919 % 1000).to_string()).collect();
    let time = |apple: &str, claude: &str| {
        let mut r = talking(true);
        r.shows(&all[..3].join(" "), 10_500);
        r.heard_by_apple(partial(1, apple), 11_000);
        let began = std::time::Instant::now();
        r.shows(claude, 11_100);
        began.elapsed().as_millis()
    };
    let (even, ahead, video) = (time(&all.join(" "), &all.join(" ")), time(&all[..350].join(" "), &all.join(" ")), time(&all[350..].join(" "), &all[..340].join(" ")));
    println!("one redraw, 500 words: even {even} ms, Claude ahead {ahead} ms, something else {video} ms");
    assert!(even.max(ahead).max(video) < 400, "even {even} ms, Claude ahead {ahead} ms, something else {video} ms");
}

#[test]
fn apples_misheard_site_doesnt_come_back() {
    // As the two really differ.
    let mut r = talking(true);
    r.heard_by_apple(partial(1, "Open che.com then"), 11_000);
    assert_eq!(live(&r.shows("chess.com. Then", 11_100)), Some("Open chess.com. Then"));
    assert_eq!(live(&r.shows("chess.com. Then start", 11_300)), Some("Open chess.com. Then start"));
}

// ---- Last review of the live words: each fails on the working tree over acc633f. ----

#[test]
fn a_name_alone_isnt_all_they_said() {
    let got: Vec<_> = [("Can you close Slack", "Slack"), ("Okay so please don't open Slack", "Slack")]
        .into_iter()
        .filter_map(|(apple, claude)| {
            let mut r = talking(true);
            r.heard_by_apple(partial(1, apple), 11_000);
            let d = r.shows(claude, 11_100);
            live(&d).filter(|t| !t.starts_with(&apple[..7])).map(|t| format!("{apple:?} became {t:?}"))
        })
        .collect();
    assert!(got.is_empty(), "{got:#?}");
}

#[test]
fn a_video_with_the_same_small_words_isnt_the_user() {
    let mut r = talking(true);
    r.heard_by_apple(partial(1, "Go to my calendar and add a meeting"), 11_000);
    let d = r.shows("Now go to Netflix and subscribe", 11_100);
    assert!(live(&d).is_none_or(|t| t.starts_with("Go to my calendar")), "{:?}", live(&d));
}

#[test]
fn what_they_add_isnt_lost_when_claude_writes_more_words() {
    let mut r = talking(true);
    r.heard_by_apple(partial(1, "Login to my email and setup a call"), 11_000);
    r.shows("Log in to my e-mail and set up a call", 11_100);
    r.soon(11_500);
    // They go on after Claude's recording ended.
    let d = r.heard_by_apple(partial(1, "Login to my email and setup a call with Tom"), 12_400);
    assert!(live(&d).is_some_and(|t| t.ends_with("with Tom")), "{:?}", live(&d));
}

#[test]
fn an_address_or_a_sum_isnt_said_twice() {
    let got: Vec<_> = [("Go to X.com", "Go to ex dot com"), ("How much is 5+90", "How much is five plus ninety")]
        .into_iter()
        .filter_map(|(claude, apple)| {
            let mut r = talking(true);
            r.heard_by_apple(partial(1, apple), 11_000);
            r.shows(claude, 11_100);
            r.soon(11_500);
            // Nothing more was said.
            let d = r.heard_by_apple(fin(1, apple), 11_600);
            live(&d).filter(|t| *t != claude).map(|t| format!("{claude:?} became {t:?}"))
        })
        .collect();
    assert!(got.is_empty(), "{got:#?}");
}

#[test]
fn a_misheard_name_doesnt_go_back_and_forth() {
    // As the two really differ.
    let mut r = talking(true);
    r.heard_by_apple(partial(1, "Go back to Slack"), 11_000);
    assert_eq!(live(&r.shows("back to Slick", 11_100)), Some("Go back to Slick"));
    assert_eq!(live(&r.shows("back to Slick and", 11_300)), Some("Go back to Slick and"));
}

#[test]
fn what_they_add_after_a_misheard_name_isnt_lost() {
    let got: Vec<_> = [("Go to my Gmail", "Go to my Chimney", "and reply"), ("Open Notes and text Sean", "Open Notes and text Shawn", "right now")]
        .into_iter()
        .filter_map(|(claude, apple, more)| {
            let mut r = talking(true);
            r.heard_by_apple(partial(1, apple), 11_000);
            assert_eq!(live(&r.shows(claude, 11_100)), Some(claude));
            r.soon(11_500);
            // They go on after Claude's recording ended.
            let d = r.heard_by_apple(partial(1, &format!("{apple} {more}")), 12_400);
            live(&d).filter(|t| !t.ends_with(more)).map(|t| format!("{more:?} isn't in {t:?}"))
        })
        .collect();
    assert!(got.is_empty(), "{got:#?}");
}

#[test]
fn the_accent_example_keeps_claudes_words() {
    // docs/chunking.md, three words before its end.
    let mut r = talking(true);
    r.heard_by_apple(partial(1, "You and"), 10_500);
    r.shows("Open chess.com", 10_600);
    r.shows("Open chess.com and go", 11_000);
    let d = r.heard_by_apple(partial(1, "You and us, at jess dot com and go"), 11_100);
    assert!(live(&d).is_some_and(|t| t.starts_with("Open chess.com and go")), "{:?}", live(&d));
}
