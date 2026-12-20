//! The click-through layer over a display: an edge glow while Glide drives, its ghost cursor,
//! the ring on the next target, marks it draws on purpose, and a caption when it has something
//! to say that the screen doesn't already show (see `glide_core::quiet`).
//!
//! There is one stage per display (see `displays`). The engine speaks in global points (top-left
//! of the main display, y down); each stage draws in its own display's space, so everything is
//! shifted by the display's origin, and whatever falls on another display is clipped away.
//!
//! Nothing here may cover Glide's own panel: the panel sits on a higher window level, and text
//! is moved clear of the panel's frame.

use crate::theme::{self, font};
use glide_core::{Annotation, Caption, Rect, Stage};
use rune::{col, el, row, text, Cx, El, Shadow, Transition};

const CAPTION_W: f32 = 340.0;
const EDGE: f32 = 16.0;
/// Room kept between text and the panel.
const GAP: f32 = 12.0;

pub struct StageView {
    pub stage: Stage,
    pub paused: bool,
    /// This stage's display, in global points.
    pub display: Rect,
    /// The main display shows the subtitle-style captions (ones not pointing at anything).
    pub primary: bool,
    /// Glide's panel, in global points: text keeps out of it.
    pub avoid: Option<Rect>,
    /// The user is picking something to ask about (`crate::picker`).
    pub picking: bool,
    /// The box being dragged out, in this display's points.
    pub drag: Option<[f32; 4]>,
    /// The agent's question, when it asked the user to point.
    pub pick_hint: Option<String>,
    /// This stage has the keyboard while picking, so Esc lets go (else only a right-click does).
    pub pick_keys: bool,
}

impl Default for StageView {
    fn default() -> Self {
        Self { stage: Stage::default(), paused: false, display: Rect::new(0.0, 0.0, 1440.0, 900.0), primary: true, avoid: None, picking: false, drag: None, pick_hint: None, pick_keys: false }
    }
}

impl StageView {
    /// A global rect in this display's space.
    fn local(&self, r: Rect) -> Rect {
        Rect::new(r.x - self.display.x, r.y - self.display.y, r.w, r.h)
    }

    fn size(&self) -> (f32, f32) {
        (self.display.w as f32, self.display.h as f32)
    }

    fn avoid(&self) -> Option<Rect> {
        self.avoid.map(|r| self.local(r))
    }
}

pub fn view(s: &StageView, _cx: &mut Cx<StageView>) -> El {
    let mut root = el().key("stage").w_full().h_full();
    if s.stage.driving || s.paused {
        root = root.child(glow(s.paused));
    }
    for a in &s.stage.annotations {
        root = root.children(mark(s, a, theme::warn(), "mark"));
    }
    if let Some(w) = &s.stage.watched {
        root = root.children(corners(s, w));
    }
    if let Some(t) = &s.stage.target {
        root = root.children(mark(s, t, theme::accent(), "target"));
    }
    if let (Some(c), true) = (s.stage.cursor, s.stage.driving) {
        let p = s.local(Rect::new(c.x, c.y, 0.0, 0.0));
        root = root.children(cursor(p.x as f32, p.y as f32));
    }
    if let Some(c) = s.stage.caption.as_ref().filter(|c| c.anchor.is_some() || s.primary) {
        root = root.child(caption(s, c));
    }
    if s.picking {
        return picking(s, root);
    }
    if let Some(p) = &s.stage.picked {
        root = root.child(picked(s, p));
    }
    root
}

