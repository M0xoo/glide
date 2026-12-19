//! The user's own input while Glide drives: moving the mouse or typing takes control back
//! (pause); Escape twice stops. Decided here by rules, never by the model. The push-to-talk key
//! goes to voice input instead.

use crate::engine;
use crate::inner::Inner;
use crate::voice;
use glide_core::Point;
use glide_desktop::UserSignal;
use std::sync::Arc;

/// Pointer movement smaller than this (points) from where Glide left it is noise.
const JITTER: f64 = 8.0;

pub fn on_signal(inner: &Arc<Inner>, signal: UserSignal) {
    match signal {
        UserSignal::TalkKey(down) => return voice::talk_key(inner, down),
        UserSignal::Keyboard | UserSignal::EscapeTwice => voice::typed(inner),
        UserSignal::Pointer(_) => {}
    }
    let take_over = inner.read(|s| {
        let driving = s.stage.driving && s.phase.is_busy();
        match signal {
            UserSignal::EscapeTwice => Some(false),
            _ if !driving => None,
            UserSignal::Keyboard => (!s.panel_has_keys).then_some(true),
            UserSignal::TalkKey(_) => None,
            UserSignal::Pointer(p) => {
                let on_panel = s.panel.is_some_and(|r| r.intersects(&glide_core::Rect::around(p, 1.0)));
                let moved = s.stage.cursor.is_none_or(|c| distance(c, p) > JITTER);
                (!on_panel && moved).then_some(true)
            }
        }
    });
    if let Some(took_over) = take_over {
        if let Some(t) = &inner.trace {
            let cursor = inner.read(|s| s.stage.cursor);
            t.takeover(&format!("{signal:?}"), cursor.map(|c| (c.x, c.y)));
        }
        engine::pause(inner, took_over);
    }
}

fn distance(a: Point, b: Point) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}
