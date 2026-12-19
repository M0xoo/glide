//! Voice input. Hold Right ⌥ to talk (push-to-talk), or turn the mic on from the panel
//! (hands-free, the default: the mic stays open and each finished thought is sent).
//!
//! Hands-free, when a turn is over is decided by [`glide_core::turn_ends_after_ms`]: a short
//! pause after a finished sentence or a quick command, a long one after words that trail off
//! ("and", "to the", "um"), so a pause mid-thought doesn't send half an instruction. The mic
//! never closes between turns: the next words go straight to a fresh, warm recognizer while
//! the last turn's words settle, so nothing is clipped at the start of what's said next. Speech takes the same route as typing, so it
//! can stop, correct, add to or replace what Glide is doing mid-task.
//!
//! While the user is talking, Glide holds its next screen action until they finish (barge-in):
//! it never clicks on something they are in the middle of telling it not to.
//!
//! Quiet by design: the words show only in the panel's own input as they come; nothing is
//! echoed on the stage, and there's no "listening…/sent" chatter. The panel's dot is the meter.

use crate::inner::Inner;
use crate::route;
use crate::state::{Early, PendingPause, State, Talk};
use glide_core::{FeedKind, VoiceState};
use glide_voice::apple::AppleSpeech;
use glide_voice::{Loudness, Mic, VoiceEvent};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

/// A hold shorter than this with no words is a tap, not speech: dropped.
const TAP: Duration = Duration::from_millis(250);
/// Sound within this long counts as the user still talking (and holds Glide's next action).
const SPEAKING_MS: u64 = 600;
/// Input louder than this (RMS) counts as the user talking.
const LOUD: f32 = 0.012;
/// Hands-free, words count as the user's only if they were said at the Mac: loud for at least
/// this share of their audio, or with a moment at least [`NEAR_PEAK`] loud. Measured (e2e
/// `calibrate` and the room cases): a person at a MacBook 0.48–0.59 of the time loud, peaks
/// 0.03–0.09; a TV across the room, 19 segments, at most 0.32 and 0.029, even when the
/// recognizer makes out its words. Push-to-talk is never filtered: holding the key says it's
/// for Glide.
const NEAR: f32 = 0.4;
const NEAR_PEAK: f32 = 0.05;
/// Hands-free, once the person at the Mac has been heard: words, and sound, under this share
/// of their peak are someone else's. Measured: the person leaning back 0.35 of their normal
/// peak; a TV across the room, word by word, at most 0.22 of the person's.
const FAR_SHARE: f32 = 0.25;
/// How fast the person's measured loudness is forgotten (half-life): they may move away.
const SPEAKER_HALF_LIFE_MS: f32 = 20_000.0;
/// The most the person's loudness is taken to be: the loudest normal voice measured at the Mac
/// (peaks 0.03–0.09). A shout ("Stop!") is louder, but says nothing about how they usually
/// sound; measured against it, their next normal words would read as far.
const SPEAKER_PEAK_MAX: f32 = 0.1;
/// Hands-free, sound without words of the user's holds Glide's next action this long at most:
/// enough to cover the moment before the first words are recognized, not a TV talking on.
const SOUND_ONLY_MS: u64 = 1_500;
/// The longest Glide holds an action for someone talking.
const MAX_HOLD: Duration = Duration::from_secs(8);
/// …or this long, while the turn whose first sentence went early is still being said.
const MAX_HOLD_AFTER_EARLY: Duration = Duration::from_secs(30);

/// Short words people say to Glide that a recognizer tends to turn into something else
/// ("down arrow" → "Down, Hero"): given as hints so it hears them.
const SAID_TO_GLIDE: &[&str] = &["up", "down", "left", "right", "up arrow", "down arrow", "left arrow", "right arrow", "keep going", "finish it", "stop", "continue"];

/// Start the recognizer (in the background; it reports when ready).
pub fn start(inner: &Arc<Inner>) {
    // Tests on a simulated desktop: no speech helper, so the mic is never touched.
    if std::env::var("GLIDE_VOICE").is_ok_and(|v| v == "off") {
        inner.update(|s| s.voice.state = VoiceState::Unavailable("Voice is off (GLIDE_VOICE=off).".into()));
        return;
    }
    match AppleSpeech::spawn() {
        Ok((rec, events)) => {
            let _ = inner.voice.set(Arc::new(rec));
            let pump = inner.clone();
            std::thread::Builder::new().name("glide-voice-events".into()).spawn(move || run(&pump, &events)).expect("spawn voice pump");
            let ticker = inner.clone();
            std::thread::Builder::new().name("glide-voice-endpoint".into()).spawn(move || endpoint(&ticker)).expect("spawn voice endpoint");
        }
        Err(e) => inner.update(|s| s.voice.state = VoiceState::Unavailable(e)),
    }
}

/// The push-to-talk key went down or up.
pub fn talk_key(inner: &Arc<Inner>, down: bool) {
    let Some(rec) = inner.voice.get() else { return };
    if down {
        let open = inner.update(|s| {
            if s.talk != Talk::Idle || matches!(s.voice.state, VoiceState::Unavailable(_)) {
                return false;
            }
            s.talk = Talk::Held { since: std::time::Instant::now() };
            begin(s);
            true
        });
        if open {
            rec.start();
        }
        return;
    }
    let tap = inner.update(|s| {
        let Talk::Held { since } = s.talk else { return None };
        s.talk = Talk::Idle;
        let tap = since.elapsed() < TAP && s.transcript.is_empty();
        s.voice.state = if tap { VoiceState::Off } else { VoiceState::Finishing };
        Some(tap)
    });
    match tap {
        Some(true) => rec.cancel(),
        Some(false) => rec.stop(),
        None => {}
    }
}

/// A key was typed. With the talk key held that's a ⌥-shortcut, not speech: drop it.
pub fn typed(inner: &Arc<Inner>) {
    let Some(rec) = inner.voice.get() else { return };
    let chord = inner.update(|s| {
        if !matches!(s.talk, Talk::Held { .. }) {
            return false;
        }
        s.talk = Talk::Idle;
        s.voice.state = VoiceState::Off;
        true
    });
    if chord {
        rec.cancel();
    }
}

/// The panel's mic button: hands-free on, or off (sending what was said so far). The choice
/// is remembered for the next launch.
pub fn toggle_hands_free(inner: &Arc<Inner>) {
    if inner.read(|s| s.voice.mic_blocked) {
        open_mic_settings();
        return;
    }
    let on = inner.read(|s| s.talk != Talk::HandsFree);
    set_hands_free(inner, on);
    remember(inner, on);
}

fn remember(inner: &Inner, on: bool) {
    let mut settings = inner.settings.write().unwrap_or_else(|p| p.into_inner());
    if settings.voice != on {
        settings.voice = on;
        let _ = settings.save(&inner.support_dir.join("settings.json"));
    }
}

fn set_hands_free(inner: &Arc<Inner>, on: bool) {
    let Some(rec) = inner.voice.get() else { return };
    enum Do {
        Start,
        Stop,
        Nothing,
    }
    let what = inner.update(|s| match s.talk {
        Talk::HandsFree if !on => {
            s.talk = Talk::Idle;
            s.voice.hands_free = false;
            if s.transcript.is_empty() {
                s.voice.state = VoiceState::Off;
            } else {
                s.voice.state = VoiceState::Finishing;
            }
            Do::Stop
        }
        Talk::Idle if on && !matches!(s.voice.state, VoiceState::Unavailable(_)) => {
            s.talk = Talk::HandsFree;
            s.voice.hands_free = true;
            begin(s);
            Do::Start
        }
        _ => Do::Nothing,
    });
    match what {
        Do::Start => rec.start(),
        Do::Stop => rec.stop(),
        Do::Nothing => {}
    }
}