/// While picking: a crosshair, the box being dragged, and one line saying how (on the main
/// display only). Nothing else changes: the screen stays as the user sees it.
fn picking(s: &StageView, mut root: El) -> El {
    if let Some([x, y, w, h]) = s.drag {
        root = root.child(el().key("pick-box").absolute(x, y).size(w, h).radius(4.0).fill(theme::accent().alpha(0.08)).border(1.5, theme::accent()));
    }
    if s.primary && s.drag.is_none() {
        let line = hint_line(s.pick_hint.as_deref(), s.pick_keys);
        let (w, h) = (hint_width(&line), 28.0);
        let [x, y, _, _] = clear_of([(s.size().0 - w) / 2.0, 44.0, w, h], s.avoid(), s.size().1);
        root = root.child(
            row()
                .key("pick-hint")
                .absolute(x, y)
                .size(w, h)
                .center()
                .radius(14.0)
                .continuous_corners()
                .fill(theme::BLACK.alpha(0.72))
                .child(text(line).font(font::LABEL).color(theme::text()))
                .transition(Transition::opacity()),
        );
    }
    root.key("pick")
        .hit()
        .cursor(rune::Cursor::Crosshair)
        .focusable(true)
        .on_drag(on_pick_drag)
        .on_secondary_press(|_: &mut StageView, _, _| crate::picker::finish(None))
        .on_key(|_: &mut StageView, ev, _| {
            let esc = ev.key == rune::Key::Escape;
            if esc {
                crate::picker::finish(None);
            }
            esc
        })
}

const PICK_HINT: &str = "Drag over an area, or click something · esc";
/// The longest question shown in the hint (it's one line).
const HINT_MAX_CHARS: usize = 72;

/// The hint's one line: the agent's question (cut to fit), else how to pick.
/// `esc`: the stage has the keys; without them, a right-click is the way out.
fn hint_line(question: Option<&str>, esc: bool) -> String {
    let out = if esc { "esc" } else { "right-click to skip" };
    let Some(q) = question.map(str::trim).filter(|q| !q.is_empty()) else {
        return if esc { PICK_HINT.into() } else { format!("Drag over an area, or click something · {out}") };
    };
    let q: String = if q.chars().count() > HINT_MAX_CHARS { format!("{}…", q.chars().take(HINT_MAX_CHARS - 1).collect::<String>().trim_end()) } else { q.into() };
    format!("{q} · drag or click · {out}")
}

/// Wide enough for `line` at the label font (≈6.9 pt a character, measured on the default hint).
fn hint_width(line: &str) -> f32 {
    28.0 + 6.3 * line.chars().count() as f32
}

fn on_pick_drag(s: &mut StageView, d: &mut rune::Drag, _: &mut rune::Tx) {
    let (a, b) = ((d.start_x, d.start_y), (d.x, d.y));
    match d.phase {
        rune::Phase::Down => s.drag = None,
        rune::Phase::Move => s.drag = Some([a.0.min(b.0), a.1.min(b.1), (b.0 - a.0).abs(), (b.1 - a.1).abs()]),
        rune::Phase::Up => {
            s.drag = None;
            if d.cancelled || d.escaped {
                return crate::picker::finish(None);
            }
            let global = |(x, y): (f32, f32)| glide_core::Point { x: s.display.x + f64::from(x), y: s.display.y + f64::from(y) };
            crate::picker::finish(Some(glide_core::Pick::from_drag(global(a), global(b))));
        }
    }
}

/// What the user picked, until the agent has answered about it: a thin ring, no label.
fn picked(s: &StageView, p: &glide_core::Pick) -> El {
    let r = s.local(p.ring());
    let (x, y, w, h) = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
    let ring = el().key("picked").absolute(x, y).size(w, h).border(1.5, theme::accent().alpha(0.9)).transition(Transition::opacity());
    match p {
        glide_core::Pick::Area(_) => ring.radius(4.0),
        glide_core::Pick::Point(_) => ring.radius(w / 2.0).fill(theme::accent().alpha(0.14)),
    }
}

/// Move `b` (x, y, w, h) off `avoid`: just above it, else just below, whichever stays on screen
/// and is nearer. Unchanged when they don't overlap.
pub fn clear_of(b: [f32; 4], avoid: Option<Rect>, screen_h: f32) -> [f32; 4] {
    let Some(a) = avoid else { return b };
    let [x, y, w, h] = b;
    let (ax, ay, aw, ah) = (a.x as f32 - GAP, a.y as f32 - GAP, a.w as f32 + 2.0 * GAP, a.h as f32 + 2.0 * GAP);
    let overlaps = x < ax + aw && ax < x + w && y < ay + ah && ay < y + h;
    if !overlaps {
        return b;
    }
    let above = ay - h;
    let below = ay + ah;
    let fits = |top: f32| top >= EDGE && top + h <= screen_h - EDGE;
    let top = match (fits(above), fits(below)) {
        (true, true) if (y - below).abs() < (y - above).abs() => below,
        (true, _) => above,
        (false, true) => below,
        (false, false) => above.max(EDGE),
    };
    [x, top, w, h]
}

