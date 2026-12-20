//! The user's own input while Glide drives: moving the mouse or typing takes control back
//! (pause); Escape twice stops. Decided here by rules, never by the model. The push-to-talk key
//! goes to voice input instead.

use crate::engine;
use crate::inner::Inner;
use crate::voice;
use glide_core::Point;
use glide_desktop::UserSignal;
use std::sync::Arc;

/// Pointer movement smaller than this (points) from where Glide left it is noise: a hand
/// brushing the trackpad moved it 9 pt and paused a game mid-run. Taking over moves it far more.
const JITTER: f64 = 24.0;

pub fn on_signal(inner: &Arc<Inner>, signal: UserSignal) {
    match signal {
        UserSignal::TalkKey(down) => return voice::talk_key(inner, down),
        UserSignal::Keyboard | UserSignal::EscapeTwice => voice::typed(inner),
        UserSignal::Pointer(_) => {}
    }
    // The user's own hands (Glide's pointer stays where it left it, so a move away from there is
    // theirs): a watch's script stops, and none starts for a moment.
    let theirs = match signal {
        UserSignal::Keyboard | UserSignal::EscapeTwice => true,
        UserSignal::Pointer(p) => inner.read(|s| s.stage.cursor.is_none_or(|c| distance(c, p) > JITTER)),
        UserSignal::TalkKey(_) => false,
    };
    if theirs {
        let now = inner.now_ms();
        inner.update_quiet(|s| {
            s.user_input_ms = Some(now);
            if s.scripting {
                s.script_interrupted = true;
            }
            false
        });
    }
    // Typing into Glide's own panel while it works (a correction) is talking to Glide, not taking
    // over. The panel's focus flag can say no while the panel has the keyboard, so ask the system
    // too (only while Glide drives, so ordinary typing costs nothing).
    let into_panel = matches!(signal, UserSignal::Keyboard)
        && inner.read(|s| s.stage.driving && s.phase.is_busy())
        && (inner.read(|s| s.panel_has_keys) || inner.desktop.keyboard_on_glide());
    if into_panel {
        let now = inner.now_ms();
        inner.update_quiet(|s| {
            s.panel_typed_ms = Some(now);
            false
        });
    }
    let take_over = inner.read(|s| {
        let driving = s.stage.driving && s.phase.is_busy();
        match signal {
            UserSignal::EscapeTwice => Some(false),
            _ if !driving => None,
            // Esc (or the shortcut) while picking goes to the stage: it's letting go, not taking over.
            UserSignal::Keyboard if s.picking => None,
            UserSignal::Keyboard => (!into_panel).then_some(true),
            UserSignal::TalkKey(_) => None,
            // Dragging out a pick is pointing at something for Glide, not taking over.
            UserSignal::Pointer(_) if s.picking => None,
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

#[cfg(test)]
mod tests {
    use super::*;
    use glide_core::Phase;

    struct Desk;

    impl glide_desktop::Desktop for Desk {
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
        fn watch_user(&self, _: Box<dyn Fn(UserSignal) + Send + Sync>) -> Result<(), glide_desktop::DesktopError> {
            Ok(())
        }
    }

    #[test]
    fn the_user_moving_stops_a_watch_script_without_pausing_glide() {
        let inner = Arc::new(Inner::new(Arc::new(Desk), Default::default(), std::env::temp_dir()));
        inner.update(|s| {
            s.phase = Phase::Idle;
            s.scripting = true;
            s.stage.cursor = Some(Point { x: 100.0, y: 100.0 });
        });
        on_signal(&inner, UserSignal::Pointer(Point { x: 105.0, y: 100.0 }));
        assert!(!inner.read(|s| s.script_interrupted), "a nudge is noise");
        on_signal(&inner, UserSignal::Pointer(Point { x: 400.0, y: 300.0 }));
        assert!(inner.read(|s| s.script_interrupted));
        assert_eq!(inner.read(|s| s.phase.clone()), Phase::Idle, "no task to pause");
        assert!(inner.read(|s| s.user_input_ms.is_some()));
    }

    #[test]
    fn esc_to_stop_picking_doesnt_pause_the_task() {
        // Mid-task the user points at something, then lets go with Esc: the stage has the keys
        // (not the panel), and Glide isn't the front app, so the key looked like taking over.
        let inner = Arc::new(Inner::new(Arc::new(Desk), Default::default(), std::env::temp_dir()));
        inner.update(|s| {
            s.phase = Phase::Acting;
            s.stage.driving = true;
            s.picking = true;
        });
        on_signal(&inner, UserSignal::Keyboard);
        assert_eq!(inner.read(|s| s.phase.clone()), Phase::Acting);
    }
}
