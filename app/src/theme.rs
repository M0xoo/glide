//! Glide's look: one dark glass surface, one accent, quiet type. Every colour, size and
//! spring the views use comes from here.

use rune::tok::motion;
use rune::{oklch, oklcha, Color, Spring, TextStyle};

pub const INK: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
pub const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

pub fn text() -> Color {
    INK.alpha(0.92)
}
pub fn text_dim() -> Color {
    INK.alpha(0.58)
}
pub fn text_faint() -> Color {
    INK.alpha(0.36)
}
/// The panel's tint over the system glass.
pub fn frost() -> Color {
    oklcha(0.17, 0.006, 270.0, 0.78)
}
pub fn hairline() -> Color {
    INK.alpha(0.09)
}
pub fn well() -> Color {
    INK.alpha(0.055)
}
pub fn well_hover() -> Color {
    INK.alpha(0.09)
}
pub fn accent() -> Color {
    oklch(0.74, 0.14, 268.0)
}
pub fn success() -> Color {
    oklch(0.79, 0.15, 152.0)
}
pub fn warn() -> Color {
    oklch(0.83, 0.13, 78.0)
}
pub fn danger() -> Color {
    oklch(0.69, 0.19, 25.0)
}

pub mod size {
    pub const PANEL_W: f32 = 440.0;
    pub const PANEL_RADIUS: f32 = 18.0;
    pub const PAD: f32 = 12.0;
    pub const ROW_RADIUS: f32 = 11.0;
    pub const BOTTOM_MARGIN: f32 = 22.0;
}

pub mod font {
    use super::TextStyle;
    pub const TITLE: TextStyle = TextStyle::new(15.0, 620.0);
    pub const BODY: TextStyle = TextStyle::new(13.5, 440.0);
    pub const LABEL: TextStyle = TextStyle::new(12.5, 560.0);
    pub const SMALL: TextStyle = TextStyle::new(12.0, 450.0);
    pub const TINY: TextStyle = TextStyle::new(10.5, 600.0);
    pub const INPUT: TextStyle = TextStyle::new(14.0, 450.0);
    pub const CAPTION: TextStyle = TextStyle::new(14.0, 520.0);
}

pub const SNAPPY: Spring = motion::SNAPPY;