/// Is the user talking to Glide right now (so its next action should wait)? Hands-free, that
/// starts with the first sound, before any word is recognized, and lasts until their words
/// have been handed over.
pub fn user_talking(s: &State, now_ms: u64) -> bool {
    matches!(s.talk, Talk::Held { .. })
        || s.voice.state == VoiceState::Finishing
        || (s.talk == Talk::HandsFree
            && (!s.transcript.is_empty()
                || !s.closing.is_empty()
                || (now_ms.saturating_sub(s.last_loud_ms) < SPEAKING_MS && now_ms.saturating_sub(s.loud_since_ms) < SOUND_ONLY_MS)))
}

/// Hold a screen action while the user talks, so their words land first (up to a few seconds).
pub fn wait_until_quiet(inner: &Inner) {
    let started = std::time::Instant::now();
    // Part of what they're saying already went to the agent: the rest must land before it acts.
    let most = |s: &State| if s.sent_early.iter().any(|e| Some(e.u) == s.utt) { MAX_HOLD_AFTER_EARLY } else { MAX_HOLD };
    while inner.read(|s| user_talking(s, inner.now_ms()) && started.elapsed() < most(s)) {
        std::thread::sleep(Duration::from_millis(40));
    }
}

pub fn open_mic_settings() {
    let _ = std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone").spawn();
}

fn begin(s: &mut State) {
    // Talking again before the last words settled: they still go, as their own turn.
    let unsent = std::mem::take(&mut s.transcript);
    if !unsent.is_empty() {
        // What went early of them counts from where they start in the closing turn.
        let before = s.closing.pieces();
        if let Some(e) = s.sent_early.iter_mut().find(|e| Some(e.u) == s.utt) {
            e.from += before;
        }
        s.closing.append(unsent);
    }
    s.utt = None;
    s.opened_hands_free = s.talk == Talk::HandsFree;
    s.voice.state = VoiceState::Listening;
    s.voice.text.clear();
    s.voice.level = 0.0;
}

fn run(inner: &Arc<Inner>, events: &Receiver<VoiceEvent>) {
    while let Ok(ev) = events.recv() {
        on_event(inner, ev);
    }
}

fn on_event(inner: &Arc<Inner>, ev: VoiceEvent) {
    let now = inner.now_ms();
    if let Some(t) = &inner.trace {
        match &ev {
            VoiceEvent::Partial { text, .. } => t.voice("partial", Some(text), None),
            VoiceEvent::Final { text, alts, .. } => t.voice("final", Some(&[text.as_str()].into_iter().chain(alts.iter().map(String::as_str)).collect::<Vec<_>>().join(" | ")), None),
            VoiceEvent::Ended { finalize_ms, .. } => t.voice("ended", None, Some(*finalize_ms)),
            VoiceEvent::Ready { .. } => t.voice("ready", None, None),
            VoiceEvent::Injected { playing } => t.voice(if *playing { "injecting" } else { "injected" }, None, None),
            _ => {}
        }
    }
    match ev {
        VoiceEvent::Ready { .. } => {
            // App names are what people say that a recognizer gets wrong ("text edit").
            if let Some(rec) = inner.voice.get() {
                let mut words = glide_desktop::apps::app_names();
                words.extend(SAID_TO_GLIDE.iter().map(|w| w.to_string()));
                rec.set_context(&words);
            }
            inner.update(|s| {
                if matches!(s.voice.state, VoiceState::Unavailable(_)) {
                    s.voice.state = VoiceState::Off;
                }
            });
            // Voice is on from launch unless the user turned it off.
            if inner.settings().voice && inner.read(|s| s.talk == Talk::Idle && !s.voice.mic_blocked) {
                set_hands_free(inner, true);
            }
        }
        VoiceEvent::Permission(mic) => inner.update(|s| s.voice.mic_blocked = mic == Mic::Denied),
        VoiceEvent::Level(rms) => {
            inner.update(|s| level(s, rms, now));
            read_screen_if_stale(inner);
        }
        VoiceEvent::Listening { u } => inner.update(|s| s.utt = Some(u)),
        // Words of the live utterance show as they come; a closed turn's last words join it.
        VoiceEvent::Partial { u, text, loudness } => inner.update(|s| {
            if overheard(s, loudness) {
                drop_guess(s, u);
            } else {
                if let Some(l) = loudness {
                    heard_partial(s, l, now);
                }
                words(s, u, &text, false);
            }
        }),
        VoiceEvent::Final { u, text, loudness, alts, words: pieces } => {
            let dropped = inner.update(|s| {
                if overheard(s, loudness) {
                    drop_guess(s, u);
                    return None;
                }
                match near_part(s, &text, &pieces, now) {
                    None => {
                        drop_guess(s, u);
                        Some(text.clone())
                    }
                    Some(kept) if kept.trim() == text.trim() => {
                        settled(s, u, &text, &alts);
                        None
                    }
                    // Its other readings are of the whole, room and all: not of what's kept.
                    Some(kept) => {
                        settled(s, u, &kept, &[]);
                        Some(format!("{text} → {kept}"))
                    }
                }
            });
            if let (Some(t), Some(what)) = (&inner.trace, dropped) {
                t.voice("far", Some(&what), None);
            }
            send_early(inner, u);
        }
        VoiceEvent::Ended { u, .. } => {
            if inner.read(|s| s.utt == Some(u)) {
                finished(inner);
            } else {
                turn_settled(inner);
            }
        }
        VoiceEvent::Cancelled { .. } => {
            let again = inner.update(|s| {
                s.transcript = Default::default();
                // Only the cancelled utterance's: a turn still settling keeps what went of it.
                let live = s.utt;
                s.sent_early.retain(|e| Some(e.u) != live);
                s.utt = None;
                s.voice.text.clear();
                s.voice.level = 0.0;
                after_utterance(s)
            });
            if again {
                restart(inner);
            }
        }
        VoiceEvent::Error { message, permission } => {
            // Leave nothing half-open: the helper drops its utterance and closes the mic.
            if let Some(rec) = inner.voice.get() {
                rec.cancel();
            }
            inner.update(|s| {
            s.talk = Talk::Idle;
            s.utt = None;
            s.transcript = Default::default();
            s.closing = Default::default();
            s.sent_early.clear();
            s.voice.hands_free = false;
            s.voice.state = VoiceState::Off;
            s.voice.text.clear();
            s.voice.mic_blocked |= permission;
            s.feed.push(FeedKind::Error, message);
            });
        }
        VoiceEvent::Exited => inner.update(|s| {
            s.talk = Talk::Idle;
            s.sent_early.clear();
            s.voice = glide_core::VoiceView { state: VoiceState::Unavailable("Voice input stopped.".into()), ..Default::default() };
        }),
        VoiceEvent::Status(_) | VoiceEvent::Injected { .. } => {}
    }
}

/// Settled words from utterance `u`, with the recognizer's other readings of them.
fn settled(s: &mut State, u: u64, text: &str, alts: &[String]) {
    let live = s.utt == Some(u);
    let t = if live { &mut s.transcript } else { &mut s.closing };
    t.settle_with(text, alts);
    if live {
        s.voice.text = s.transcript.text();
        words_after_pause(s);
    }
}

/// Words from utterance `u`: the live turn's show as they come; a closed turn's last words
/// join it before it's sent.
fn words(s: &mut State, u: u64, text: &str, settled: bool) {
    let live = s.utt == Some(u);
    let t = if live { &mut s.transcript } else { &mut s.closing };
    if settled {
        t.settle(text);
    } else {
        t.guess(text);
    }
    if live {
        s.voice.text = s.transcript.text();
        words_after_pause(s);
    }
}

