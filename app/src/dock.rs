//! Keeps the panel where the user put it. Rune re-places an overlay from its placement whenever
//! its height changes (a message sent, a line added), which would snap a dragged panel back to
//! the default spot. So once the panel has stopped moving, pin it there by its bottom-left
//! corner: it then grows upward in place.

use crate::panel::Panel;
use rune::{Align, OverlayHandle, OverlayPlacement, ScreenEdge};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long the panel must sit still before its spot is pinned (a drag is still under way
/// before that, and re-placing mid-drag would fight the user's hand).
const SETTLE: Duration = Duration::from_millis(300);
/// Moves smaller than this are layout noise, not the user.
const SLOP: f32 = 1.0;

#[derive(Clone, Copy, PartialEq)]
struct Pin {
    left: f32,
    bottom_margin: f32,
}

struct Dock {
    panel: OverlayHandle<Panel>,
    screen_h: f32,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    pinned: Option<Pin>,
    seen: Option<(Pin, Instant)>,
}

static DOCK: OnceLock<Dock> = OnceLock::new();

/// Start keeping `panel` in place on a display `screen_h` points tall.
pub fn start(panel: OverlayHandle<Panel>, screen_h: f32, initial: OverlayPlacement) {
    let pinned = match initial {
        OverlayPlacement::Edge { edge: ScreenEdge::Bottom, margin, align: Align::Start, inset } => Some(Pin { left: inset, bottom_margin: margin }),
        _ => None,
    };
    if DOCK.set(Dock { panel, screen_h, state: Mutex::new(State { pinned, seen: None }) }).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("glide-dock".into())
        .spawn(|| loop {
            std::thread::sleep(Duration::from_millis(100));
            settle();
        })
        .expect("spawn dock");
}

/// The panel's frame in global points, from its layout callback.
pub fn moved(x: f32, y: f32, _w: f32, h: f32) {
    let Some(d) = DOCK.get() else { return };
    let pin = Pin { left: x, bottom_margin: d.screen_h - (y + h) };
    let mut st = d.state.lock().unwrap_or_else(|p| p.into_inner());
    if st.seen.is_none_or(|(p, _)| !close(p, pin)) {
        st.seen = Some((pin, Instant::now()));
    }
}

fn settle() {
    let Some(d) = DOCK.get() else { return };
    let mut st = d.state.lock().unwrap_or_else(|p| p.into_inner());
    let Some((pin, since)) = st.seen else { return };
    if since.elapsed() < SETTLE || st.pinned.is_some_and(|p| close(p, pin)) {
        return;
    }
    st.pinned = Some(pin);
    d.panel.set_placement(Some(placement(pin)));
}

fn placement(p: Pin) -> OverlayPlacement {
    OverlayPlacement::Edge { edge: ScreenEdge::Bottom, margin: p.bottom_margin.max(0.0), align: Align::Start, inset: p.left.max(0.0) }
}

fn close(a: Pin, b: Pin) -> bool {
    (a.left - b.left).abs() <= SLOP && (a.bottom_margin - b.bottom_margin).abs() <= SLOP
}