/// About how tall a caption is: 20pt a line at ~44 characters a line, five lines at most.
fn caption_height(text: &str) -> f32 {
    let lines = (text.chars().count() as f32 / 44.0).ceil().clamp(1.0, 5.0);
    18.0 + 20.0 * lines
}

/// The agent's words: beside its cursor or target (flipping left near the right edge), or as a
/// subtitle at the top when it isn't pointing at anything. Always clear of the panel.
fn caption(s: &StageView, c: &Caption) -> El {
    let (sw, sh) = s.size();
    let dot = el().size(7.0, 7.0).radius(3.5).fill(theme::accent());
    let dot = if c.live { dot.looping(rune::LoopSpec::opacity(1.0, 0.0, 0.3, 1.0)) } else { dot };
    let bubble = row()
        .key("caption-bubble")
        .max_w(CAPTION_W)
        .gap(9.0)
        .items_start()
        .px(12.0)
        .py(9.0)
        .radius(12.0)
        .continuous_corners()
        .fill(theme::BLACK.alpha(0.8))
        .border(1.0, theme::accent().alpha(0.45))
        .shadow(0.0, 18.0, theme::BLACK.alpha(0.45))
        .child(el().pt(6.0).child(dot))
        .child(text(c.text.clone()).font(font::CAPTION).color(theme::text()).wrap().max_lines(5).shrink());
    let h = caption_height(&c.text);
    let (left, top, align_right) = match c.anchor {
        Some(p) => {
            let p = s.local(Rect::new(p.x, p.y, 0.0, 0.0));
            let (x, y) = (p.x as f32, p.y as f32);
            let right = x + 22.0 + CAPTION_W <= sw - EDGE;
            let left = if right { x + 22.0 } else { (x - 22.0 - CAPTION_W).max(EDGE) };
            (left, (y + 34.0).min(sh - h - EDGE).max(EDGE), !right)
        }
        None => ((sw - CAPTION_W) / 2.0, 54.0, false),
    };
    let [left, top, _, _] = clear_of([left, top, CAPTION_W, h], s.avoid(), sh);
    let lane = col().absolute(left, top).w(CAPTION_W);
    let lane = match (c.anchor, align_right) {
        (None, _) => lane.items_center(),
        (_, true) => lane.items_end(),
        _ => lane.items_start(),
    };
    lane.key("caption").motion(theme::SNAPPY).transition(Transition::opacity().combined(Transition::offset(0.0, 6.0))).child(bubble)
}

/// A soft inner glow around the display's edge: Glide has the controls (accent) or is paused
/// (amber). It fills the stage, which is re-fitted to its display on every display change.
fn glow(paused: bool) -> El {
    let c = if paused { theme::warn() } else { theme::accent() };
    let g = el()
        .key("glow")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .radius(12.0)
        .border(2.0, c.alpha(0.55))
        .box_shadow(Shadow { x: 0.0, y: 0.0, blur: 70.0, spread: 6.0, color: c.alpha(0.5), inset: true })
        .transition(Transition::opacity());
    if paused { g } else { g.looping(rune::LoopSpec::opacity(2.6, 0.0, 0.55, 1.0)) }
}

/// Glide's pointer while it drives: its own arrow, in the accent colour, so it never passes for
/// the user's. A little bigger than the system arrow: when the real pointer sits on it (Glide
/// just clicked there), it shows as a coloured rim around it. Behind it, a short trail of
/// fading dots, each on a slower spring than the last, streams out as it glides and tucks in
/// under the arrow when it stops.
fn cursor(x: f32, y: f32) -> Vec<El> {
    let mut out: Vec<El> = TRAIL
        .iter()
        .enumerate()
        .map(|(i, &(d, alpha, lag))| {
            // Centred on the arrow's body, so at rest they hide under it.
            let (cx, cy) = (x + BODY.0, y + BODY.1);
            el().key(format!("cursor-trail-{i}"))
                .absolute(cx - d / 2.0, cy - d / 2.0)
                .size(d, d)
                .radius(d / 2.0)
                .fill(theme::accent_deep().alpha(alpha))
                .motion(rune::Spring::new(lag, 0.0))
                .transition(Transition::opacity())
        })
        .collect();
    out.push(
        el().key("cursor")
            .absolute(x - ARROW_TIP.0, y - ARROW_TIP.1)
            .size(ARROW_W, ARROW_H)
            .shape(arrow())
            .motion(rune::Spring::new(HEAD_LAG, 0.0))
            .transition(Transition::opacity().combined(Transition::scale(0.7))),
    );
    out
}