/// Words the always-on mic picked up from across the room (a TV, people talking), not from
/// someone at the Mac.
/// Words without a loudness (a recognizer that doesn't report it) count as the user's.
fn overheard(s: &State, loudness: Option<Loudness>) -> bool {
    s.opened_hands_free && loudness.is_some_and(|l| l.loud < NEAR && l.peak < NEAR_PEAK)
}

/// The input level now: sound loud enough, and near enough, counts as the user talking.
fn level(s: &mut State, rms: f32, now: u64) {
    s.voice.level = (rms * 8.0).min(1.0);
    // Hands-free, a TV talking on after the person doesn't keep their turn open.
    let far = s.opened_hands_free && rms < FAR_SHARE * speaker_peak(s, now);
    if rms > LOUD && !far {
        let quiet = now.saturating_sub(s.last_loud_ms);
        if quiet >= glide_core::pacing::PAUSE_MIN_MS {
            learn_pause(s, quiet, now);
        }
        if quiet >= SPEAKING_MS {
            s.loud_since_ms = now;
        }
        s.last_loud_ms = now;
    }
    s.voice.speaking = now.saturating_sub(s.last_loud_ms) < SPEAKING_MS;
}

/// Hands-free, sound returns after `quiet_ms` of quiet: maybe the user going on after a pause
/// mid-thought (the turn still open), or after one that ended their turn too soon (it closed
/// just before). Only words say it was them (a cough, a key or a click isn't): the pause is
/// held until new words come ([`words_after_pause`]), and a sound before them doesn't end it.
fn learn_pause(s: &mut State, quiet_ms: u64, now: u64) {
    let cut = s.cut.take();
    if s.talk != Talk::HandsFree || s.voice.state != VoiceState::Listening || s.last_loud_ms == 0 {
        s.pause = None;
        return;
    }
    if let Some(p) = &mut s.pause {
        // Sound came back again before any words: the pause went on through the last one.
        p.resumed_ms = now;
        return;
    }
    let words = word_count(&s.transcript.text());
    let started_ms = now.saturating_sub(quiet_ms);
    if let Some((kind, ended_ms)) = cut {
        s.pause = Some(PendingPause { kind, started_ms, resumed_ms: now, cut_ended_ms: Some(ended_ms), words });
        return;
    }
    if s.utt.is_some() && words > 0 && s.closing.is_empty() {
        if let glide_core::Pause::Learned(kind) = glide_core::pause_kind(&s.transcript.text(), s.arrows_in_play(now)) {
            s.pause = Some(PendingPause { kind, started_ms, resumed_ms: now, cut_ended_ms: None, words });
        }
    }
}

/// New words in the live turn: the pause held by [`learn_pause`] was the user going on.
fn words_after_pause(s: &mut State) {
    let Some(p) = s.pause else { return };
    if word_count(&s.transcript.text()) <= p.words {
        // The words from before the pause, settling (punctuation): not new.
        return;
    }
    s.pause = None;
    if s.talk != Talk::HandsFree {
        return;
    }
    let gap = p.resumed_ms.saturating_sub(p.started_ms);
    match p.cut_ended_ms {
        Some(ended_ms) if p.resumed_ms.saturating_sub(ended_ms) <= CUT_OFF_WITHIN_MS => s.pauses.cut_off(p.kind, gap),
        Some(_) => return,
        None => s.pauses.note(p.kind, gap),
    }
    s.pacing = s.pauses.pacing();
}

