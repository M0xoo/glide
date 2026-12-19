//! The status dot and the few buttons the line ever shows: Stop while working, Continue when
//! paused, the answers to an open question, Grant during setup, Send when there's text, else
//! the mic (hands-free voice; holding Right ⌥ talks without it).

use super::widgets::{button, dot};
use super::{composer, Panel};
use crate::theme::{self, font};
use glide_core::{Phase, VoiceState};
use rune::{col, el, row, text, Color, El};

/// The dot left of the input; it is also where you grab the panel to move it. While the user
/// talks it is the level meter.
pub fn status_dot(s: &Panel) -> El {
    let v = &s.snap.voice;
    if s.shows_listening() {
        let d = 8.0 + 8.0 * v.level;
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
    if !s.snap.permissions.all_granted() {
        return vec![button("grant", "Grant", true, |s: &mut Panel| s.with_engine(|e| e.request_permissions()))];
    }
    let typed = !s.draft.text.trim().is_empty();
    let voice = &s.snap.voice;
    let has_voice = !matches!(voice.state, VoiceState::Unavailable(_));
    match &s.snap.phase {
        Phase::Paused { .. } => vec![button("continue", "Continue", true, |s: &mut Panel| s.with_engine(|e| e.resume()))],
        _ if voice.hands_free => vec![mic(s)],
        // Waiting on the user's answer: the card has the buttons; the line is for typing or talking.
        p if p.is_busy() && !typed && s.snap.review.is_none() => vec![button("stop", "Stop", false, |s: &mut Panel| s.with_engine(|e| e.stop()))],
        _ if typed || !has_voice => vec![send(s)],
        _ => vec![mic(s)],
    }
}

/// Hands-free voice on/off. Accent while on; dimmed when macOS refused the mic (a press opens
/// the setting).
fn mic(s: &Panel) -> El {
    let v = &s.snap.voice;
    let (fill, ink) = if v.hands_free { (theme::accent(), theme::BLACK.alpha(0.86)) } else { (theme::INK.alpha(0.08), theme::text_dim()) };
    let ink = if v.mic_blocked { theme::text_faint() } else { ink };
    let capsule = el().size(7.0, 11.0).radius(3.5).fill(ink);
    let stand = el().size(9.0, 1.6).radius(0.8).fill(ink);
    let glyph = col().gap(2.0).items_center().child(capsule).child(stand);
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
        .on_press(|s: &mut Panel| s.with_engine(|e| e.toggle_voice()))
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
