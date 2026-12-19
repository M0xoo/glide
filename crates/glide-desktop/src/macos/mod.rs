//! macOS implementation of [`Desktop`].

mod apps;
mod ax;
mod capture;
mod cf;
mod ffi;
mod input;
mod permissions;
mod tree;
mod watch;
mod windows;

pub use windows::{primary_button_down, window_frame};

use crate::{keys, Action, Desktop, DesktopError, ElementId, ObserveOptions, Observation, Screenshot, Target, UserSignal};
use ax::Ax;
use glide_core::{Permissions, Point, Rect};
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

/// Elements from the latest observation; ids index into this.
#[derive(Default)]
struct Latest {
    elements: Vec<Ax>,
}

#[derive(Default)]
pub struct MacDesktop {
    latest: Mutex<Latest>,
    /// Apps we already asked to expose their full tree (Chrome, Electron).
    enhanced: Mutex<HashSet<i32>>,
}

impl MacDesktop {
    /// Keys Glide sends must never land in Glide's own panel (it keeps the keyboard after the
    /// user types a request into it). If it has it, hand the keyboard to the app in front on
    /// screen first, and say so (", after giving the keyboard to Finder").
    fn keyboard_off_glide(&self) -> String {
        let me = std::process::id() as i32;
        let focused = Ax::system_wide().element("AXFocusedApplication").and_then(|a| a.pid());
        if focused != Some(me) {
            return String::new();
        }
        let Some(pid) = windows::front_app_pid(me) else { return String::new() };
        let app = Ax::application(pid);
        if app.set_true("AXFrontmost").is_err() {
            return String::new();
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
        let name = app.string("AXTitle").unwrap_or_else(|| "the app in front".into());
        format!(", after giving the keyboard to {name} (it was on Glide's panel)")
    }

    pub fn new() -> Self {
        Self::default()
    }

    fn element(&self, id: ElementId) -> Result<Ax, DesktopError> {
        let latest = self.latest.lock().unwrap_or_else(|p| p.into_inner());
        id.checked_sub(1)
            .and_then(|i| latest.elements.get(i as usize).cloned())
            .ok_or_else(|| DesktopError::NotFound(format!("element [{id}] (observe again: ids change with each observation)")))
    }

    fn point_of(&self, t: Target) -> Result<Point, DesktopError> {
        match t {
            Target::Point(p) => Ok(p),
            Target::Element(id) => {
                let f = self.element(id)?.frame().ok_or_else(|| DesktopError::NotFound(format!("[{id}] has no position any more")))?;
                Ok(f.center())
            }
        }
    }

    /// Chrome and Electron build their web tree only when an assistive app asks for it.
    fn expose_full_tree(&self, app: &Ax, pid: i32) {
        if self.enhanced.lock().unwrap_or_else(|p| p.into_inner()).insert(pid) {
            let _ = app.set_true("AXManualAccessibility");
            let _ = app.set_true("AXEnhancedUserInterface");
        }
    }

    fn require_accessibility(&self) -> Result<(), DesktopError> {
        if permissions::current().accessibility {
            Ok(())
        } else {
            Err(DesktopError::Permission("Accessibility for Glide".into()))
        }
    }

    fn on_screen(&self, p: Point) -> bool {
        let s = self.screen();
        p.x >= s.x && p.y >= s.y && p.x < s.x + s.w && p.y < s.y + s.h
    }
}

impl Desktop for MacDesktop {
    fn permissions(&self) -> Permissions {
        permissions::current()
    }

    fn request_permissions(&self) {
        permissions::request();
    }