fn word_count(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// Speaking again this soon after a turn ended on a pause: it was cut off, not done.
const CUT_OFF_WITHIN_MS: u64 = 1_200;

/// A partial heard as the user's: clearly at the Mac, its level is known before the words settle.
/// Hands-free only: holding the key, people lean into the mic, louder than they talk to it.
fn heard_partial(s: &mut State, l: Loudness, now: u64) {
    if s.opened_hands_free && l.peak >= NEAR_PEAK {
        note_speaker(s, l.peak, now);
    }
}

/// The person's recent peak, faded by how long ago it was (0 before they're heard).
fn speaker_peak(s: &State, now_ms: u64) -> f32 {
    let age = now_ms.saturating_sub(s.speaker_peak_ms) as f32;
    s.speaker_peak * 0.5f32.powf(age / SPEAKER_HALF_LIFE_MS)
}

fn note_speaker(s: &mut State, peak: f32, now_ms: u64) {
    s.speaker_peak = speaker_peak(s, now_ms).max(peak.min(SPEAKER_PEAK_MAX));
    s.speaker_peak_ms = now_ms;
}

/// Little words a voice across the room leaves behind when its words run into the person's.
const STRAYS: &[&str] = &["the", "a", "an", "to", "and", "of", "uh", "um", "oh", "so", "but"];

/// What of a settled result the person at the Mac said, hands-free: its words measured against
/// the person's loudness (or the loudest of its own words), with the quiet ones at either end
/// dropped: a voice across the room runs into the person's words before or after them, never
/// in the middle. `None`: none of it was theirs.
fn near_part(s: &mut State, text: &str, pieces: &[(String, f32)], now_ms: u64) -> Option<String> {
    if !s.opened_hands_free || pieces.is_empty() {
        return Some(text.to_string());
    }
    let loudest = pieces.iter().map(|p| p.1).fold(0.0, f32::max);
    // Nothing measured (the helper couldn't time its words): the text stands.
    if loudest <= 0.0 {
        return Some(text.to_string());
    }
    let bar = FAR_SHARE * speaker_peak(s, now_ms).max(loudest);
    let mut first = pieces.iter().position(|p| p.1 >= bar)?;
    let mut last = pieces.iter().rposition(|p| p.1 >= bar)?;
    // A piece the helper couldn't measure (peak 0: a comma, audio it no longer holds) goes with
    // the words it's next to: ", and" is theirs, not a quiet voice from across the room.
    while first > 0 && pieces[first - 1].1 <= 0.0 {
        first -= 1;
    }
    while last + 1 < pieces.len() && pieces[last + 1].1 <= 0.0 {
        last += 1;
    }
    let kept: String = pieces[first..=last].iter().map(|(w, _)| w.as_str()).collect();
    let trimmed = first > 0 || last + 1 < pieces.len();
    let only_strays = kept.split_whitespace().all(|w| STRAYS.contains(&w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().as_str()));
    if trimmed && only_strays {
        return None;
    }
    let peak = pieces[first..=last].iter().map(|p| p.1).fold(0.0, f32::max);
    note_speaker(s, peak, now_ms);
    // Spacing the dropped words carried goes with them.
    Some(if first > 0 { kept.trim_start().to_string() } else { kept })
}

/// Overheard words are not the user's: forget the recognizer's guess of them.
fn drop_guess(s: &mut State, u: u64) {
    let live = s.utt == Some(u);
    let t = if live { &mut s.transcript } else { &mut s.closing };
    t.guess("");
    if live {
        s.voice.text = s.transcript.text();
    }
}

/// Hands-free: has the speaker paused long enough, for what they've said, to end the turn?
fn turn_over(s: &State, now_ms: u64) -> bool {
    s.talk == Talk::HandsFree
        && s.voice.state == VoiceState::Listening
        && s.utt.is_some()
        && !s.transcript.is_empty()
        && s.closing.is_empty()
        && now_ms.saturating_sub(s.last_loud_ms) > glide_core::turn_ends_after_ms_paced(&s.transcript.text(), s.arrows_in_play(now_ms), &s.pacing)
}

/// End the turn: its words settle aside (and go once settled) while the mic takes the next.
fn close_turn(s: &mut State) {
    // A pause held for words that didn't come before the turn ended: not one they went on after.
    s.pause = None;
    s.closing = std::mem::take(&mut s.transcript);
    s.utt = None;
    s.voice.text.clear();
}

/// A hands-free turn has settled its last words (the mic is already on the next one): send it.
fn turn_settled(inner: &Arc<Inner>) {
    let (readings, arrows, early) = inner.update(|s| {
        // The closing turn's words are all of an utterance that isn't the live one.
        let live = s.utt;
        let early = take_early(s, |u| Some(u) != live);
        let covered: Vec<_> = early.iter().map(Early::covered).collect();
        (s.closing.except(&covered).readings(), s.arrows_in_play(inner.now_ms()), early.last().cloned())
    });
    let text = understood(inner, &readings, arrows);
    if let Some(rest) = still_to_send(early.as_ref(), &text, arrows).filter(|t| worth_sending(t, true, arrows)) {
        submit_after_early(inner, &rest);
    }
    // Cleared only now, so an action held for the speaker resumes once the words are noted.
    inner.update(|s| s.closing = Default::default());
}

/// The mic closed and the utterance is complete: send it, then listen again if the mic is on.
fn finished(inner: &Arc<Inner>) {
    // Words go to the router while the voice still reads as Finishing, so an action held for
    // the speaker only resumes once the words are noted (and the revision gate catches it).
    let (readings, early) = inner.update(|s| {
        let live = s.utt.take();
        let early = take_early(s, |u| Some(u) == live);
        let covered: Vec<_> = early.iter().map(Early::covered).collect();
        (std::mem::take(&mut s.transcript).except(&covered).readings(), early.last().cloned())
    });
    let (hands_free, arrows) = inner.read(|s| (s.opened_hands_free, s.arrows_in_play(inner.now_ms())));
    let text = understood(inner, &readings, arrows);
    if let Some(rest) = still_to_send(early.as_ref(), &text, arrows).filter(|t| worth_sending(t, hands_free, arrows)) {
        submit_after_early(inner, &rest);
    }
    let again = inner.update(|s| {
        s.voice.text.clear();
        s.voice.level = 0.0;
        after_utterance(s)
    });
    if again {
        restart(inner);
    }
}

/// Hands-free, a finished sentence ("Open Safari.") goes to the agent as soon as the recognizer
/// settles it, not after the pause that ends the turn (~1.1 s): the agent thinks while Glide
/// listens on, as voice agents do (LiveKit's preemptive generation). It can't act before the
/// turn ends (screen actions wait while the user's turn is open), and anything said after goes
/// to it as its own message, so an action planned without those words is held and re-planned.
fn send_early(inner: &Arc<Inner>, u: u64) {
    let now = inner.now_ms();
    let ready = inner.read(|s| {
        let ok = s.talk == Talk::HandsFree
            && s.opened_hands_free
            && s.utt == Some(u)
            && !s.sent_early.iter().any(|e| e.u == u)
            && !s.phase.is_busy()
            && s.transcript.is_settled();
        ok.then(|| (s.transcript.readings(), s.transcript.pieces(), s.arrows_in_play(now)))
    });
    let Some((readings, pieces, arrows)) = ready else { return };
    let text = understood(inner, &readings, arrows);
    if !complete(&text, arrows) || !worth_sending(&text, true, arrows) {
        return;
    }
    inner.update_quiet(|s| {
        s.sent_early.push(Early { u, from: 0, pieces, text: text.clone() });
        false
    });
    if let Some(t) = &inner.trace {
        t.voice("early", Some(&text), None);
    }
    // Off the voice thread: handing it over may wait on the session or a screen read, and the
    // user is still talking (their sound levels must keep coming in to tell when they stop).
    EARLY_IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
    let inner = inner.clone();
    std::thread::spawn(move || {
        route::submit(&inner, &text);
        EARLY_IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    });
}

/// Early sentences still being handed to the agent.
static EARLY_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// The rest of a turn goes after what went of it early, never before.
fn submit_after_early(inner: &Arc<Inner>, text: &str) {
    // As long as it takes: were the rest to go first, or both to start a session, one would be lost.
    while EARLY_IN_FLIGHT.load(Ordering::SeqCst) > 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    route::submit(inner, text);
}

/// The early sentences of the utterances `which` picks, no longer pending.
fn take_early(s: &mut State, which: impl Fn(u64) -> bool) -> Vec<Early> {
    let (taken, kept) = std::mem::take(&mut s.sent_early).into_iter().partition(|e| which(e.u));
    s.sent_early = kept;
    taken
}

/// A thought said to its end: a sentence, a command, an arrow key (not "open Safari and…").
fn complete(text: &str, arrows_in_play: bool) -> bool {
    let t = text.trim();
    (t.ends_with(['.', '!', '?']) || glide_core::arrows_meant(t, arrows_in_play)) && glide_core::turn_ends_after_ms_with(t, arrows_in_play) <= EARLY_UP_TO_MS
}

/// Turns that end after a pause this short or shorter are complete as said.
const EARLY_UP_TO_MS: u64 = 1_100;

/// What to send of the words said after what went `early` (`rest`, understood on its own).
/// Mid-game, "Down." went early and "Twice." followed: the one more press it adds.
fn still_to_send(early: Option<&Early>, rest: &str, arrows_in_play: bool) -> Option<String> {
    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    let Some(early) = early else { return Some(rest.to_string()) };
    if arrows_in_play && glide_core::spoken_arrows(rest).is_none() {
        let (before, all) = (glide_core::spoken_arrows(&early.text), glide_core::spoken_arrows(&format!("{} {rest}", early.text)));
        if let (Some(before), Some(all)) = (before, all) {
            if all.len() > before.len() && all.starts_with(&before) {
                return Some(all[before.len()..].join(" "));
            }
        }
    }
    Some(rest.to_string())
}

/// What was said, as it goes on: the recognizer's reading (or one of its others) that best
/// names what Glide knows (apps, keys, its commands, what's on screen), close mishearings of
/// those corrected ("launch Sigma" → "launch Figma"), and app names it split ("text, edit")
/// joined back. Mid-game, a short reading that isn't a direction gives way to one of the
/// others that is ("Dow now" → "Down.").
fn understood(inner: &Inner, readings: &[String], arrows_in_play: bool) -> String {
    let Some(first) = readings.first().filter(|t| !t.trim().is_empty()) else { return String::new() };
    if arrows_in_play {
        if let Some(arrow) = arrow_reading(readings) {
            if let Some(t) = &inner.trace {
                t.voice("understood", Some(&format!("{first} → {arrow}")), Some(1));
            }
            return arrow.clone();
        }
    }
    let apps = glide_desktop::apps::app_names();
    let screen = inner.read(|s| s.screen_words.clone());
    let mut vocab = glide_core::vocab::Vocab::for_glide(&apps, &screen);
    crate::learning::refresh(inner);
    // What this user corrected before (a few hundred entries at most: microseconds).
    vocab.add_learned(inner.learned.lock().unwrap_or_else(|p| p.into_inner()).as_pairs());
    // Names heard ahead of time (glide_core::soundalike): after the user's own, which win.
    vocab.add_learned(inner.heard_names.lock().unwrap_or_else(|p| p.into_inner()).pairs());
    let fixed = glide_core::vocab::correct(readings, &vocab);
    if let Some(t) = &inner.trace {
        if fixed.text != *first {
            t.voice("understood", Some(&format!("{first} → {}", fixed.text)), Some(fixed.from as u64));
        }
    }
    let text = glide_core::join_names(&fixed.text, &apps);
    let heard = crate::state::Heard { first: first.clone(), alts: readings[1..].to_vec(), fixes: fixed.fixes, text: text.clone(), at_ms: inner.now_ms() };
    inner.update_quiet(|s| {
        s.heard = Some(heard);
        false
    });
    text
}

/// Mid-game, the recognizer's other reading that is a direction, when its first is a few words
/// that aren't one ("Dow now" → "Down."). A first reading that already means something ("Stop.",
/// "Yes.", "keep going") is what was said, even if another reading sounds like an arrow.
fn arrow_reading(readings: &[String]) -> Option<&String> {
    let first = readings.first()?;
    if first.split_whitespace().count() > 3 || glide_core::spoken_arrows(first).is_some() || means_something(first) {
        return None;
    }
    readings[1..].iter().find(|r| glide_core::spoken_arrows(r).is_some())
}

/// Words that mean something said alone: a quick command (stop, continue, yes, no) or "to the end".
fn means_something(text: &str) -> bool {
    let ctx = glide_core::IntentContext { review_open: true, paused: true, busy: true };
    !matches!(glide_core::classify(text, ctx), glide_core::Command::Message(_)) || glide_core::to_the_end(text)
}

/// How long names read off the screen stay good for.
const SCREEN_WORDS_FRESH_MS: u64 = 4_000;

/// The user started talking: read the names on screen now (in the background), so they're
/// at hand when the words come in.
fn read_screen_if_stale(inner: &Arc<Inner>) {
    let now = inner.now_ms();
    let mut go = false;
    inner.update_quiet(|s| {
        let starting = s.talk != Talk::Idle && s.last_loud_ms == now && now.saturating_sub(s.loud_since_ms) < 300;
        let stale = s.screen_words_ms.is_none_or(|t| now.saturating_sub(t) > SCREEN_WORDS_FRESH_MS);
        go = starting && stale && !s.reading_screen;
        if go {
            s.reading_screen = true;
        }
        false
    });
    if !go {
        return;
    }
    read_screen(inner);
}

/// Read the names on screen in the background. `reading_screen` is cleared however that ends:
/// done, the read panicked, or the thread never started.
fn read_screen(inner: &Arc<Inner>) {
    let reading = Reading(inner.clone());
    let _ = std::thread::Builder::new().name("glide-screen-words".into()).spawn(move || {
        let words = reading.0.desktop.screen_words();
        let at = reading.0.now_ms();
        reading.0.update_quiet(|s| {
            s.screen_words = words;
            s.screen_words_ms = Some(at);
            false
        });
    });
}

/// A screen read under way; dropping it lets the next one start.
struct Reading(Arc<Inner>);

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.update_quiet(|s| {
            s.reading_screen = false;
            false
        });
    }
}

