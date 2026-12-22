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

use crate::headstart;
use crate::inner::Inner;
use crate::route;
use crate::state::{PendingPause, State, Talk};
use glide_core::{FeedKind, VoiceState};
use glide_provider::Dictation;
use glide_voice::agent::{Ear, WithAgent};
use glide_voice::apple::AppleSpeech;
use glide_voice::claude::ClaudeCode;
use glide_voice::codex::{Codex, Launch};
use glide_voice::{Mic, Recognizer, VoiceEvent};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

/// A hold shorter than this with no words is a tap, not speech: dropped.
const TAP: Duration = Duration::from_millis(250);
/// Sound within this long counts as the user still talking (and holds Glide's next action).
const SPEAKING_MS: u64 = 600;
/// Input louder than this (RMS) counts as the user talking. Measured on a MacBook's built-in mic
/// through voice processing: silence 0.0002–0.0006, a person's quietly said words from 0.006
/// ("to", "is" at the end of a phrase), normal ones 0.02–0.07.
const LOUD: f32 = 0.006;
/// Hands-free, sound without words of the user's holds Glide's next action this long at most:
/// enough to cover the moment before the first words are recognized, not a TV talking on.
const SOUND_ONLY_MS: u64 = 1_500;
/// The longest Glide holds an action for someone talking.
const MAX_HOLD: Duration = Duration::from_secs(8);

/// Short words people say to Glide that a recognizer tends to turn into something else
/// ("down arrow" → "Down, Hero"): given as hints so it hears them.
pub(crate) const SAID_TO_GLIDE: &[&str] = &["up", "down", "left", "right", "up arrow", "down arrow", "left arrow", "right arrow", "keep going", "finish it", "stop", "continue", "remove", "delete"];

/// Start the recognizer (in the background; it reports when ready).
pub fn start(inner: &Arc<Inner>) {
    // Tests on a simulated desktop: no speech helper, so the mic is never touched.
    if std::env::var("GLIDE_VOICE").is_ok_and(|v| v == "off") {
        inner.update(|s| s.voice.state = VoiceState::Unavailable("Voice is off (GLIDE_VOICE=off).".into()));
        return;
    }
    match AppleSpeech::spawn().and_then(|(rec, events)| WithAgent::wrap(rec, events)) {
        Ok((rec, events)) => {
            listen_to(inner, Arc::new(rec), events);
            follow_provider(inner);
        }
        Err(e) => inner.update(|s| s.voice.state = VoiceState::Unavailable(e)),
    }
}

/// Hear the user through `rec`, whose events arrive on `events`.
pub(crate) fn listen_to(inner: &Arc<Inner>, rec: Arc<dyn Recognizer>, events: Receiver<VoiceEvent>) {
    let _ = inner.voice.set(rec);
    crate::headstart::warm(inner);
    let pump = inner.clone();
    std::thread::Builder::new().name("glide-voice-events".into()).spawn(move || run(&pump, &events)).expect("spawn voice pump");
    let ticker = inner.clone();
    std::thread::Builder::new().name("glide-voice-endpoint".into()).spawn(move || endpoint(&ticker)).expect("spawn voice endpoint");
}

