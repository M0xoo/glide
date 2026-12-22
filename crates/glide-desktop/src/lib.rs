//! Eyes and hands on the computer.
//!
//! [`Desktop`] is the portable contract the engine uses; `macos` implements it with the
//! Accessibility API (structure first: cheap, exact, addressable by id), CoreGraphics
//! events (tagged so Glide can tell its own input from the user's) and `screencapture`
//! for pixels when structure isn't enough.

mod action;
pub mod apps;
pub mod format;
pub mod keys;
pub mod settle;
mod types;

#[cfg(target_os = "macos")]
pub mod macos;

pub use action::{Action, Button, Target};
pub use types::*;

use glide_core::{Permissions, Point, Rect};

/// An app that's open, and what's open in it (window titles, browser tabs).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenPlace {
    pub app: String,
    pub titles: Vec<String>,
}

pub trait Desktop: Send + Sync {
    fn permissions(&self) -> Permissions;
    /// Ask the OS for the permissions Glide needs (shows the system prompts / settings).
    fn request_permissions(&self);
    /// The frontmost app's window as a list of addressable elements.
    fn observe(&self, opts: &ObserveOptions) -> Result<Observation, DesktopError>;
    /// [`Desktop::observe`] for someone other than the agent: the ids it has stay good.
    fn read_front(&self, _opts: &ObserveOptions) -> Result<Observation, DesktopError> {
        Err(DesktopError::Failed("can't read the screen here".into()))
    }
    /// The main display as a JPEG, at most `max_width` pixels wide.
    fn screenshot(&self, max_width: u32) -> Result<Screenshot, DesktopError>;
    /// `area` (global points, on one display) as a JPEG at most `max_width` pixels wide: what
    /// the user picked, for the agent to see.
    fn screenshot_area(&self, _area: Rect, _max_width: u32) -> Result<Screenshot, DesktopError> {
        Err(DesktopError::Failed("no area screenshots here".into()))
    }
    /// The bounds (global points) of the display showing `p`; the main display's when none does.
    fn display_at(&self, _p: Point) -> Rect {
        self.screen()
    }
    /// Where an element from the latest observation is now (it may have moved).
    fn element_frame(&self, id: ElementId) -> Option<Rect>;
    /// Do one action. Returns a short note on what happened.
    fn perform(&self, action: &Action) -> Result<String, DesktopError>;
    fn pointer(&self) -> Point;
    /// Main display bounds in points.
    fn screen(&self) -> Rect;
    /// Report the user's own mouse and keyboard input (never Glide's).
    fn watch_user(&self, on_signal: Box<dyn Fn(UserSignal) + Send + Sync>) -> Result<(), DesktopError>;
    /// Does Glide itself have the keyboard (its panel took it for the user's typing)? Keys Glide
    /// sends would then land in its own field.
    fn keyboard_on_glide(&self) -> bool {
        false
    }
    /// Glide has the keyboard and hiding its panel didn't give it back: hand it to the app the
    /// user was in. Whether that went through.
    fn hand_keys_back(&self) -> bool {
        false
    }
    /// Who has the keyboard, for the trace: the focused app, the frontmost app, and the app the
    /// keys would be handed back to.
    fn keys_whereabouts(&self) -> String {
        String::new()
    }
    /// Names of what's on screen (buttons, tabs, menu items, files), for hearing them right.
    /// Never changes the element ids the agent has.
    /// Like [`Desktop::observe`], but of the app the user is working in, never Glide's own
    /// panel (which has the keyboard while they type to it). Its element ids replace the
    /// agent's only if the walk ends by `keep_by` and nothing else observed meanwhile: a walk
    /// that ran late was never shown to the agent, so its ids must not be the ones it acts on.
    fn observe_users_app(&self, opts: &ObserveOptions, keep_by: std::time::Instant) -> Result<Observation, DesktopError> {
        let _ = keep_by;
        self.observe(opts)
    }

    fn screen_words(&self) -> Vec<String> {
        vec![]
    }
    /// What's open, by name: each app with windows, then its windows' titles and its browser tabs.
    /// Read without bringing anything forward; it may take a few hundred ms.
    fn open_places(&self) -> Vec<OpenPlace> {
        vec![]
    }
    /// Waits until what's in front stops changing (the same for `quiet`), `max` at most;
    /// returns how long it waited. Without a way to tell, it waits `max`.
    fn settle(&self, quiet: std::time::Duration, max: std::time::Duration) -> std::time::Duration {
        let _ = quiet;
        std::thread::sleep(max);
        max
    }
    /// Names of the apps installed, for opening one at once ("open Chrome"). None known: every
    /// request goes to the agent.
    fn app_names(&self) -> Vec<String> {
        vec![]
    }
    /// The app in front and its window's title, cheaply (no tree walk).
    fn front(&self) -> Option<(String, Option<String>)> {
        None
    }

    /// Where the window in front is, cheaply.
    fn front_frame(&self) -> Option<Rect> {
        None
    }

    /// Where window number `id` (`CGWindowID`) is now, if it's open.
    fn window_frame(&self, _id: u32) -> Option<Rect> {
        None
    }

    /// Whether this desktop's windows can be watched over time (`glide-watch` captures the
    /// real screen, so a simulated one can't).
    fn can_watch(&self) -> bool {
        false
    }
}