/// The arrow's box, and where its tip is in it (the point it acts on).
const ARROW_W: f32 = 26.0;
const ARROW_H: f32 = 30.0;
const ARROW_TIP: (f32, f32) = (3.0, 3.0);
/// The middle of the arrow's body, from the tip.
const BODY: (f32, f32) = (6.0, 9.0);
/// The head's spring (s): quick, so it's where Glide acts, without jumping.
const HEAD_LAG: f32 = 0.28;
/// The trail, nearest first: diameter (pt), opacity, spring (s). Short and faint: a hint of
/// motion, not a tail.
const TRAIL: [(f32, f32, f32); 7] =
    [(8.0, 0.30, 0.31), (7.2, 0.25, 0.34), (6.4, 0.20, 0.37), (5.6, 0.16, 0.40), (4.8, 0.12, 0.43), (4.0, 0.09, 0.46), (3.2, 0.06, 0.49)];

/// A pointer arrow (tip at `ARROW_TIP`): deep-accent filled, with a white edge that keeps it clear
/// on dark and light alike, and a faint dark outline under that for white pages.
fn arrow() -> rune::Shape {
    let (x, y) = ARROW_TIP;
    let p = |dx: f32, dy: f32| [x + dx, y + dy];
    let path = rune::Path::new()
        .move_to(p(0.0, 0.0))
        .line_to(p(0.0, 19.0))
        .line_to(p(4.6, 14.8))
        .line_to(p(8.0, 22.4))
        .line_to(p(11.2, 21.0))
        .line_to(p(7.9, 13.6))
        .line_to(p(14.0, 13.6))
        .close();
    rune::Shape::new()
        .stroke_path(&path, 4.0, rune::LineCap::Round, theme::BLACK.alpha(0.28))
        .stroke_path(&path, 2.4, rune::LineCap::Round, rune::Color::WHITE)
        .fill_path(&path, theme::accent_deep())
}

/// The window a watch just started on, marked at its four corners: which window, without
/// covering it.
fn corners(s: &StageView, a: &Annotation) -> Vec<El> {
    const ARM: f32 = 24.0;
    const LINE: f32 = 3.0;
    let pad = 4.0;
    let r = s.local(a.rect);
    let (x0, y0) = (r.x as f32 - pad, r.y as f32 - pad);
    let (x1, y1) = (x0 + r.w as f32 + 2.0 * pad, y0 + r.h as f32 + 2.0 * pad);
    // Deep enough to hold up on white pages as well as dark ones, like Glide's pointer.
    let color = theme::accent_deep();
    let bar = |key: String, x: f32, y: f32, w: f32, h: f32| {
        el().key(key).absolute(x, y).size(w, h).radius(1.0).fill(color).shadow(0.0, 8.0, color.alpha(0.5)).transition(Transition::opacity())
    };
    let mut out = Vec::new();
    for (i, (cx, cy, dx, dy)) in [(x0, y0, 1.0, 1.0), (x1, y0, -1.0, 1.0), (x0, y1, 1.0, -1.0), (x1, y1, -1.0, -1.0)].into_iter().enumerate() {
        // Each corner: one arm along the edge, one down (or up) the side, meeting at the corner.
        let hx = if dx > 0.0 { cx } else { cx - ARM };
        let vy = if dy > 0.0 { cy } else { cy - ARM };
        let hy = if dy > 0.0 { cy } else { cy - LINE };
        let vx = if dx > 0.0 { cx } else { cx - LINE };
        out.push(bar(format!("watched-{}-{i}h", a.id), hx, hy, ARM, LINE));
        out.push(bar(format!("watched-{}-{i}v", a.id), vx, vy, LINE, ARM));
    }
    out
}