/// With Claude or Codex as the agent, its own voice input has the last word on what was said; with
/// any other, speech stays Apple's, on this Mac (and with `GLIDE_AGENT_VOICE=off`, always). Called
/// when the provider may have changed.
pub(crate) fn follow_provider(inner: &Arc<Inner>) {
    let Some(rec) = inner.voice.get() else { return };
    let wanted = std::env::var("GLIDE_AGENT_VOICE").ok();
    let injected = ["GLIDE_VOICE_INJECT", "GLIDE_VOICE_INJECT_DIR"].iter().any(|v| std::env::var_os(v).is_some());
    let ear = match inner.provider().dictation().filter(|_| wanted.as_deref() != Some("off")) {
        // A recording fed in by a test isn't in the room for Claude Code's own mic to hear, unless
        // the test brings its own `claude`.
        Some(Dictation::ClaudeCode { binary, path }) if wanted.is_some() || !injected => {
            Some(Ear::Claude(ClaudeCode { binary: wanted.unwrap_or(binary), path, dir: inner.support_dir.join("dictation") }))
        }
        Some(Dictation::CodexLive { binary, launch }) => {
            let launch = move || launch().map(|l| Launch { args: l.args, env: l.env, cwd: l.cwd });
            Some(Ear::Codex(Codex { binary, launch: Arc::new(launch) }))
        }
        _ => None,
    };
    rec.use_agent(ear);
    // The judge runs on the provider's fastest model: a new one's session starts now.
    crate::headstart::warm(inner);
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

/// Listen hands-free if not already (training to the user's voice needs the mic).
pub(crate) fn listen(inner: &Arc<Inner>) {
    if inner.read(|s| s.voice.mic_blocked) {
        open_mic_settings();
        return;
    }
    set_hands_free(inner, true);
}

/// Turn hands-free off (the mic as it was before a training session).
pub(crate) fn stop_listening(inner: &Arc<Inner>) {
    set_hands_free(inner, false);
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

/// How many of the user's turns are still on their way: one settling its last words, and one
/// being said (words heard, or the talk key held). Sound alone doesn't count: a noisy room
/// is always loud. A training session that ends then owns them.
pub(crate) fn turns_in_flight(s: &State) -> u8 {
    let settling = !s.closing.is_empty();
    let live = !s.transcript.is_empty()
        || matches!(s.talk, Talk::Held { .. })
        || s.voice.state == VoiceState::Finishing && !settling;
    u8::from(settling) + u8::from(live)
}

/// Hold a screen action while the user talks, so their words land first (up to a few seconds).
pub fn wait_until_quiet(inner: &Inner) {
    let started = std::time::Instant::now();
    while inner.read(|s| user_talking(s, inner.now_ms()) && !headstart::under_way(s)) && started.elapsed() < MAX_HOLD {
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
            VoiceEvent::Early { text, .. } => t.voice("early", Some(text), None),
            VoiceEvent::Final { text, alts, .. } => t.voice("final", Some(&[text.as_str()].into_iter().chain(alts.iter().map(String::as_str)).collect::<Vec<_>>().join(" | ")), None),
            VoiceEvent::Ended { finalize_ms, .. } => t.voice("ended", None, Some(*finalize_ms)),
            VoiceEvent::Ready { .. } => t.voice("ready", None, None),
            VoiceEvent::Status(what) | VoiceEvent::Source(what) => t.voice("status", Some(what), None),
            VoiceEvent::Injected { playing } => t.voice(if *playing { "injecting" } else { "injected" }, None, None),
            _ => {}
        }
    }
    match ev {
        VoiceEvent::Ready { .. } => {
            // App names are what people say that a recognizer gets wrong ("text edit"); what's open
            // and on screen follows as it's read.
            crate::places::hint(inner);
            inner.update_quiet(|s| {
                s.reading_screen = true;
                false
            });
            read_screen(inner);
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
        VoiceEvent::Partial { u, text, .. } => {
            inner.update(|s| {
            let before = word_count(&s.transcript.text());
            words(s, u, &text, false);
            still_talking(s, u, before, now);
            });
            headstart::on_words(inner);
        }
        VoiceEvent::Early { u, text } => {
            inner.update_quiet(|s| {
                s.early = (u, text);
                false
            });
            headstart::on_words(inner);
        }
        VoiceEvent::Final { u, text, alts, .. } => {
            inner.update(|s| settled(s, u, &text, &alts));
            headstart::on_words(inner);
        }
        // What the end-of-turn model said about the pause it was asked about. Traced whether or
        // not it's used (Settings::smart_turn), to measure it on the user's own speech.
        VoiceEvent::Turn { p } => {
            inner.update_quiet(|s| {
                if let Some((_, answer @ None)) = &mut s.turn_judged {
                    *answer = Some(p);
                }
                false
            });
            if let Some(t) = &inner.trace {
                let words = inner.read(|s| s.transcript.text());
                t.voice("turn", Some(&format!("{p:.2} {words}")), None);
            }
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
                s.utt = None;
                s.voice.text.clear();
                s.voice.level = 0.0;
                after_utterance(s)
            });
            headstart::over(inner);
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
            s.voice.hands_free = false;
            s.voice.state = VoiceState::Off;
            s.voice.text.clear();
            s.voice.mic_blocked |= permission;
            s.feed.push(FeedKind::Error, message);
            });
            headstart::over(inner);
        }
        VoiceEvent::Exited => {
            inner.update(|s| {
                s.talk = Talk::Idle;
                s.voice = glide_core::VoiceView { state: VoiceState::Unavailable("Voice input stopped.".into()), ..Default::default() };
            });
            headstart::over(inner);
        }
        VoiceEvent::Source(by) => {
            inner.update_quiet(|s| {
                s.heard_by = Some(by);
                false
            });
        }
        VoiceEvent::Status(_) | VoiceEvent::Injected { .. } | VoiceEvent::Audio(_) => {}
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