    fn observe(&self, opts: &ObserveOptions) -> Result<Observation, DesktopError> {
        self.require_accessibility()?;
        let screen = self.screen();
        let pid = Ax::system_wide()
            .element("AXFocusedApplication")
            .and_then(|a| a.pid())
            .or_else(apps::frontmost_pid)
            .ok_or_else(|| DesktopError::NotFound("frontmost app".into()))?;
        let app = Ax::application(pid);
        self.expose_full_tree(&app, pid);
        let window = app.element("AXFocusedWindow").or_else(|| app.element("AXMainWindow"));
        let window_frame = window.as_ref().and_then(Ax::frame);
        let clip = window_frame.unwrap_or(screen);
        let mut walker = tree::Walker::new(opts, screen);
        // Menu bar titles first (one level), then any open menu, then the window.
        if let Some(bar) = app.element("AXMenuBar") {
            walker.walk(&bar, 1);
        }
        for menu in app.elements("AXChildren").iter().filter(|c| c.string("AXRole").as_deref() == Some("AXMenu")) {
            walker.walk(menu, 8);
        }
        let mut walker = walker.reclip(clip);
        if let Some(w) = &window {
            walker.walk(w, usize::MAX);
        }
        let walk = walker.finish();
        self.latest.lock().unwrap_or_else(|p| p.into_inner()).elements = walk.elements;
        Ok(Observation {
            app: app.string("AXTitle").unwrap_or_else(|| format!("pid {pid}")),
            pid,
            window: window.as_ref().and_then(|w| w.string("AXTitle")),
            window_frame,
            nodes: walk.nodes,
            truncated: walk.truncated,
            screen,
        })
    }

    fn screenshot(&self, max_width: u32) -> Result<Screenshot, DesktopError> {
        capture::main_display(self.screen(), max_width)
    }

    fn element_frame(&self, id: ElementId) -> Option<Rect> {
        self.element(id).ok()?.frame()
    }

    fn perform(&self, action: &Action) -> Result<String, DesktopError> {
        let failed = DesktopError::Failed;
        match action {
            Action::Click { target, button, count } => {
                let p = self.point_of(*target)?;
                if let (Target::Element(id), false) = (target, self.on_screen(p)) {
                    self.element(*id)?.perform("AXPress").map_err(failed)?;
                    return Ok("pressed (off screen, no pointer)".into());
                }
                self.require_accessibility()?;
                input::click(p, *button, *count);
                Ok(format!("clicked at {:.0},{:.0}", p.x, p.y))
            }
            Action::Press { id } => {
                let el = self.element(*id)?;
                match el.perform("AXPress") {
                    Ok(()) => Ok("pressed".into()),
                    Err(_) => {
                        let p = el.frame().ok_or_else(|| DesktopError::Failed("not pressable and has no position".into()))?.center();
                        input::click(p, crate::Button::Left, 1);
                        Ok("clicked (not pressable)".into())
                    }
                }
            }
            Action::Type { text } => {
                self.require_accessibility()?;
                let moved = self.keyboard_off_glide();
                input::type_text(text);
                Ok(format!("typed {} characters{moved}", text.chars().count()))
            }
            Action::Key { combo } => {
                self.require_accessibility()?;
                let chord = keys::parse(combo).map_err(failed)?;
                let moved = self.keyboard_off_glide();
                input::chord(chord);
                Ok(format!("pressed{moved}"))
            }
            Action::Scroll { at, dx, dy } => {
                if let Some(t) = at {
                    input::move_to(self.point_of(*t)?);
                }
                input::scroll(*dx, *dy);
                Ok("scrolled".into())
            }
            Action::SetValue { id, text } => {
                let el = self.element(*id)?;
                el.set("AXValue", &cf::string(text)).map_err(failed)?;
                Ok("value set".into())
            }
            Action::Focus { id } => {
                self.element(*id)?.set_true("AXFocused").map_err(failed)?;
                Ok("focused".into())
            }
            Action::Drag { from, to } => {
                let (a, b) = (self.point_of(*from)?, self.point_of(*to)?);
                input::drag(a, b);
                Ok("dragged".into())
            }
            Action::MovePointer { to } => {
                input::move_to(self.point_of(*to)?);
                Ok("moved".into())
            }
            Action::OpenUrl { url } => apps::open_url(url),
            Action::OpenApp { name } => apps::open_app(name),
            Action::Wait { ms } => {
                std::thread::sleep(Duration::from_millis((*ms).min(10_000)));
                Ok("waited".into())
            }
        }
    }

    fn pointer(&self) -> Point {
        input::pointer()
    }

    fn screen(&self) -> Rect {
        // SAFETY: plain display query.
        let b = unsafe { ffi::CGDisplayBounds(ffi::CGMainDisplayID()) };
        Rect::new(b.origin.x, b.origin.y, b.size.width, b.size.height)
    }

    fn watch_user(&self, on_signal: Box<dyn Fn(UserSignal) + Send + Sync>) -> Result<(), DesktopError> {
        watch::start(on_signal)
    }
}