/// An always-on mic overhears things: hands-free, a lone word is dropped unless it's one of the
/// quick commands (stop, continue, yes, no). Held push-to-talk is always meant for Glide.
fn worth_sending(text: &str, hands_free: bool, arrows_in_play: bool) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    if !hands_free {
        return true;
    }
    // "Right." / "right, right": agreeing with someone in the room, not the arrow key, unless
    // arrows are in play (mid-game, "right" is a move).
    if glide_core::spoken_arrows(text).is_some() {
        return glide_core::arrows_meant(text, arrows_in_play);
    }
    if text.split_whitespace().count() >= 2 {
        return true;
    }
    // A lone word is kept only if it means something said alone: a command, an arrow key.
    means_something(text)
}

/// Back to idle, or to listening when hands-free. Returns whether to reopen the mic.
fn after_utterance(s: &mut State) -> bool {
    if s.talk == Talk::HandsFree {
        s.voice.state = VoiceState::Listening;
        true
    } else {
        s.voice.state = VoiceState::Off;
        false
    }
}

fn restart(inner: &Inner) {
    if let Some(rec) = inner.voice.get() {
        rec.start();
    }
}

/// Silence this long after speech: ask for the words so far, settled.
const SETTLE_AFTER_MS: u64 = 300;

/// Hands-free, the speaker has just paused (once per pause): time to have the recognizer settle
/// their words, so a finished sentence can go to the agent at once (see `send_early`).
fn pause_to_settle(s: &State, now_ms: u64) -> bool {
    s.talk == Talk::HandsFree
        && s.voice.state == VoiceState::Listening
        && s.utt.is_some()
        && s.last_loud_ms > s.settled_pause_ms
        && now_ms.saturating_sub(s.last_loud_ms) >= SETTLE_AFTER_MS
}