/// A ring around `a`, and its label above it (below when there's no room, or when above would
/// cover the panel).
fn mark(s: &StageView, a: &Annotation, color: rune::Color, kind: &str) -> Vec<El> {
    let pad = 5.0;
    let r = s.local(a.rect);
    let (x, y, w, h) = (r.x as f32 - pad, r.y as f32 - pad, r.w as f32 + 2.0 * pad, r.h as f32 + 2.0 * pad);
    let ring = el()
        .key(format!("{kind}-{}", a.id))
        .absolute(x, y)
        .size(w, h)
        .radius(9.0)
        .continuous_corners()
        .fill(color.alpha(0.1))
        .border(2.0, color)
        .shadow(0.0, 18.0, color.alpha(0.45))
        .transition(Transition::opacity().combined(Transition::scale(1.12)));
    let mut out = vec![ring];
    if !a.label.is_empty() {
        let label_w = 18.0 + 7.5 * a.label.chars().count() as f32;
        let above = if y > 34.0 { y - 30.0 } else { y + h + 6.0 };
        let [lx, ly, _, _] = clear_of([x, above, label_w, 24.0], s.avoid(), s.size().1);
        out.push(
            row().key(format!("{kind}-label-{}", a.id))
                .absolute(lx, ly)
                .h(24.0)
                .px(9.0)
                .center()
                .radius(8.0)
                .continuous_corners()
                .fill(theme::BLACK.alpha(0.78))
                .border(1.0, color.alpha(0.6))
                .child(text(a.label.clone()).font(font::LABEL).color(theme::text()))
                .transition(Transition::opacity()),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: Rect = Rect::new(580.0, 830.0, 276.0, 44.0);

    #[test]
    fn text_away_from_the_panel_stays_put() {
        assert_eq!(clear_of([100.0, 100.0, 340.0, 60.0], Some(PANEL), 900.0), [100.0, 100.0, 340.0, 60.0]);
        assert_eq!(clear_of([600.0, 820.0, 340.0, 60.0], None, 900.0), [600.0, 820.0, 340.0, 60.0]);
    }

    #[test]
    fn text_over_the_panel_moves_above_it() {
        let [_, y, _, h] = clear_of([600.0, 820.0, 340.0, 60.0], Some(PANEL), 900.0);
        assert!(y + h <= PANEL.y as f32 - GAP + 0.01, "bottom {} must clear the panel top {}", y + h, PANEL.y);
    }

    #[test]
    fn panel_at_the_top_pushes_text_below() {
        let top_panel = Rect::new(580.0, 20.0, 276.0, 44.0);
        let [_, y, _, _] = clear_of([600.0, 30.0, 340.0, 60.0], Some(top_panel), 900.0);
        assert!(y >= (top_panel.y + top_panel.h) as f32 + GAP - 0.01);
    }

    #[test]
    fn without_the_keys_the_hint_doesnt_offer_esc() {
        // Asked while the user typed to the panel, the keys stay there: Esc does nothing, and a
        // second press reads as Esc Esc (stop the task).
        let line = hint_line(Some("Which photo?"), false);
        assert!(!line.contains("esc"), "{line}");
        assert!(line.contains("right-click"), "{line}");
    }

    #[test]
    fn the_agents_question_leads_the_hint_and_is_kept_to_one_line() {
        assert_eq!(hint_line(None, true), PICK_HINT);
        assert_eq!(hint_line(Some("Which photo?"), true), "Which photo? · drag or click · esc");
        let long = hint_line(Some(&"word ".repeat(40)), true);
        assert!(long.chars().count() <= HINT_MAX_CHARS + " · drag or click · esc".len(), "{long}");
        assert!(long.contains('…'));
    }

    #[test]
    fn stage_draws_in_its_own_displays_space() {
        let s = StageView { display: Rect::new(1440.0, -200.0, 1920.0, 1080.0), primary: false, ..Default::default() };
        let r = s.local(Rect::new(1500.0, 100.0, 10.0, 10.0));
        assert_eq!((r.x, r.y), (60.0, 300.0));
    }
}
