//! The status dot and the few buttons the line ever shows: Stop while working, Done and Continue
//! when paused, Grant during setup, Set up when the agent can't run, Send when there's text; and
//! always the mic (hands-free voice; holding Right ⌥ talks without it).

use super::widgets::{button, dot};
use super::{composer, Panel};
use crate::theme::{self, font};
use glide_core::{Phase, VoiceState};
use rune::{col, el, row, text, Color, El};

/// The dot left of the input; it is also where you grab the panel to move it. Listening, it
/// stirs with the room's sound until there's a voice, and the wave takes over.
pub fn status_dot(s: &Panel) -> El {
    let v = &s.snap.voice;
    if s.shows_listening() {
        // The wave beside it moves with the voice; two things doing so would fight.
        let d = if s.shows_wave() { 10.0 } else { 8.0 + 8.0 * v.level };
        let meter = el().size(d, d).radius(d / 2.0).fill(theme::accent()).motion(theme::SNAPPY);
        let meter = if v.state == VoiceState::Finishing { meter.looping(rune::LoopSpec::opacity(0.8, 0.0, 0.4, 1.0)) } else { meter };
        return el().key("status").size(16.0, 30.0).center().child(meter);
    }
    let (color, pulse) = match &s.snap.phase {
        _ if s.snap.review.is_some() => (theme::warn(), true),
        Phase::Starting => (theme::text_faint(), true),
        Phase::Idle if !s.snap.permissions.all_granted() => (theme::warn(), false),
        Phase::Idle => (theme::success(), false),
        Phase::Thinking | Phase::Acting => (theme::accent(), true),
        Phase::Waiting | Phase::Paused { .. } => (theme::warn(), false),
        Phase::Offline { .. } => (theme::danger(), false),
    };
    el().key("status").size(16.0, 30.0).center().child(dot(color, pulse))
}

pub fn view(s: &Panel) -> Vec<El> {
    let mut out = main_buttons(s);
    // Always last, whatever Glide is doing: turning the mic off is never more than a click away.
    out.extend(mic(s));
    out
}

fn main_buttons(s: &Panel) -> Vec<El> {
    if !s.snap.permissions.all_granted() {
        return vec![button("grant", "Grant", true, |s: &mut Panel| s.with_engine(|e| e.request_permissions()))];
    }
    let typed = !s.draft.text.trim().is_empty();
    let has_voice = !matches!(s.snap.voice.state, VoiceState::Unavailable(_));
    match &s.snap.phase {
        // Typing something new: that's what comes next, not the task it was on.
        _ if typed && s.snap.review.is_some() => vec![send(s)],
        _ if typed => vec![pick(s), send(s)],
        // On with it, or done with it.
        Phase::Paused { .. } => vec![
            button("drop", "Done", false, |s: &mut Panel| s.with_engine(|e| e.drop_task())),
            button("continue", "Continue", true, |s: &mut Panel| s.with_engine(|e| e.resume())),
        ],
        // Waiting on the user's answer: the card has the buttons; the line is for typing or talking.
        _ if s.snap.review.is_some() && has_voice => vec![],
        _ if s.snap.review.is_some() => vec![send(s)],
        // The agent can't run (signed out, no key, Ollama not running): the Model sheet fixes it.
        Phase::Offline { .. } => vec![pick(s), button("set-up", "Set up", true, |_: &mut Panel| crate::settings::show())],
        // Beside a chip there's no room to point (⌥⇧Space still does).
        p if p.is_busy() => {
            let stop = button("stop", "Stop", false, |s: &mut Panel| s.with_engine(|e| e.stop()));
            if s.shows_side_chip() { vec![stop] } else { vec![pick(s), stop] }
        }
        // Pointing Glide at something: only when there's nothing else to answer first.
        _ if has_voice => vec![pick(s)],
        _ => vec![pick(s), send(s)],
    }
}

/// Hands-free voice on/off. Accent while on; dimmed when macOS refused the mic (a press opens
/// the setting). `None` only where voice can't work at all.
fn mic(s: &Panel) -> Option<El> {
    let v = &s.snap.voice;
    if matches!(v.state, VoiceState::Unavailable(_)) {
        return None;
    }
    let (fill, ink) = if v.hands_free { (theme::accent(), theme::BLACK.alpha(0.86)) } else { (theme::INK.alpha(0.08), theme::text_dim()) };
    let ink = if v.mic_blocked { theme::text_faint() } else { ink };
    let capsule = el().size(7.0, 11.0).radius(3.5).fill(ink);
    let stand = el().size(9.0, 1.6).radius(0.8).fill(ink);
    let glyph = col().gap(2.0).items_center().child(capsule).child(stand);
    Some(
        row()
            .key("mic")
            .role("button")
            .label(if v.hands_free { "Stop listening" } else { "Talk to Glide (or hold right ⌥)" })
            .size(30.0, 30.0)
            .center()
            .radius(15.0)
            .fill(fill)
            .press_scale(0.92)
            .no_window_drag()
            .child(glyph)
            .on_press(|s: &mut Panel| s.with_engine(|e| e.toggle_voice())),
    )
}

/// Pick something on screen to ask about (⌥⇧Space): a dashed corner frame, faint until used.
fn pick(s: &Panel) -> El {
    let on = s.picking || s.snap.stage.picked.is_some();
    let ink = if on { theme::accent() } else { theme::text_faint() };
    // A selection's four corners: each an L of two short bars.
    let (side, arm, t) = (14.0, 4.5, 1.6);
    let bar = |x: f32, y: f32, w: f32, h: f32| el().absolute(x, y).size(w, h).radius(t / 2.0).fill(ink);
    let mut frame = el().size(side, side);
    for (x, y) in [(0.0, 0.0), (side - arm, 0.0), (0.0, side - t), (side - arm, side - t)] {
        frame = frame.child(bar(x, y, arm, t));
    }
    for (x, y) in [(0.0, 0.0), (side - t, 0.0), (0.0, side - arm), (side - t, side - arm)] {
        frame = frame.child(bar(x, y, t, arm));
    }
    row()
        .key("pick")
        .role("button")
        .label("Point at something to ask about (⌥⇧Space)")
        .size(26.0, 30.0)
        .center()
        .radius(13.0)
        .press_scale(0.92)
        .no_window_drag()
        .child(frame)
        .on_press(|_: &mut Panel| crate::picker::toggle())
}