/// New words in the live turn say the user is still talking, however softly they said them:
/// the pause that ends the turn counts from them too, not only from loud sound.
fn still_talking(s: &mut State, u: u64, words_before: usize, now: u64) {
    if s.utt == Some(u) && word_count(&s.transcript.text()) > words_before {
        s.last_loud_ms = s.last_loud_ms.max(now);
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

/// The input level now: sound loud enough, and near enough, counts as the user talking.
fn level(s: &mut State, rms: f32, now: u64) {
    s.voice.level = (rms * 8.0).min(1.0);
    if rms > LOUD {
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

pub(crate) fn word_count(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// Speaking again this soon after a turn ended on a pause: it was cut off, not done.
const CUT_OFF_WITHIN_MS: u64 = 1_200;

/// Hands-free: has the speaker paused long enough, for what they've said, to end the turn?
fn turn_over(s: &State, now_ms: u64) -> bool {
    let text = s.transcript.text();
    let mut wait = glide_core::turn_ends_after_ms_paced(&text, s.arrows_in_play(now_ms), &s.pacing);
    if s.smart_turn && sounds_finished(s, &text, now_ms) {
        wait = wait.min(TURN_SHORT_MS);
    }
    s.talk == Talk::HandsFree
        && s.voice.state == VoiceState::Listening
        && s.utt.is_some()
        && !s.transcript.is_empty()
        && s.closing.is_empty()
        && now_ms.saturating_sub(s.last_loud_ms) > wait
}

/// The end-of-turn model is asked this far into a pause.
const TURN_PROBE_MS: u64 = 200;
/// It has to be this sure the turn is finished…
const TURN_DONE: f32 = 0.9;
/// …to end the turn after this much quiet instead of the learned wait.
const TURN_SHORT_MS: u64 = 400;

/// Words that don't trail off ("open Chrome", "remove this note."): the only pauses the
/// end-of-turn model may shorten. "Open Safari and…" waits as long as it always did.
pub(crate) fn may_end_early(text: &str, arrows: bool) -> bool {
    matches!(glide_core::pause_kind(text, arrows), glide_core::Pause::Learned(glide_core::PauseKind::Sentence | glide_core::PauseKind::Open))
}

/// Ask the end-of-turn model about this pause now? Once per pause, after `TURN_PROBE_MS` of
/// quiet, when the words may end early.
fn ask_turn_model(s: &State, now_ms: u64) -> bool {
    s.talk == Talk::HandsFree
        && s.voice.state == VoiceState::Listening
        && s.utt.is_some()
        && !s.transcript.is_empty()
        && s.closing.is_empty()
        && s.last_loud_ms != 0
        && now_ms.saturating_sub(s.last_loud_ms) >= TURN_PROBE_MS
        && s.turn_judged.map(|j| j.0) != Some(s.last_loud_ms)
        && may_end_early(&s.transcript.text(), s.arrows_in_play(now_ms))
}

/// The model heard this pause (no sound since) as the end of a turn whose words may end early.
fn sounds_finished(s: &State, text: &str, now_ms: u64) -> bool {
    matches!(s.turn_judged, Some((at, Some(p))) if at == s.last_loud_ms && p >= TURN_DONE) && may_end_early(text, s.arrows_in_play(now_ms))
}

/// The live utterance as the quicker recognizer has it.
fn early_words(s: &State) -> String {
    if s.utt == Some(s.early.0) { s.early.1.clone() } else { String::new() }
}

/// End the turn: its words settle aside (and go once settled) while the mic takes the next.
fn close_turn(s: &mut State) {
    // A pause held for words that didn't come before the turn ended: not one they went on after.
    s.pause = None;
    s.closing = std::mem::take(&mut s.transcript);
    s.closing_early = early_words(s);
    s.utt = None;
    s.voice.text.clear();
}

/// A hands-free turn has settled its last words (the mic is already on the next one): send it.
fn turn_settled(inner: &Arc<Inner>) {
    let (readings, arrows) = inner.read(|s| (s.closing.readings(), s.arrows_in_play(inner.now_ms())));
    // Training: a phrase read aloud, as the recognizer heard it (before any correction).
    if !crate::training::heard(inner, &readings) {
        let text = understood(inner, &readings, arrows);
        if worth_sending(&text, true, arrows) {
            headstart::ready(inner);
            route::submit(inner, &text);
        }
    }
    headstart::over(inner);
    // Cleared only now, so an action held for the speaker resumes once the words are noted.
    inner.update(|s| s.closing = Default::default());
}

/// The mic closed and the utterance is complete: send it, then listen again if the mic is on.
fn finished(inner: &Arc<Inner>) {
    // Words go to the router while the voice still reads as Finishing, so an action held for
    // the speaker only resumes once the words are noted (and the revision gate catches it).
    let readings = inner.update(|s| {
        s.closing_early = early_words(s);
        s.utt = None;
        std::mem::take(&mut s.transcript).readings()
    });
    let (hands_free, arrows) = inner.read(|s| (s.opened_hands_free, s.arrows_in_play(inner.now_ms())));
    if !crate::training::heard(inner, &readings) {
        let text = understood(inner, &readings, arrows);
        if worth_sending(&text, hands_free, arrows) {
            headstart::ready(inner);
            route::submit(inner, &text);
        }
    }
    headstart::over(inner);
    let again = inner.update(|s| {
        s.voice.text.clear();
        s.voice.level = 0.0;
        after_utterance(s)
    });
    if again {
        restart(inner);
    }
}

/// What was said, as it goes on: the recognizer's reading (or one of its others) that best
/// names what Glide knows (apps, keys, its commands, what's on screen), close mishearings of
/// those corrected ("launch Sigma" → "launch Figma"), and app names it split ("text, edit")
/// joined back. Mid-game, a short reading that isn't a direction gives way to one of the
/// others that is ("Dow now" → "Down.").
fn understood(inner: &Inner, readings: &[String], arrows_in_play: bool) -> String {
    let (text, heard) = corrected(inner, readings, arrows_in_play, true);
    let early = inner.update(|s| std::mem::take(&mut s.closing_early));
    if let Some(mut heard) = heard {
        if let Some(other) = crate::places::heard_a_place(inner, &early, readings) {
            heard.alts.insert(0, other);
        }
        // Which recognizer had the last word: for this request only, not the words said next.
        inner.update_quiet(|s| {
            heard.by = s.heard_by.take();
            s.heard = Some(heard);
            false
        });
    }
    text
}

/// [`understood`], noting nothing; `traced`: what it corrected goes in the trace (not for words
/// still being said, read again with every partial).
pub(crate) fn corrected(inner: &Inner, readings: &[String], arrows_in_play: bool, traced: bool) -> (String, Option<crate::state::Heard>) {
    let trace = inner.trace.as_ref().filter(|_| traced);
    let Some(first) = readings.first().filter(|t| !t.trim().is_empty()) else { return (String::new(), None) };
    if arrows_in_play {
        if let Some(arrow) = arrow_reading(readings) {
            if let Some(t) = trace {
                t.voice("understood", Some(&format!("{first} → {arrow}")), Some(1));
            }
            return (arrow.clone(), None);
        }
    }
    let apps = glide_desktop::apps::app_names();
    let screen = inner.read(|s| s.screen_words.clone());
    let mut vocab = glide_core::vocab::Vocab::for_glide(&apps, &screen);
    vocab.with_words(crate::soundalikes::in_word_list);
    crate::learning::refresh(inner);
    // What this user corrected before (a few hundred entries at most: microseconds).
    vocab.add_learned(inner.learned.lock().unwrap_or_else(|p| p.into_inner()).as_pairs());
    // Names heard ahead of time (glide_core::soundalike): after the user's own, which win.
    vocab.add_learned(inner.heard_names.lock().unwrap_or_else(|p| p.into_inner()).pairs());
    let fixed = glide_core::vocab::correct(readings, &vocab);
    if let Some(t) = trace {
        if fixed.text != *first {
            t.voice("understood", Some(&format!("{first} → {}", fixed.text)), Some(fixed.from as u64));
        }
    }
    let text = glide_core::join_names(&fixed.text, &apps);
    let heard = crate::state::Heard { by: None, first: first.clone(), alts: readings[1..].to_vec(), fixes: fixed.fixes, text: text.clone(), at_ms: inner.now_ms() };
    (text, Some(heard))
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
        crate::places::read(&reading.0);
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
    // A lone word is an answer or a name ("Close", "Chrome"), unless it's a filler.
    let word = text.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    !LONE_FILLERS.contains(&word.as_str())
}

/// Sounds people make between thoughts, not words for Glide.
const LONE_FILLERS: &[&str] = &["um", "uh", "hmm", "hm", "mm", "mhm", "ah", "oh", "er", "erm", "huh", "uhm"];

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

/// The recognizer hears this long ahead that a pause is about to end the turn.
const SOON_MS: u64 = 300;

/// Hands-free: end the turn once the speaker has paused for as long as their words call for
/// ([`glide_core::turn_ends_after_ms`]). The mic stays open for what they say next.
fn endpoint(inner: &Arc<Inner>) {
    // The pause (by its last sound) the recognizer was told about.
    let mut told = 0;
    while !inner.is_closed() {
        std::thread::sleep(Duration::from_millis(40));
        let now = inner.now_ms();
        let mut heard = None;
        let mut unsaved = None;
        let smart = inner.settings().smart_turn;
        let mut ask = false;
        let mut soon = false;
        inner.update_quiet(|s| {
            s.smart_turn = smart;
            ask = ask_turn_model(s, now);
            if ask {
                s.turn_judged = Some((s.last_loud_ms, None));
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
            soon = !over && s.last_loud_ms != told && turn_over(s, now + SOON_MS);
            if soon {
                told = s.last_loud_ms;
            }
            unsaved = s.pauses.take_unsaved().map(|text| (text, s.pacing));
            over
        });
        if ask {
            if let Some(rec) = inner.voice.get() {
                rec.judge_turn();
            }
        }
        if soon {
            if let Some(rec) = inner.voice.get() {
                rec.soon();
            }
        }
        if let Some((text, pacing)) = unsaved {
            if let Some(t) = &inner.trace {
                t.voice("pacing", Some(&format!("{pacing:?}")), None);
            }
            crate::learning::save_pauses(inner.support_dir.clone(), text);
        }
        headstart::on_quiet(inner, now);
        headstart::think_ahead(inner, now);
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


    fn readings(r: &[&str]) -> Vec<String> {
        r.iter().map(|s| s.to_string()).collect()
    }

    /// One settled piece as the helper reported it: text, loud share, peak, each word's peak.
    type Piece = (&'static str, f32, f32, &'static [(&'static str, f32)]);

    /// The user's own words, recorded at their Mac (2026-12-19, built-in mic, nobody else in the
    /// room), fed through the event pump as the helper reported them: every word must reach the
    /// agent. The quiet ends of sentences (" profile.": loud 0.21 of its audio, peak 0.036) and
    /// quietly said words ("to ": peak 0.008) were dropped as a voice from across the room.
    #[test]
    fn every_word_the_user_says_at_the_mac_is_kept() {
        let said: &[(&str, &[Piece])] = &[
            ("Go to my profile.", &[
                ("Go to", 1.0, 0.0651, &[("Go", 0.0651), (" to", 0.0370)]),
                (" my", 1.0, 0.0370, &[(" my", 0.0370)]),
                (" profile.", 0.213, 0.0362, &[(" profile.", 0.0362)]),
            ]),
            ("Remove, please type what I'm saying, type clothes.", &[
                ("Remove, please", 0.353, 0.0749, &[("Remove,", 0.0207), (" please", 0.0749)]),
                (" type what I'm", 1.0, 0.0926, &[(" type", 0.0926), (" what", 0.0405), (" I'm", 0.0479)]),
                (" saying, type", 0.579, 0.0524, &[(" saying,", 0.0479), (" type", 0.0524)]),
                (" clothes.", 1.0, 0.0678, &[(" clothes.", 0.0678)]),
            ]),
            ("Type what I'm gonna say right now. Okay? Say okay.", &[
                ("Type what", 0.701, 0.0537, &[("Type", 0.0537), (" what", 0.0511)]),
                (" I'm gonna say right", 0.663, 0.0263, &[(" I'm", 0.0208), (" gonna", 0.0263), (" say", 0.0263), (" right", 0.0164)]),
                (" now.", 0.026, 0.0136, &[(" now.", 0.0136)]),
                (" Okay?", 0.840, 0.0305, &[(" Okay?", 0.0305)]),
                (" Say okay.", 0.673, 0.0389, &[(" Say ", 0.0389), ("okay.", 0.0304)]),
            ]),
            ("This is the word I want to say.", &[
                ("This is the ", 0.813, 0.0413, &[("This ", 0.0344), ("is ", 0.0344), ("the ", 0.0413)]),
                ("word ", 0.114, 0.0413, &[("word ", 0.0413)]),
                ("I ", 0.801, 0.0271, &[("I ", 0.0271)]),
                ("want ", 0.082, 0.0160, &[("want ", 0.0160)]),
                ("to say.", 0.598, 0.0240, &[("to ", 0.0081), ("say.", 0.0240)]),
            ]),
        ];
        let dir = std::env::temp_dir().join(format!("glide-near-{}", std::process::id()));
        let inner = Arc::new(Inner::new(Arc::new(Broken), Default::default(), dir.clone()));
        for (u, (whole, pieces)) in (1..).zip(said.iter()) {
            inner.update_quiet(|s| {
                *s = hands_free();
                s.opened_hands_free = true;
                s.utt = Some(u);
                false
            });
            for (text, loud, peak, words) in pieces.iter() {
                let words = words.iter().map(|(w, p)| (w.to_string(), *p)).collect();
                let loudness = Some(glide_voice::Loudness { loud: *loud, peak: *peak });
                on_event(&inner, VoiceEvent::Final { u, text: text.to_string(), loudness, alts: vec![], words });
            }
            assert_eq!(inner.read(|s| s.transcript.text()), *whole);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A word said on its own goes to the agent: "Close" was the answer to what to type.
    #[test]
    fn a_lone_word_is_sent() {
        for w in ["Close.", "Remove", "Chrome."] {
            assert!(worth_sending(w, true, false), "{w}");
        }
        for w in ["Um.", "Hmm", "uh"] {
            assert!(!worth_sending(w, true, false), "{w}: a filler");
        }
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
        let inner = Arc::new(Inner::new(Arc::new(Broken), Default::default(), crate::testing::own_dir()));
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
        words(&mut s, 1, "open notes", true);
        assert_eq!(s.transcript.text(), "open notes");
    }

    #[test]
    fn a_pause_that_sounds_finished_ends_the_turn_soon() {
        let mut s = hands_free();
        s.last_loud_ms = 1_000;
        words(&mut s, 1, "Open chrome", false);
        // Asked once, 200 ms into the pause.
        assert!(!ask_turn_model(&s, 1_100));
        assert!(ask_turn_model(&s, 1_200));
        s.turn_judged = Some((1_000, None));
        assert!(!ask_turn_model(&s, 1_300), "once a pause");
        s.turn_judged = Some((1_000, Some(0.97)));
        // Off: only traced; the learned wait for words with no end mark.
        assert!(!turn_over(&s, 1_500));
        s.smart_turn = true;
        assert!(!turn_over(&s, 1_350));
        assert!(turn_over(&s, 1_450), "400 ms after a pause that sounds finished");
        // Not sure enough: the learned wait.
        s.turn_judged = Some((1_000, Some(0.6)));
        assert!(!turn_over(&s, 1_500));
        // It heard an earlier pause: the user spoke since.
        s.turn_judged = Some((1_000, Some(0.99)));
        s.last_loud_ms = 1_200;
        assert!(!turn_over(&s, 1_700));
    }

    #[test]
    fn words_that_trail_off_wait_whatever_the_sound() {
        let mut s = hands_free();
        s.smart_turn = true;
        s.last_loud_ms = 1_000;
        words(&mut s, 1, "Open Safari and", false);
        assert!(!ask_turn_model(&s, 1_300), "not even asked");
        s.turn_judged = Some((1_000, Some(0.99)));
        assert!(!turn_over(&s, 2_000));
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
    fn the_mic_turns_off_and_on_whatever_the_agent_is_doing() {
        struct Deaf;
        impl Recognizer for Deaf {
            fn start(&self) {}
            fn next(&self) {}
            fn stop(&self) {}
            fn cancel(&self) {}
            fn set_context(&self, _: &[String]) {}
        }
        use glide_core::Phase;
        for phase in [Phase::Thinking, Phase::Acting, Phase::Waiting, Phase::Paused { took_over: false }, Phase::Offline { reason: String::new() }] {
            let dir = std::env::temp_dir().join(format!("glide-mic-{}", std::process::id()));
            let inner = Arc::new(Inner::new(Arc::new(crate::testing::NoScreen), Default::default(), dir));
            let _ = inner.voice.set(Arc::new(Deaf));
            inner.update(|s| s.phase = phase.clone());
            set_hands_free(&inner, true);
            assert!(inner.read(|s| s.voice.is_listening()), "{phase:?}");
            toggle_hands_free(&inner);
            assert!(inner.read(|s| !s.voice.is_listening() && !s.voice.hands_free && s.phase == phase), "{phase:?}");
            toggle_hands_free(&inner);
            assert!(inner.read(|s| s.voice.is_listening() && s.phase == phase), "{phase:?}");
        }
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
