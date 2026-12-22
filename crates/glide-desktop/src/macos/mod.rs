//! macOS implementation of [`Desktop`].

mod activate;
mod apps;
mod ax;
mod capture;
mod cf;
mod ffi;
mod input;
mod permissions;
mod places;
mod settle;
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
    /// Bumped each time `elements` is replaced.
    generation: u64,
}

impl Latest {
    fn replace(&mut self, elements: Vec<Ax>) {
        self.elements = elements;
        self.generation += 1;
    }
}

#[derive(Default)]
pub struct MacDesktop {
    latest: Mutex<Latest>,
    /// Apps we already asked to expose their full tree (Chrome, Electron).
    enhanced: Mutex<HashSet<i32>>,
}

impl MacDesktop {
    /// The last line of defence: never send keys while Glide's own panel has the keyboard (the
    /// engine makes it let go first; activating another app doesn't take the keyboard from it).
    fn refuse_keys_into_glide(&self) -> Result<(), DesktopError> {
        if self.keyboard_on_glide() {
            return Err(DesktopError::Failed("the keyboard is on Glide's own panel, so the keys would go into Glide. Click into the window you want to type in, then try again".into()));
        }
        Ok(())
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

    /// The front window's elements, without touching the agent's ids (`latest`).
    fn walk_front(&self, opts: &ObserveOptions) -> Result<(Observation, Vec<Ax>), DesktopError> {
        self.require_accessibility()?;
        let pid = focused_pid().or_else(apps::frontmost_pid).ok_or_else(|| DesktopError::NotFound("frontmost app".into()))?;
        self.walk_app(opts, pid)
    }

    fn walk_app(&self, opts: &ObserveOptions, pid: i32) -> Result<(Observation, Vec<Ax>), DesktopError> {
        let screen = self.screen();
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
        let observation = Observation {
            app: app.string("AXTitle").unwrap_or_else(|| format!("pid {pid}")),
            pid,
            window: window.as_ref().and_then(|w| w.string("AXTitle")),
            window_frame,
            nodes: walk.nodes,
            truncated: walk.truncated,
            screen,
        };
        Ok((observation, walk.elements))
    }

    fn on_screen(&self, p: Point) -> bool {
        let s = self.screen();
        p.x >= s.x && p.y >= s.y && p.x < s.x + s.w && p.y < s.y + s.h
    }
}

/// Whether the keyboard is in a field that edits text (it has a selection to type over), not
/// an app that reads keys one at a time. A web page as a whole may report a selection too, but
/// a game on it reads keys: only a field inside it counts.
fn text_field_focused() -> bool {
    Ax::system_wide()
        .element("AXFocusedUIElement")
        .is_some_and(|f| f.string("AXRole").as_deref() != Some("AXWebArea") && f.attr("AXSelectedTextRange").is_some())
}

/// The app with the keyboard, as Accessibility sees it.
fn focused_pid() -> Option<i32> {
    Ax::system_wide().element("AXFocusedApplication").and_then(|a| a.pid())
}

/// The app the user is looking at: the one with the keyboard, or, when that's Glide (its panel
/// took the keyboard without coming to the front), the one Launch Services has in front. Never
/// Glide itself.
fn users_app(focused: Option<i32>, front: impl FnOnce() -> Option<i32>, own: i32) -> Option<i32> {
    focused.filter(|p| *p != own).or_else(|| front().filter(|p| *p != own))
}

/// Elements read for the speech vocabulary: enough for what's on screen, quick to walk.
const SCREEN_WORDS_NODES: usize = 260;

impl Desktop for MacDesktop {
    fn permissions(&self) -> Permissions {
        permissions::current()
    }

    fn request_permissions(&self) {
        permissions::request();
    }

    fn front(&self) -> Option<(String, Option<String>)> {
        if !self.permissions().accessibility {
            return None;
        }
        // Launch Services first: Glide's panel can hold the keyboard without being in front.
        // Never Glide itself: asking its own UI from the thread that serves it waits out the
        // accessibility timeout (and Glide in front says nothing about the user's app).
        let pid = apps::frontmost_pid().filter(|p| *p != std::process::id() as i32)?;
        let app = Ax::application(pid);
        let window = app.element("AXFocusedWindow").or_else(|| app.element("AXMainWindow"));
        Some((app.string("AXTitle")?, window.and_then(|w| w.string("AXTitle")).filter(|t| !t.is_empty())))
    }

    fn front_frame(&self) -> Option<Rect> {
        let pid = apps::frontmost_pid().filter(|p| *p != std::process::id() as i32)?;
        let app = Ax::application(pid);
        let window = app.element("AXFocusedWindow").or_else(|| app.element("AXMainWindow"))?;
        window.answers_within(0.3);
        window.frame()
    }

