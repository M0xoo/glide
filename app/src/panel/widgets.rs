//! Small building blocks for the panel.

use crate::theme::{self, font};
use rune::{el, row, text, Color, El};

/// A pill button. `primary` fills with the accent.
pub fn button<S: 'static>(key: &str, label: &str, primary: bool, on_press: impl Fn(&mut S) + 'static) -> El {
    let (fill, ink) = if primary { (theme::accent(), theme::BLACK.alpha(0.86)) } else { (theme::well(), theme::text()) };
    row()
        .key(key.to_string())
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .h(30.0)
        .px(12.0)
        .no_window_drag()
        .center()
        .radius(15.0)
        .fill(fill)
        .hover_fill(if primary { theme::accent().alpha(0.88) } else { theme::well_hover() })
        .press_scale(0.96)
        .child(text(label.to_string()).font(font::LABEL).color(ink))
        .on_press(on_press)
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

/// An answer chip: like [`button`], but a long answer wraps inside it instead of being cut, and
/// the number key that picks it (`n`) is in front.
pub fn chip<S: 'static>(key: &str, n: usize, label: &str, primary: bool, on_press: impl Fn(&mut S) + 'static) -> El {
    let (fill, ink) = if primary { (theme::accent(), theme::BLACK.alpha(0.86)) } else { (theme::well(), theme::text()) };
    row()
        .key(key.to_string())
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .min_h(30.0)
        .max_w_full()
        .shrink()
        .pl(10.0)
        .pr(12.0)
        .py(6.0)
        .gap(6.0)
        .no_window_drag()
        .items_center()
        .radius(15.0)
        .fill(fill)
        .hover_fill(if primary { theme::accent().alpha(0.88) } else { theme::well_hover() })
        .press_scale(0.96)
        .child(text(n.to_string()).font(font::LABEL).color(ink.alpha(0.5)))
        .child(text(label.to_string()).font(font::LABEL).color(ink).wrap().max_lines(3).shrink())
        .on_press(on_press)
}
