//! Small building blocks shared by the panel sections.

use crate::theme::{self, font, size};
use rune::{el, row, text, Color, El, Transition};

/// A pill button. `primary` fills with the accent.
pub fn button<S: 'static>(key: &str, label: &str, primary: bool, on_press: impl Fn(&mut S) + 'static) -> El {
    let (fill, ink) = if primary { (theme::accent(), theme::BLACK.alpha(0.86)) } else { (theme::well(), theme::text()) };
    row()
        .key(key.to_string())
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(28.0)
        .px(12.0)
        .center()
        .radius(9.0)
        .continuous_corners()
        .fill(fill)
        .hover_fill(if primary { theme::accent().alpha(0.88) } else { theme::well_hover() })
        .press_scale(0.96)
        .child(text(label.to_string()).font(font::LABEL).color(ink))
        .on_press(on_press)
}

/// A quiet chip: small label on a well, optionally pressable.
pub fn chip(key: &str, label: &str) -> El {
    row()
        .key(key.to_string())
        .h(22.0)
        .px(8.0)
        .center()
        .radius(7.0)
        .continuous_corners()
        .fill(theme::well())
        .child(text(label.to_string()).font(font::SMALL).color(theme::text_dim()))
}

/// A status dot; `pulse` breathes it while work is under way.
pub fn dot(color: Color, pulse: bool) -> El {
    let d = el().size(8.0, 8.0).radius(4.0).fill(color);
    if pulse {
        d.looping(rune::LoopSpec::opacity(1.4, 0.0, 0.35, 1.0))
    } else {
        d
    }
}

/// Section label (“PLAN”, “ACTIVITY”).
pub fn section(label: &str) -> El {
    text(label.to_uppercase()).font(font::TINY).color(theme::text_faint())
}

/// A rounded well that groups rows.
pub fn card(key: &str) -> rune::El {
    rune::col()
        .key(key.to_string())
        .w_full()
        .gap(8.0)
        .padding(12.0)
        .radius(size::ROW_RADIUS + 3.0)
        .continuous_corners()
        .fill(theme::INK.alpha(0.035))
        .border(1.0, theme::INK.alpha(0.05))
        .transition(appear())
}

/// How sections come and go.
pub fn appear() -> Transition {
    Transition::opacity().combined(Transition::offset(0.0, 6.0))
}