    fn observe(&self, opts: &ObserveOptions) -> Result<Observation, DesktopError> {
        let (observation, elements) = self.walk_front(opts)?;
        self.latest.lock().unwrap_or_else(|p| p.into_inner()).replace(elements);
        Ok(observation)
    }

    fn read_front(&self, opts: &ObserveOptions) -> Result<Observation, DesktopError> {
        self.require_accessibility()?;
        // Not Glide: its panel may still have the keyboard from the request just typed in it.
        let pid = users_app(focused_pid(), apps::frontmost_pid, std::process::id() as i32).ok_or_else(|| DesktopError::NotFound("the app in front".into()))?;
        self.walk_app(opts, pid).map(|(observation, _)| observation)
    }

    fn observe_users_app(&self, opts: &ObserveOptions, keep_by: std::time::Instant) -> Result<Observation, DesktopError> {
        self.require_accessibility()?;
        let started = self.latest.lock().unwrap_or_else(|p| p.into_inner()).generation;
        // Walking Glide's own UI from the thread that serves it would wait out every request.
        let pid = users_app(focused_pid(), apps::frontmost_pid, std::process::id() as i32).ok_or_else(|| DesktopError::NotFound("the app in front".into()))?;
        let (observation, elements) = self.walk_app(opts, pid)?;
        let mut latest = self.latest.lock().unwrap_or_else(|p| p.into_inner());
        if std::time::Instant::now() > keep_by || latest.generation != started {
            return Err(DesktopError::Failed("the screen was read too late to use".into()));
        }
        latest.replace(elements);
        Ok(observation)
    }

    fn screen_words(&self) -> Vec<String> {
        if self.require_accessibility().is_err() {
            return vec![];
        }
        // The user's app, not Glide's panel holding the keyboard: walking Glide's own UI from
        // here waits on the thread that serves it, and its words aren't what the user sees.
        let Some(pid) = users_app(focused_pid(), apps::frontmost_pid, std::process::id() as i32) else { return vec![] };
        let opts = ObserveOptions { max_nodes: SCREEN_WORDS_NODES, ..Default::default() };
        match self.walk_app(&opts, pid) {
            Ok((o, _)) => crate::format::names_on_screen(&o),
            Err(_) => vec![],
        }
    }

    fn open_places(&self) -> Vec<crate::OpenPlace> {
        if self.require_accessibility().is_err() {
            return vec![];
        }
        places::open(std::process::id() as i32)
    }

    fn screenshot(&self, max_width: u32) -> Result<Screenshot, DesktopError> {
        capture::main_display(self.screen(), max_width)
    }

    fn screenshot_area(&self, area: Rect, max_width: u32) -> Result<Screenshot, DesktopError> {
        capture::area(area, max_width)
    }

    fn display_at(&self, p: Point) -> Rect {
        let (mut id, mut count) = (0, 0);
        // SAFETY: room for one display id; plain display queries.
        let found = unsafe { ffi::CGGetDisplaysWithPoint(ffi::CGPoint { x: p.x, y: p.y }, 1, &mut id, &mut count) };
        if found != 0 || count == 0 {
            return self.screen();
        }
        let b = unsafe { ffi::CGDisplayBounds(id) };
        Rect::new(b.origin.x, b.origin.y, b.size.width, b.size.height)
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
                self.refuse_keys_into_glide()?;
                input::type_text(text, text_field_focused());
                Ok(format!("typed {} characters", text.chars().count()))
            }
            Action::Key { combo } => {
                self.require_accessibility()?;
                let chord = keys::parse(combo).map_err(failed)?;
                self.refuse_keys_into_glide()?;
                input::chord(chord);
                Ok("pressed".into())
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
            Action::OpenUrl { url } => apps::open_url(url, self.front().map(|(app, _)| app).as_deref()),
            Action::OpenApp { name } => {
                let before = focused_pid();
                let opened = apps::open_app(name)?;
                let in_front = self.until_in_front(name, before);
                // Its window drawn and focused, not just the process up.
                self.settle(OPEN_QUIET, OPEN_SETTLE_MAX);
                Ok(if in_front { opened } else { format!("{opened} (not in front yet)") })
            }
            // A wait is the most it may take: it ends as soon as the screen holds still.
            Action::Wait { ms } => {
                let max = Duration::from_millis((*ms).min(10_000));
                let waited = if self.permissions().accessibility {
                    glide_desktop_settle(WAIT_QUIET, max, max > LOAD_WAIT)
                } else {
                    std::thread::sleep(max);
                    max
                };
                Ok(format!("waited {} ms", waited.as_millis()))
            }
        }
    }

    fn pointer(&self) -> Point {
        input::pointer()
    }

