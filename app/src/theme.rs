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
/// The voice wave's ribbons beside the accent: nearly white in front, then cooler and deeper.
pub fn wave_front() -> Color {
    oklch(0.93, 0.05, 262.0)
}
pub fn wave_cool() -> Color {
    oklch(0.8, 0.12, 228.0)
}
pub fn wave_deep() -> Color {
    oklch(0.64, 0.2, 290.0)
}
/// The accent deep enough to hold up on white pages as well as dark ones (Glide's pointer).
pub fn accent_deep() -> Color {
    oklch(0.6, 0.2, 268.0)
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
    pub const PANEL_W: f32 = 276.0;
    pub const PANEL_RADIUS: f32 = 22.0;
    pub const BOTTOM_MARGIN: f32 = 22.0;
}

pub mod font {
    use super::TextStyle;
    pub const LABEL: TextStyle = TextStyle::new(12.5, 560.0);
    pub const INPUT: TextStyle = TextStyle::new(14.0, 450.0);
    pub const CAPTION: TextStyle = TextStyle::new(14.0, 520.0);
    pub const QUESTION: TextStyle = TextStyle::new(14.0, 540.0);
    pub const DETAIL: TextStyle = TextStyle::new(12.5, 450.0);
    /// Answers (Markdown).
    pub const BODY: TextStyle = TextStyle::new(13.5, 400.0);
    pub const HEADING: TextStyle = TextStyle::new(15.0, 650.0);
    pub const SUBHEADING: TextStyle = TextStyle::new(13.5, 650.0);
    pub const CODE: TextStyle = TextStyle::new(12.0, 450.0).mono();
}

pub const SNAPPY: Spring = motion::SNAPPY;
