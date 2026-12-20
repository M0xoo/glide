use glide_core::{Point, Rect};
use std::fmt;

/// Index into the latest observation. Valid until the next `observe`.
pub type ElementId = u32;

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: ElementId,
    /// Accessibility role without the `AX` prefix: `Button`, `TextField`, `Link`, …
    pub role: String,
    pub label: String,
    pub value: Option<String>,
    pub frame: Rect,
    pub enabled: bool,
    pub focused: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Observation {
    pub app: String,
    pub pid: i32,
    pub window: Option<String>,
    pub window_frame: Option<Rect>,
    pub nodes: Vec<Node>,
    /// More elements existed than `max_nodes`.
    pub truncated: bool,
    pub screen: Rect,
}

#[derive(Clone, Debug)]
pub struct ObserveOptions {
    pub max_nodes: usize,
    /// Keep only elements whose label or value contains this (case-insensitive).
    pub query: Option<String>,
    /// Include plain text, not just controls.
    pub include_text: bool,
    /// The whole window, what's scrolled out of view too (as with a `query`).
    pub whole: bool,
    /// Stop reading then, and return what was read (marked as cut).
    pub until: Option<std::time::Instant>,
}

impl Default for ObserveOptions {
    fn default() -> Self {
        Self { max_nodes: 220, query: None, include_text: true, whole: false, until: None }
    }
}

#[derive(Clone, Debug)]
pub struct Screenshot {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Screen points per image pixel (1.0 when the image is at point resolution).
    pub points_per_pixel: f64,
}

/// The user's own input, seen while Glide is in control.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UserSignal {
    Pointer(Point),
    Keyboard,
    /// Escape pressed twice quickly: stop everything.
    EscapeTwice,
    /// The talk key (Right ⌥) went down (`true`) or up. Holding it is push-to-talk, not the
    /// user taking over.
    TalkKey(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopError {
    Permission(String),
    NotFound(String),
    Failed(String),
}

impl fmt::Display for DesktopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Permission(m) => write!(f, "permission needed: {m}"),
            Self::NotFound(m) => write!(f, "not found: {m}"),
            Self::Failed(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for DesktopError {}