    fn settle(&self, quiet: Duration, max: Duration) -> Duration {
        if !self.permissions().accessibility {
            std::thread::sleep(max);
            return max;
        }
        glide_desktop_settle(quiet, max, false)
    }

    fn screen(&self) -> Rect {
        // SAFETY: plain display query.
        let b = unsafe { ffi::CGDisplayBounds(ffi::CGMainDisplayID()) };
        Rect::new(b.origin.x, b.origin.y, b.size.width, b.size.height)
    }

    fn watch_user(&self, on_signal: Box<dyn Fn(UserSignal) + Send + Sync>) -> Result<(), DesktopError> {
        watch::start(on_signal)
    }

    fn hand_keys_back(&self) -> bool {
        let me = std::process::id() as i32;
        windows::front_app_besides(me).is_some_and(activate::activate)
    }

    fn can_watch(&self) -> bool {
        true
    }

    fn app_names(&self) -> Vec<String> {
        crate::apps::app_names()
    }

    fn window_frame(&self, id: u32) -> Option<Rect> {
        windows::window_frame(id)
    }

    fn keys_whereabouts(&self) -> String {
        let me = std::process::id() as i32;
        let name = |pid: Option<i32>| pid.map_or("none".to_string(), |p| format!("{} ({p})", activate::names_of(p).first().cloned().unwrap_or_default()));
        let focused = Ax::system_wide().element("AXFocusedApplication").and_then(|a| a.pid());
        format!("focused {}, frontmost {}, hand to {}", name(focused), name(activate::frontmost()), name(windows::front_app_besides(me)))
    }

    fn keyboard_on_glide(&self) -> bool {
        let me = std::process::id() as i32;
        Ax::system_wide().element("AXFocusedApplication").and_then(|a| a.pid()) == Some(me)
    }
}

/// The screen counts as settled once it has held still this long after a wait…
const WAIT_QUIET: Duration = Duration::from_millis(200);
/// …or after an app came to the front (its window drawing, its document opening).
const OPEN_QUIET: Duration = Duration::from_millis(150);
const OPEN_SETTLE_MAX: Duration = Duration::from_millis(1_500);
/// When to start asking whether the app opened is one that never comes to the front.
const BACKGROUND_CHECK_AFTER: Duration = Duration::from_millis(300);
/// The longest an app may take to come to the front after `open`.
const OPEN_MAX: Duration = Duration::from_secs(4);

/// A wait longer than this is for something to load: it ends early only once the screen
/// changed and then held still. A shorter one is for the screen to settle after a step.
const LOAD_WAIT: Duration = Duration::from_millis(1_000);

fn glide_desktop_settle(quiet: Duration, max: Duration, after_change: bool) -> Duration {
    crate::settle::until_quiet(quiet, max, after_change, settle::fingerprint, std::thread::sleep)
}

impl MacDesktop {
    /// Waits until the app named `name` (by its display or bundle name, or failing those any app
    /// newly in front) has the keyboard. Whether it got there.
    fn until_in_front(&self, name: &str, before: Option<i32>) -> bool {
        let started = std::time::Instant::now();
        let me = std::process::id() as i32;
        let mut checks = 0u32;
        while started.elapsed() < OPEN_MAX {
            let pid = focused_pid();
            if pid.is_some_and(|p| p != me && (Some(p) != before || activate::is_named(name, &activate::names_of(p)))) {
                return true;
            }
            // Glide's panel can keep the keyboard while the app is in front all the same (it
            // already was, or the keys didn't move): what the user sees is what counts.
            if (pid == Some(me) || pid.is_none())
                && checks.is_multiple_of(4)
                && apps::frontmost_pid().is_some_and(|p| p != me && activate::is_named(name, &activate::names_of(p)))
            {
                return true;
            }
            // A menu-bar app runs but never comes forward: once it runs, it's as open as it gets.
            checks += 1;
            if started.elapsed() > BACKGROUND_CHECK_AFTER && checks.is_multiple_of(8) && activate::runs_in_background(name) {
                return true;
            }
            std::thread::sleep(crate::settle::POLL);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::users_app;

    #[test]
    fn screen_words_come_from_the_users_app_never_glides_own() {
        let own = 42;
        assert_eq!(users_app(Some(7), || panic!("not asked"), own), Some(7), "the app with the keyboard");
        assert_eq!(users_app(Some(own), || Some(9), own), Some(9), "Glide's panel has the keys: the app in front");
        assert_eq!(users_app(None, || Some(9), own), Some(9));
        assert_eq!(users_app(Some(own), || Some(own), own), None, "Glide alone: nothing to read");
        assert_eq!(users_app(None, || None, own), None);
    }
}