/// Something Glide has going on the side, in the line: a mark, the time so far (a click on it
/// opens `watch_tip`, which says what it is) and × to stop it.
fn side_chip(key: &str, says: String, stop_label: &str, id: u64, mark: Option<El>, label: String, stop: impl Fn(&mut Panel) + 'static) -> El {
    let time = row()
        .key(format!("{key}-time"))
        .role("button")
        .label(says)
        .h(22.0)
        .gap(5.0)
        .items_center()
        .children(mark)
        .child(text(label).font(font::LABEL).color(theme::accent()).font_features([(*b"tnum", 1)]))
        .on_press(move |s: &mut Panel| s.watch_tip = if s.watch_tip == Some(id) { None } else { Some(id) });
    let stop = row()
        .key(format!("{key}-stop"))
        .role("button")
        .label(stop_label.to_string())
        .size(14.0, 22.0)
        .center()
        .child(text("×").font(font::LABEL).color(theme::text_dim()))
        .on_press(move |s: &mut Panel| {
            s.watch_tip = None;
            stop(s);
        });
    row()
        .key(format!("{key}-chip"))
        .h(22.0)
        .pl(8.0)
        .pr(4.0)
        .gap(3.0)
        .items_center()
        .radius(11.0)
        .fill(theme::accent().alpha(0.16))
        .no_window_drag()
        .child(time)
        .child(stop)
        .transition(rune::Transition::opacity())
}

/// A stronger model on a hard question (the agent's `ask_expert` tool): its name and the time
/// so far. The newest when there are several; the tip lists them all.
pub fn expert_chip(s: &Panel) -> Option<El> {
    let t = s.snap.thinking.last()?;
    let (id, others) = (t.id, s.snap.thinking.len() - 1);
    let label = if others > 0 { format!("{} {} +{others}", t.model, t.clock()) } else { format!("{} {}", t.model, t.clock()) };
    Some(side_chip("expert", t.sentence(), &format!("Stop {}", t.model), id, None, label, move |s| s.with_engine(|e| e.stop_expert(id))))
}

/// A watch running (the agent's `watch` tool): an eye and the time so far, in the line. The
/// time shows what it waits for (`watch_tip`); × stops it. The newest watch when there are
/// several; the tip lists them all.
pub fn watch_chip(s: &Panel) -> Option<El> {
    let w = s.snap.watching.last()?;
    let (id, others) = (w.id, s.snap.watching.len() - 1);
    let clock = if others > 0 { format!("{} +{others}", w.clock()) } else { w.clock() };
    let eye = el()
        .size(12.0, 8.0)
        .radius(4.0)
        .border(1.5, theme::accent())
        .center()
        .child(el().size(3.0, 3.0).radius(1.5).fill(theme::accent()));
    Some(side_chip("watch", w.sentence(), "Stop watching", id, Some(eye), clock, move |s| s.with_engine(|e| e.stop_watch(id))))
}

/// What the watches wait for and the experts work on, opened by a click on a chip's time: one
/// quiet line each.
pub fn watch_tip(s: &Panel) -> Option<El> {
    let open = s.watch_tip?;
    let lines: Vec<(u64, String)> = s.snap.thinking.iter().rev().map(|t| (t.id, t.sentence())).chain(s.snap.watching.iter().rev().map(|w| (w.id, w.sentence()))).collect();
    if !lines.iter().any(|(id, _)| *id == open) {
        return None;
    }
    Some(
        col()
            .key("watch-tip")
            .w_full()
            .px(16.0)
            .pt(10.0)
            .pb(2.0)
            .gap(3.0)
            .children(lines.into_iter().map(|(_, line)| text(line).font(font::DETAIL).color(theme::text_dim()).wrap().max_lines(2)))
            .transition(rune::Transition::opacity()),
    )
}

/// What's picked, as a chip in the line; its × lets go of it.
pub fn picked_chip(s: &Panel) -> Option<El> {
    let p = s.snap.stage.picked.as_ref()?;
    Some(
        row()
            .key("picked-chip")
            .role("button")
            .label("Stop pointing at it")
            .h(22.0)
            .pl(8.0)
            .pr(6.0)
            .gap(4.0)
            .items_center()
            .radius(11.0)
            .fill(theme::accent().alpha(0.16))
            .no_window_drag()
            .child(text(p.label()).font(font::LABEL).color(theme::accent()))
            .child(text("×").font(font::LABEL).color(theme::text_dim()))
            .on_press(|s: &mut Panel| s.with_engine(|e| e.clear_pick())),
    )
}

fn send(s: &Panel) -> El {
    let ready = !s.draft.text.trim().is_empty();
    let (fill, ink): (Color, Color) = if ready { (theme::accent(), theme::BLACK.alpha(0.86)) } else { (theme::INK.alpha(0.08), theme::text_faint()) };
    row()
        .key("send")
        .role("button")
        .label("Send")
        .size(30.0, 30.0)
        .center()
        .radius(15.0)
        .fill(fill)
        .press_scale(0.92)
        .no_window_drag()
        .child(text("↑").font(font::LABEL).color(ink))
        .on_press(composer::submit)
}
