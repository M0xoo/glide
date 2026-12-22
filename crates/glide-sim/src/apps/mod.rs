//! The simulated apps.

pub mod calculator;
pub mod composer;
pub mod finder;
pub mod game;
pub mod page;
pub mod safari;
pub mod textedit;
pub mod webmail;

/// Where a window sits: below the menu bar, left of centre (as a real one opens).
pub const WINDOW: glide_core::Rect = glide_core::Rect::new(200.0, 120.0, 900.0, 600.0);