/// Hands-free: end the turn once the speaker has paused for as long as their words call for
/// ([`glide_core::turn_ends_after_ms`]). The mic stays open for what they say next.
fn endpoint(inner: &Arc<Inner>) {
    while !inner.is_closed() {
        std::thread::sleep(Duration::from_millis(40));
        let now = inner.now_ms();
        let mut heard = None;
        let mut settle = false;
        let mut unsaved = None;
        inner.update_quiet(|s| {
            settle = pause_to_settle(s, now);
            if settle {
                s.settled_pause_ms = s.last_loud_ms;
            }
            let over = turn_over(s, now);
            if over {
                let text = s.transcript.text();
                // A finished sentence then a new one is two requests, not a cut-off.
                s.cut = match glide_core::pause_kind(&text, s.arrows_in_play(now)) {
                    glide_core::Pause::Learned(kind @ (glide_core::PauseKind::Open | glide_core::PauseKind::Trailing)) => Some((kind, now)),
                    _ => None,
                };
                heard = Some((text, now.saturating_sub(s.last_loud_ms)));
                close_turn(s);
            }
            unsaved = s.pauses.take_unsaved().map(|text| (text, s.pacing));
            over
        });
        if let Some((text, pacing)) = unsaved {
            if let Some(t) = &inner.trace {
                t.voice("pacing", Some(&format!("{pacing:?}")), None);
            }
            crate::learning::save_pauses(inner.support_dir.clone(), text);
        }
        if settle {
            if let Some(rec) = inner.voice.get() {
                rec.settle();
            }
        }
        let cut = heard;
        if let Some((text, quiet_ms)) = cut {
            if let Some(t) = &inner.trace {
                t.heard(&text, quiet_ms);
            }
            if let Some(rec) = inner.voice.get() {
                rec.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hands-free and listening, utterance 1 live, last sound at t=0.
    fn hands_free() -> State {
        let mut s = State { talk: Talk::HandsFree, utt: Some(1), ..Default::default() };
        s.voice.state = VoiceState::Listening;
        s
    }

    /// What the event pump does with recognized words.
    fn heard(s: &mut State, text: &str, settled: bool, loud: f32, peak: f32) {
        if overheard(s, Some(Loudness { loud, peak })) {
            drop_guess(s, 1);
        } else {
            words(s, 1, text, settled);
        }
    }

    fn readings(r: &[&str]) -> Vec<String> {
        r.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_pause_asks_once_for_the_words_so_far() {
        let mut s = hands_free();
        s.last_loud_ms = 1_000;
        assert!(!pause_to_settle(&s, 1_200), "still within the word");
        assert!(pause_to_settle(&s, 1_300));
        s.settled_pause_ms = s.last_loud_ms;
        assert!(!pause_to_settle(&s, 1_400), "once per pause");
        s.last_loud_ms = 2_000;
        assert!(pause_to_settle(&s, 2_350), "the next pause asks again");
    }

    #[test]
    fn a_finished_sentence_goes_early_and_only_whats_new_follows() {
        assert!(complete("Open Safari.", false));
        assert!(complete("What's on my calendar today?", false));
        assert!(!complete("Open Safari and", false), "unfinished: wait for the rest");
        assert!(!complete("Open Safari, and…", false));
        assert!(!complete("open safari", false), "no full stop: not sure it's over");
        assert!(complete("Down.", true));
        let early = |text: &str| Early { u: 1, from: 0, pieces: 1, text: text.into() };
        assert_eq!(still_to_send(None, "Open Safari.", false), Some("Open Safari.".into()));
        assert_eq!(still_to_send(Some(&early("Open Safari.")), "", false), None, "nothing after it");
        assert_eq!(still_to_send(Some(&early("Open Safari.")), "And search for the weather.", false), Some("And search for the weather.".into()));
        assert_eq!(still_to_send(Some(&early("Down.")), "Twice.", true), Some("down".into()), "one more press");
        assert_eq!(still_to_send(Some(&early("Down.")), "Left.", true), Some("Left.".into()));
    }

    #[test]
    fn mid_game_a_misheard_direction_gives_way_to_the_one_meant() {
        assert_eq!(arrow_reading(&readings(&["Dow now", "Dough now", "Down."])).map(String::as_str), Some("Down."));
        assert_eq!(arrow_reading(&readings(&["Down.", "Dow now"])), None, "already a direction");
        assert_eq!(arrow_reading(&readings(&["Open the settings page now", "Up."])), None, "more than a few words");
    }

    #[test]
    fn mid_game_a_command_is_not_turned_into_an_arrow() {
        for first in ["Stop.", "Yes.", "No.", "Keep going.", "Continue."] {
            let r = readings(&[first, "Up.", "Left."]);
            assert_eq!(arrow_reading(&r), None, "{first:?} is what was said");
        }
    }

    /// A desktop whose screen read fails hard.
    struct Broken;

    impl glide_desktop::Desktop for Broken {
        fn permissions(&self) -> glide_core::Permissions {
            Default::default()
        }
        fn request_permissions(&self) {}
        fn observe(&self, _: &glide_desktop::ObserveOptions) -> Result<glide_desktop::Observation, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn screenshot(&self, _: u32) -> Result<glide_desktop::Screenshot, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn element_frame(&self, _: glide_desktop::ElementId) -> Option<glide_core::Rect> {
            None
        }
        fn perform(&self, _: &glide_desktop::Action) -> Result<String, glide_desktop::DesktopError> {
            Err(glide_desktop::DesktopError::Failed("no".into()))
        }
        fn pointer(&self) -> glide_core::Point {
            Default::default()
        }
        fn screen(&self) -> glide_core::Rect {
            Default::default()
        }
        fn watch_user(&self, _: Box<dyn Fn(glide_desktop::UserSignal) + Send + Sync>) -> Result<(), glide_desktop::DesktopError> {
            Ok(())
        }
        fn screen_words(&self) -> Vec<String> {
            panic!("the accessibility walk blew up")
        }
    }

    #[test]
    fn a_failed_screen_read_lets_the_next_one_start() {
        let inner = Arc::new(Inner::new(Arc::new(Broken), Default::default(), std::env::temp_dir()));
        inner.update_quiet(|s| {
            s.reading_screen = true;
            false
        });
        read_screen(&inner);
        let since = std::time::Instant::now();
        while inner.read(|s| s.reading_screen) && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!inner.read(|s| s.reading_screen), "reading_screen is stuck: no screen words for the rest of the run");
    }

    #[test]
    fn a_typed_correction_keeps_the_users_edits_to_the_file() {
        let dir = std::env::temp_dir().join(format!("glide-learn-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let inner = Arc::new(Inner::new(Arc::new(Broken), Default::default(), dir.clone()));
        let sent = understood(&inner, &["Open sigma.".to_string()], false);
        let heard = crate::learning::heard_for(&inner, &sent).expect("said");
        inner.update_quiet(|s| {
            s.last_voice_request = Some(heard);
            false
        });
        // The user added a word by hand (menu: edit learned words) after Glide last read it.
        std::fs::create_dir_all(&dir).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
        std::fs::write(dir.join("learned-words.tsv"), format!("Moe calls\tMokhles\t1\t{now}\n")).unwrap();
        // A typed correction: no utterance in between to read the file again.
        assert!(crate::learning::learn_from(&inner, "No, I said Figma").is_some());
        let saved = std::fs::read_to_string(dir.join("learned-words.tsv")).unwrap();
        assert!(saved.contains("Mokhles") && saved.contains("Figma"), "{saved}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_correction_is_learned_and_the_next_mishearing_fixed() {
        let dir = std::env::temp_dir().join(format!("glide-learn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let inner = Arc::new(Inner::new(Arc::new(Broken), Default::default(), dir.clone()));
        let said = |t: &str| understood(&inner, &[t.to_string(), format!("{t} please")], false);
        // A request said, heard wrong, and sent: what a "no, I said …" corrects.
        let sent = said("Email Moe calls about lunch.");
        assert_eq!(sent, "Email Moe calls about lunch.");
        let heard = crate::learning::heard_for(&inner, &sent).expect("what was heard goes with it");
        inner.update_quiet(|s| {
            s.last_voice_request = Some(heard);
            false
        });
        let pair = crate::learning::learn_from(&inner, "No, I said Mokhles.");
        assert_eq!(pair, Some(("Moe calls".into(), "Mokhles".into())));
        // A typed request isn't corrected twice by a second "no".
        assert_eq!(crate::learning::learn_from(&inner, "No, I said Mokhles."), None);
        // Heard the same way again where a name goes: fixed before it goes anywhere.
        assert_eq!(said("Open Moe calls."), "Open Mokhles.");
        // Corrected once: not yet in ordinary speech.
        assert_eq!(said("Call Moe calls."), "Call Moe calls.");
        // Twice: wherever it's said.
        let heard = crate::learning::heard_for(&inner, "Call Moe calls.").expect("heard");
        inner.update_quiet(|s| {
            s.last_voice_request = Some(heard);
            false
        });
        assert!(crate::learning::learn_from(&inner, "I said Mokhles").is_some());
        assert_eq!(said("Call Moe calls."), "Call Mokhles.");
        // Saved, and read back by the next launch.
        let again = Inner::new(Arc::new(Broken), Default::default(), dir.clone());
        assert_eq!(again.learned.lock().unwrap().pairs.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_heard_ahead_of_time_fix_what_the_user_says() {
        let dir = std::env::temp_dir().join(format!("glide-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("heard-names.tsv"), "Saoirse Walsh\tSersha Walsh\t1\nNguyen\twin\t0\nHetzner notes\theads and her notes\t0\n").unwrap();
        let inner = Arc::new(Inner::new(Arc::new(Broken), Default::default(), dir.clone()));
        let said = |t: &str| understood(&inner, &[t.to_string()], false);
        assert_eq!(said("Text Sersha Walsh that I'm late."), "Text Saoirse Walsh that I'm late.");
        assert_eq!(said("Did I win the auction?"), "Did I win the auction?", "an ordinary word stays");
        assert_eq!(said("Open heads and her notes."), "Open Hetzner notes.", "where a name goes, it's the name");
        // What the user corrected wins over what Glide heard itself.
        std::fs::write(dir.join("learned-words.tsv"), "Sersha Walsh\tSasha Walsh\t2\t0\n").unwrap();
        crate::learning::refresh(&inner);
        assert_eq!(said("Text Sersha Walsh."), "Text Sasha Walsh.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_voice_across_the_room_is_not_the_user() {
        let mut s = hands_free();
        s.opened_hands_free = true;
        // Measured TV segments: up to 0.32 loud, peaks up to 0.029.
        heard(&mut s, "Maybe now's not the", false, 0.2, 0.02);
        heard(&mut s, "Maybe now's not the best time, Detective.", true, 0.32, 0.029);
        assert!(s.transcript.is_empty(), "the TV's words are dropped: {:?}", s.transcript.text());
        assert!(!user_talking(&s, 10_000), "and don't hold Glide's next action");
    }

    fn piece(text: &str, peaks: &[f32]) -> Vec<(String, f32)> {
        let words: Vec<&str> = text.split_inclusive(' ').collect();
        assert_eq!(words.len(), peaks.len());
        words.into_iter().zip(peaks).map(|(w, p)| (w.to_string(), *p)).collect()
    }

    #[test]
    fn a_tv_running_into_the_users_words_is_cut_off() {
        // Measured (e2e room rig): the person's words peak 0.044–0.072, the TV's 0.006–0.016.
        let mut s = hands_free();
        s.opened_hands_free = true;
        let user = piece("Open Safari and search ", &[0.066, 0.065, 0.068, 0.057]);
        assert_eq!(near_part(&mut s, "Open Safari and search ", &user, 1_000).as_deref(), Some("Open Safari and search "));
        // After them: one TV word, loud enough on its own share (0.42) but far below them.
        assert_eq!(near_part(&mut s, "that's ", &piece("that's ", &[0.0121]), 2_000), None);
        // Under the start of their words: the TV's words at the front go.
        let mixed = piece("up to the Open Safari.", &[0.0095, 0.0095, 0.0095, 0.0437, 0.0657]);
        assert_eq!(near_part(&mut s, "up to the Open Safari.", &mixed, 3_000).as_deref(), Some("Open Safari."));
        // A little word left over from the TV is dropped with it.
        assert_eq!(near_part(&mut s, "up to the...", &piece("up to the...", &[0.0095, 0.0095, 0.0661]), 3_000), None);
    }

    #[test]
    fn an_unmeasured_comma_stays_with_the_users_words() {
        // Measured (e2e, a pause mid-request): ", and" came as [",", 0] and [" and", 0.06]; the
        // comma was trimmed as quiet, the "and" left was taken for a stray, and the segment lost.
        let mut s = hands_free();
        s.opened_hands_free = true;
        note_speaker(&mut s, 0.066, 1_000);
        let pieces = vec![(",".to_string(), 0.0), (" and".to_string(), 0.0599)];
        assert_eq!(near_part(&mut s, ", and", &pieces, 2_000).as_deref(), Some(", and"));
    }

    #[test]
    fn the_user_leaning_back_is_still_heard() {
        let mut s = hands_free();
        s.opened_hands_free = true;
        near_part(&mut s, "Open TextEdit.", &piece("Open TextEdit.", &[0.085, 0.08]), 1_000);
        // Measured: leaning back, 0.030 against 0.085 normally.
        let back = piece("and write a note", &[0.03, 0.028, 0.03, 0.029]);
        assert_eq!(near_part(&mut s, "and write a note", &back, 4_000).as_deref(), Some("and write a note"));
        // A soft word in the middle of theirs stays: only the ends are trimmed.
        let soft = piece("search for the weather", &[0.06, 0.01, 0.06, 0.06]);
        assert_eq!(near_part(&mut s, "search for the weather", &soft, 5_000).as_deref(), Some("search for the weather"));
    }

    #[test]
    fn the_persons_level_fades_so_they_can_move_away() {
        let mut s = hands_free();
        s.opened_hands_free = true;
        note_speaker(&mut s, 0.08, 0);
        assert!((speaker_peak(&s, 20_000) - 0.04).abs() < 1e-4, "half after 20 s");
        // A minute later, quieter from across the desk: theirs again.
        let far = piece("open mail", &[0.012, 0.013]);
        assert_eq!(near_part(&mut s, "open mail", &far, 60_000).as_deref(), Some("open mail"));
        // Without word timings, the text stands.
        assert_eq!(near_part(&mut s, "Open Mail.", &[], 60_000).as_deref(), Some("Open Mail."));
    }

    #[test]
    fn a_shout_does_not_make_the_users_normal_voice_far() {
        let mut s = hands_free();
        s.opened_hands_free = true;
        near_part(&mut s, "Open Mail. ", &piece("Open Mail. ", &[0.066, 0.06]), 1_000);
        // "Stop!": the loudest the person ever is (and its partial on the way).
        note_speaker(&mut s, 0.2, 2_000);
        assert_eq!(near_part(&mut s, "Stop!", &piece("Stop!", &[0.2]), 2_000).as_deref(), Some("Stop!"));
        // A few seconds on, in their normal voice, trailing off at the end.
        let normal = piece("open mail and reply to Sam", &[0.05, 0.045, 0.04, 0.038, 0.036, 0.034]);
        assert_eq!(near_part(&mut s, "open mail and reply to Sam", &normal, 5_000).as_deref(), Some("open mail and reply to Sam"));
        // And their voice, sample by sample, still keeps the turn open.
        level(&mut s, 0.03, 5_100);
        assert_eq!(s.last_loud_ms, 5_100, "their normal voice counts as talking");
    }

    #[test]
    fn push_to_talk_is_not_measured_against_hands_free() {
        // Holding the key, close to the mic: loud partials.
        let mut s = State { talk: Talk::Held { since: std::time::Instant::now() }, ..Default::default() };
        s.opened_hands_free = false;
        heard_partial(&mut s, Loudness { loud: 0.9, peak: 0.3 }, 1_000);
        assert_eq!(speaker_peak(&s, 1_000), 0.0, "push-to-talk doesn't set the hands-free reference");
        level(&mut s, 0.03, 1_100);
        assert_eq!(s.last_loud_ms, 1_100);
    }

    #[test]
    fn words_without_their_own_loudness_stand() {
        let mut s = hands_free();
        s.opened_hands_free = true;
        note_speaker(&mut s, 0.06, 0);
        // The helper couldn't time a word: it reports no level for it.
        assert_eq!(near_part(&mut s, "Open Mail.", &[("Open Mail.".into(), 0.0)], 1_000).as_deref(), Some("Open Mail."));
    }

    #[test]
    fn the_user_at_the_mac_is_heard_even_with_a_tv_on() {
        let mut s = hands_free();
        s.opened_hands_free = true;
        // Measured: the user's normal voice 0.59 / 0.085, leaning back 0.48 / 0.030.
        heard(&mut s, "Open TextEdit", false, 0.59, 0.085);
        heard(&mut s, "Open TextEdit.", true, 0.59, 0.085);
        heard(&mut s, "Case closed", false, 0.1, 0.01); // the TV, after
        assert_eq!(s.transcript.text(), "Open TextEdit.");
        heard(&mut s, "and write a note", false, 0.48, 0.03);
        assert_eq!(s.transcript.text(), "Open TextEdit. and write a note");
        heard(&mut s, "Hello?", true, 0.2, 0.09); // short but loud: still them
        assert_eq!(s.transcript.text(), "Open TextEdit. Hello?");
    }

    #[test]
    fn sound_alone_holds_actions_only_briefly() {
        let mut s = hands_free();
        s.transcript = Default::default();
        s.loud_since_ms = 1_000;
        s.last_loud_ms = 2_000;
        assert!(user_talking(&s, 2_100), "a moment of sound: maybe the first word, hold");
        s.last_loud_ms = 3_000;
        assert!(!user_talking(&s, 3_100), "2 s of sound and no words of theirs: a TV, go on");
        words(&mut s, 1, "wait", false);
        assert!(user_talking(&s, 3_100), "their words hold it");
    }

    #[test]
    fn push_to_talk_keeps_quiet_words() {
        let mut s = State { talk: Talk::Held { since: std::time::Instant::now() }, utt: Some(1), ..Default::default() };
        heard(&mut s, "open notes", true, 0.1, 0.01);
        assert_eq!(s.transcript.text(), "open notes");
    }

    #[test]
    fn a_pause_mid_thought_does_not_end_the_turn() {
        let mut s = hands_free();
        words(&mut s, 1, "Open Safari and", false);
        assert!(!turn_over(&s, 1_500), "1.5s after \"and\": still their turn");
        assert!(!turn_over(&s, 2_500));
        assert!(turn_over(&s, 3_000), "a long pause ends even an unfinished thought");
    }

    #[test]
    fn a_finished_sentence_ends_sooner() {
        let mut s = hands_free();
        words(&mut s, 1, "Open Safari and search for the weather.", true);
        assert!(!turn_over(&s, 900));
        assert!(turn_over(&s, 1_200));
    }

    #[test]
    fn talking_again_restarts_the_wait() {
        let mut s = hands_free();
        words(&mut s, 1, "Book a table for", false);
        s.last_loud_ms = 2_000; // they went on
        words(&mut s, 1, "Book a table for two at eight.", false);
        assert!(!turn_over(&s, 2_900));
        assert!(turn_over(&s, 3_200));
    }

    #[test]
    fn the_next_turn_starts_clean_while_the_last_one_settles() {
        let mut s = hands_free();
        words(&mut s, 1, "open safari", false);
        close_turn(&mut s);
        assert!(s.voice.text.is_empty() && s.utt.is_none());
        // The closed turn's last words arrive after the cut; the next turn's words come on.
        words(&mut s, 1, "Open Safari.", true);
        s.utt = Some(2);
        words(&mut s, 2, "then search", false);
        assert_eq!(s.closing.text(), "Open Safari.");
        assert_eq!(s.voice.text, "then search");
        assert!(!turn_over(&s, 60_000), "one turn settles at a time");
    }

    #[test]
    fn talking_again_before_the_last_words_settle_keeps_them() {
        // Push-to-talk released (stop sent), then pressed again at once.
        let mut s = State { utt: Some(1), ..Default::default() };
        words(&mut s, 1, "open safari and search", false);
        begin(&mut s);
        assert_eq!(s.closing.text(), "open safari and search", "kept, to go as soon as it settles");
        assert!(s.transcript.is_empty() && s.utt.is_none());
    }

    #[test]
    fn sound_holds_glides_actions_before_any_word_is_recognized() {
        let mut s = hands_free();
        s.loud_since_ms = 9_800;
        s.last_loud_ms = 10_000;
        assert!(user_talking(&s, 10_300), "talking, no words yet");
        assert!(!user_talking(&s, 11_000), "quiet again");
    }

    #[test]
    fn hands_free_drops_stray_words_but_keeps_commands() {
        assert!(!worth_sending("um", true, false));
        assert!(!worth_sending("  ", true, false));
        assert!(worth_sending("stop", true, false));
        assert!(worth_sending("yes", true, false));
        assert!(worth_sending("open Safari", true, false));
        assert!(worth_sending("Safari", false, false), "push-to-talk is always meant for Glide");
        assert!(worth_sending("Down.", true, false), "an arrow key");
        assert!(!worth_sending("right", true, false), "hands-free, a lone right is agreement");
        assert!(!worth_sending("Right, right.", true, false));
        assert!(worth_sending("right arrow", true, false));
        assert!(worth_sending("right", false, false), "push-to-talk: meant for Glide");
        assert!(worth_sending("Finish.", true, false));
        assert!(worth_sending("Right.", true, true), "mid-game, a lone right is a move");
    }

    #[test]
    fn a_pause_the_user_went_on_after_is_learned_by_how_it_sounded() {
        let mut s = hands_free();
        words(&mut s, 1, "Open Safari and", false);
        level(&mut s, 0.2, 1_000);
        level(&mut s, 0.2, 1_050); // between words: not a pause
        level(&mut s, 0.2, 2_900); // after "and…", 1.85 s
        words(&mut s, 1, "Open Safari and search", false);
        assert_eq!(s.pauses.seen(), [0, 0, 1]);
        words(&mut s, 1, "Open Safari and search for flights.", false);
        level(&mut s, 0.2, 3_600);
        words(&mut s, 1, "Open Safari and search for flights. Then book one", false);
        assert_eq!(s.pauses.seen(), [1, 0, 1], "after a finished sentence");
    }

    #[test]
    fn a_turn_that_ended_too_soon_is_learned_from_harder() {
        let mut s = hands_free();
        level(&mut s, 0.2, 1_000);
        s.cut = Some((glide_core::PauseKind::Open, 2_700)); // ended 1.7 s after the last sound
        level(&mut s, 0.2, 3_300); // and they went on 0.6 s later
        words(&mut s, 1, "search for flights", false);
        assert_eq!(s.pauses.seen(), [0, 3, 0], "a cut-off counts three times");
        assert_eq!(s.cut, None);
        // Going on long after a turn ended is a new request: nothing learned.
        s.cut = Some((glide_core::PauseKind::Open, 5_000));
        s.transcript = Default::default();
        level(&mut s, 0.2, 9_000);
        words(&mut s, 1, "and book one", false);
        assert_eq!(s.pauses.seen(), [0, 3, 0]);
    }

    #[test]
    fn a_sound_without_words_doesnt_end_a_pause() {
        let mut s = hands_free();
        words(&mut s, 1, "Open Safari and", false);
        level(&mut s, 0.2, 1_000);
        // A cough, a key or a click 0.8 s into a 1.9 s pause: no words came with it.
        level(&mut s, 0.2, 1_800);
        assert_eq!(s.pauses.seen(), [0, 0, 0], "not a pause they went on after");
        level(&mut s, 0.2, 2_900);
        words(&mut s, 1, "Open Safari and search for flights", false);
        assert_eq!(s.pauses.seen(), [0, 0, 1]);
        assert_eq!(s.pauses.to_text(), "trailing\t1900\n", "the whole pause, not the part after the cough");
    }

    #[test]
    fn typing_right_after_a_turn_ended_is_not_a_cut_off() {
        let mut s = hands_free();
        level(&mut s, 0.2, 1_000);
        s.cut = Some((glide_core::PauseKind::Open, 2_700));
        s.transcript = Default::default();
        level(&mut s, 0.2, 3_100); // keys clicking, no words
        level(&mut s, 0.2, 7_000); // the next request, long after
        words(&mut s, 1, "Now send it to Sarah", false);
        assert_eq!(s.pauses.seen(), [0, 0, 0]);
    }

    #[test]
    fn holding_the_key_teaches_nothing_about_pauses() {
        let mut s = hands_free();
        s.talk = Talk::Held { since: std::time::Instant::now() };
        s.transcript.guess("Open Safari and");
        level(&mut s, 0.2, 1_000);
        level(&mut s, 0.2, 3_000);
        assert_eq!(s.pauses.seen(), [0, 0, 0]);
    }

    #[test]
    fn the_turn_waits_as_long_as_this_user_pauses() {
        let mut s = hands_free();
        s.transcript.guess("Open Safari and");
        s.last_loud_ms = 1_000;
        assert!(!turn_over(&s, 3_700), "default: 2.8 s after a trailing word");
        s.pacing.trailing_ms = 2_400;
        assert!(turn_over(&s, 3_500), "learned: this user's trailing pauses are shorter");
        s.pacing.trailing_ms = 3_400;
        assert!(!turn_over(&s, 4_300), "or longer");
    }
}
