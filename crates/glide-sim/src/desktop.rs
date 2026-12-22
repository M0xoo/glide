//! The simulated Mac: a menu bar, the app in front and its window, a pointer, and the user's
//! hands only when a test lends them ([`SimDesktop::user_moves_pointer`]).

use crate::app::{App, Menu, Widget};
use crate::apps::{calculator::Calculator, finder::Finder, game::Game, textedit::TextEdit};
use crate::files::Files;
use crate::render::{self, Canvas, BLACK, WHITE};
use glide_core::{Permissions, Point, Rect};
use glide_desktop::{Action, Desktop, DesktopError, ElementId, Observation, ObserveOptions, Screenshot, Target, UserSignal};
use std::sync::Mutex;
use std::time::Duration;

/// How long the simulated Mac takes, so timings resemble a real one (measured on a MacBook Pro).
#[derive(Clone, Copy, Debug)]
pub struct Latency {
    pub launch: Duration,
    pub switch: Duration,
    pub action: Duration,
    pub per_char: Duration,
    pub observe: Duration,
    pub screenshot: Duration,
    pub settle: Duration,
}

impl Default for Latency {
    fn default() -> Self {
        Self {
            launch: Duration::from_millis(450),
            switch: Duration::from_millis(120),
            action: Duration::from_millis(15),
            per_char: Duration::from_millis(2),
            observe: Duration::from_millis(40),
            screenshot: Duration::from_millis(120),
            settle: Duration::from_millis(110),
        }
    }
}

/// What an element id in the latest observation stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    /// A menu bar title: 0 the Apple menu, 1 the app's, then its menus.
    MenuTitle(usize),
    MenuItem(usize, usize),
    Widget(usize),
}

/// A menu bar title, where it is, and its items (label, chord).
type MenuTitle = (String, Rect, Vec<(&'static str, &'static str)>);

const SCREEN: Rect = Rect::new(0.0, 0.0, 1440.0, 900.0);
const MENU_BAR: f64 = 24.0;
const PID: i32 = 4242;

struct World {
    apps: Vec<Box<dyn App>>,
    front: Option<usize>,
    files: Files,
    pointer: Point,
    open_menu: Option<usize>,
    /// Ids handed out by the latest observation: what each stood for, where, and its role and
    /// label then (an id whose element changed since fails, as a gone AX element does).
    seen: Vec<(Hit, Rect, String)>,
    log: Vec<String>,
}

type Watcher = Box<dyn Fn(UserSignal) + Send + Sync>;

pub struct SimDesktop {
    world: Mutex<World>,
    watcher: Mutex<Option<Watcher>>,
    pub latency: Latency,
}

impl Default for SimDesktop {
    fn default() -> Self {
        Self::new(Files::new())
    }
}

impl SimDesktop {
    /// A Mac with these files and Finder in front.
    pub fn new(files: Files) -> Self {
        let finder: Box<dyn App> = Box::new(Finder::new(&files));
        let world = World { apps: vec![finder], front: Some(0), files, pointer: Point { x: 700.0, y: 500.0 }, open_menu: None, seen: vec![], log: vec![] };
        Self { world: Mutex::new(world), watcher: Mutex::new(None), latency: Latency::default() }
    }

    fn with<R>(&self, f: impl FnOnce(&mut World) -> R) -> R {
        f(&mut self.world.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Bring an app to the front, starting it if needed. Whether it's installed.
    pub fn open(&self, name: &str) -> bool {
        let launched = self.with(|w| w.open(name));
        match launched {
            Some(true) => std::thread::sleep(self.latency.launch),
            Some(false) => std::thread::sleep(self.latency.switch),
            None => {}
        }
        launched.is_some()
    }

    /// Open TextEdit, in front, with `text` in its document.
    pub fn open_text(&self, text: &str) {
        self.open("TextEdit");
        self.with(|w| {
            if let Some(app) = w.apps.iter_mut().find(|a| a.name() == "TextEdit") {
                let _ = app.set_value(0, text);
            }
        });
    }

    /// A post composer in front, its draft `text` (a link in it shows a preview card).
    pub fn open_composer(&self, text: &str) {
        self.with(|w| {
            w.apps.retain(|a| a.name() != "Composer");
            w.apps.push(Box::new(crate::apps::composer::Composer::with_draft(text)));
            w.front = Some(w.apps.len() - 1);
        });
    }

    /// Start 2048 in a browser tab, seeded, in front.
    pub fn open_game(&self, seed: u64) {
        self.with(|w| {
            w.apps.retain(|a| a.name() != "Google Chrome");
            w.apps.push(Box::new(Game::new(seed)));
            w.front = Some(w.apps.len() - 1);
        });
    }

    /// What a test checks: the state of the app named (its text, display, folder, game).
    pub fn state_of(&self, app: &str) -> Option<String> {
        self.with(|w| w.apps.iter().find(|a| a.name().eq_ignore_ascii_case(app)).map(|a| a.state()))
    }

    pub fn files(&self) -> Files {
        self.with(|w| w.files.clone())
    }

    pub fn front_app(&self) -> Option<String> {
        self.with(|w| w.front.map(|i| w.apps[i].name().to_string()))
    }

    /// Every action performed, in order (`Key cmd+s`, `Type "…"`).
    pub fn log(&self) -> Vec<String> {
        self.with(|w| w.log.clone())
    }

    /// The user's hand on the mouse: what Glide's takeover watch would see.
    pub fn user_moves_pointer(&self, to: Point) {
        self.with(|w| w.pointer = to);
        if let Some(f) = self.watcher.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            f(UserSignal::Pointer(to));
        }
    }
}

impl World {
    /// `Some(true)` if it had to start.
    fn open(&mut self, name: &str) -> Option<bool> {
        let lower = name.trim().trim_end_matches(".app").to_lowercase();
        let lower = match lower.as_str() {
            "chrome" | "google chrome" => "google chrome".to_string(),
            "textedit" | "text edit" => "textedit".to_string(),
            other => other.to_string(),
        };
        if let Some(i) = self.apps.iter().position(|a| a.name().to_lowercase() == lower) {
            self.front = Some(i);
            self.open_menu = None;
            return Some(false);
        }
        let app: Box<dyn App> = match lower.as_str() {
            "textedit" => Box::new(TextEdit::default()),
            "calculator" => Box::new(Calculator::default()),
            "finder" => Box::new(Finder::new(&self.files)),
            "google chrome" => Box::new(Game::new(1)),
            "safari" => Box::new(crate::apps::safari::Safari::default()),
            _ => return None,
        };
        self.apps.push(app);
        self.front = Some(self.apps.len() - 1);
        self.open_menu = None;
        Some(true)
    }

    fn app(&mut self) -> Result<&mut Box<dyn App>, DesktopError> {
        let i = self.front.ok_or_else(|| DesktopError::Failed("no app in front".into()))?;
        Ok(&mut self.apps[i])
    }

    /// The menu bar: Apple, the app, its menus; each with its frame.
    fn menu_bar(&self) -> Vec<MenuTitle> {
        let (name, menus): (String, Vec<Menu>) = match self.front {
            Some(i) => (self.apps[i].name().to_string(), self.apps[i].menus()),
            None => ("Finder".into(), vec![]),
        };
        let mut x = 10.0;
        let mut out = vec![];
        let titles = [("Apple".to_string(), vec![]), (name, vec![("Quit", "cmd+q")])].into_iter().chain(menus.into_iter().map(|(t, items)| (t.to_string(), items)));
        for (title, items) in titles {
            let w = title.chars().count() as f64 * 12.0 + 16.0;
            out.push((title, Rect::new(x, 0.0, w, MENU_BAR), items));
            x += w;
        }
        out
    }

    fn widgets(&self) -> Vec<Widget> {
        self.front.map(|i| self.apps[i].widgets()).unwrap_or_default()
    }

    fn observe(&mut self, opts: &ObserveOptions) -> Observation {
        let mut nodes = vec![];
        let mut seen = vec![];
        let app = self.front.map(|i| self.apps[i].name().to_string()).unwrap_or_default();
        let bar = self.menu_bar();
        let keep = |label: &str, value: Option<&str>| {
            opts.query.as_ref().is_none_or(|q| {
                let q = q.to_lowercase();
                label.to_lowercase().contains(&q) || value.is_some_and(|v| v.to_lowercase().contains(&q))
            })
        };
        let mut push = |hit: Hit, role: &str, label: String, value: Option<String>, frame: Rect, focused: bool, nodes: &mut Vec<glide_desktop::Node>| {
            if nodes.len() >= opts.max_nodes || !keep(&label, value.as_deref()) {
                return;
            }
            seen.push((hit, frame, format!("{app} {role} {label}")));
            nodes.push(glide_desktop::Node { id: seen.len() as ElementId, role: role.into(), label, value, frame, enabled: true, focused });
        };
        for (i, (title, frame, _)) in bar.iter().enumerate() {
            push(Hit::MenuTitle(i), "MenuBarItem", title.clone(), None, *frame, false, &mut nodes);
        }
        if let Some(m) = self.open_menu {
            if let Some((_, frame, items)) = bar.get(m) {
                for (j, (label, chord)) in items.iter().enumerate() {
                    let r = Rect::new(frame.x, MENU_BAR + j as f64 * 22.0, 220.0, 22.0);
                    push(Hit::MenuItem(m, j), "MenuItem", label.to_string(), Some(chord.to_string()), r, false, &mut nodes);
                }
            }
        }
        for (i, w) in self.widgets().into_iter().enumerate() {
            if !opts.include_text && w.role == "StaticText" {
                continue;
            }
            push(Hit::Widget(i), w.role, w.label, w.value, w.frame, w.focused, &mut nodes);
        }
        let truncated = nodes.len() >= opts.max_nodes;
        self.seen = seen;
        let (app, window, frame) = match self.front {
            Some(i) => (self.apps[i].name().to_string(), Some(self.apps[i].title()), Some(self.apps[i].frame())),
            None => ("Finder".into(), None, None),
        };
        Observation { app, pid: PID, window, window_frame: frame, nodes, truncated, screen: SCREEN }
    }

    fn hit_at(&self, p: Point) -> Option<Hit> {
        let inside = |r: &Rect| p.x >= r.x && p.x < r.x + r.w && p.y >= r.y && p.y < r.y + r.h;
        let bar = self.menu_bar();
        if let Some(m) = self.open_menu {
            if let Some((_, frame, items)) = bar.get(m) {
                if let Some(j) = (0..items.len()).find(|j| inside(&Rect::new(frame.x, MENU_BAR + *j as f64 * 22.0, 220.0, 22.0))) {
                    return Some(Hit::MenuItem(m, j));
                }
            }
        }
        if let Some(i) = bar.iter().position(|(_, r, _)| inside(r)) {
            return Some(Hit::MenuTitle(i));
        }
        // Later widgets are drawn on top (a sheet over the window).
        self.widgets().iter().rposition(|w| inside(&w.frame)).map(Hit::Widget)
    }

    fn act_on(&mut self, hit: Hit, twice: bool) -> Result<(), DesktopError> {
        let failed = |e: String| DesktopError::Failed(e);
        match hit {
            Hit::MenuTitle(m) => self.open_menu = if self.open_menu == Some(m) { None } else { Some(m) },
            Hit::MenuItem(m, j) => {
                self.open_menu = None;
                let chord = self.menu_bar().get(m).and_then(|(_, _, items)| items.get(j).map(|(_, c)| *c)).ok_or_else(|| failed("no such menu item".into()))?;
                self.key(chord);
            }
            Hit::Widget(i) => {
                self.open_menu = None;
                let i_files = &mut self.files;
                let app = self.front.map(|f| &mut self.apps[f]).ok_or_else(|| failed("no app in front".into()))?;
                app.press(i, i_files).map_err(failed)?;
                if twice {
                    app.key("cmd+o", i_files);
                }
            }
        }
        Ok(())
    }

    fn key(&mut self, combo: &str) {
        let chord = crate::app::chord(combo);
        if chord == "escape" && self.open_menu.take().is_some() {
            return;
        }
        if chord == "cmd+q" {
            if let Some(i) = self.front.take() {
                if self.apps[i].name() != "Finder" {
                    self.apps.remove(i);
                }
                self.front = self.apps.iter().position(|a| a.name() == "Finder");
            }
            return;
        }
        let files = &mut self.files;
        if let Some(i) = self.front {
            self.apps[i].key(combo, files);
        }
    }

    fn point_of(&self, t: Target) -> Result<Point, DesktopError> {
        match t {
            Target::Point(p) => Ok(p),
            Target::Element(id) => self.live(id).map(|(_, r)| r.center()),
        }
    }

    fn hit_of(&self, id: ElementId) -> Result<Hit, DesktopError> {
        self.live(id).map(|(h, _)| h)
    }

    /// Element `id` of the latest observation, if it is still what it was then.
    fn live(&self, id: ElementId) -> Result<(Hit, Rect), DesktopError> {
        let gone = || DesktopError::NotFound(format!("element {id} (observe again)"));
        let (hit, rect, was) = self.seen.get((id as usize).wrapping_sub(1)).ok_or_else(gone)?;
        let app = self.front.map(|i| self.apps[i].name()).unwrap_or("");
        let now = match *hit {
            Hit::Widget(i) => self.widgets().get(i).map(|w| format!("{app} {} {}", w.role, w.label)),
            Hit::MenuTitle(i) => self.menu_bar().get(i).map(|(t, _, _)| format!("{app} MenuBarItem {t}")),
            Hit::MenuItem(m, j) => (self.open_menu == Some(m)).then(|| self.menu_bar().get(m).and_then(|(_, _, items)| items.get(j).map(|(l, _)| format!("{app} MenuItem {l}")))).flatten(),
        };
        (now.as_ref() == Some(was)).then_some((*hit, *rect)).ok_or_else(gone)
    }

    fn draw(&self) -> Canvas {
        let mut c = Canvas::new(SCREEN.w as usize, SCREEN.h as usize);
        c.fill(Rect::new(0.0, 0.0, SCREEN.w, MENU_BAR), WHITE);
        let bar = self.menu_bar();
        for (title, r, _) in &bar {
            c.text(r.x + 6.0, 5.0, r.w, title, BLACK, 2);
        }
        if let Some(i) = self.front {
            let app = &self.apps[i];
            render::window(&mut c, app.frame(), &app.title(), &app.widgets());
        }
        if let Some((_, frame, items)) = self.open_menu.and_then(|m| bar.get(m)) {
            let menu: Vec<Widget> = items.iter().enumerate().map(|(j, (l, _))| Widget::new("Row", *l, Rect::new(frame.x, MENU_BAR + j as f64 * 22.0, 220.0, 22.0))).collect();
            c.fill(Rect::new(frame.x, MENU_BAR, 220.0, items.len() as f64 * 22.0), WHITE);
            render::window(&mut c, Rect::new(frame.x, MENU_BAR - 28.0, 0.0, 0.0), "", &menu);
        }
        c
    }
}

impl Desktop for SimDesktop {
    fn permissions(&self) -> Permissions {
        Permissions { accessibility: true, screen_recording: true }
    }

    fn request_permissions(&self) {}

    fn observe(&self, opts: &ObserveOptions) -> Result<Observation, DesktopError> {
        std::thread::sleep(self.latency.observe);
        Ok(self.with(|w| w.observe(opts)))
    }

    fn read_front(&self, opts: &ObserveOptions) -> Result<Observation, DesktopError> {
        std::thread::sleep(self.latency.observe);
        Ok(self.with(|w| {
            let seen = w.seen.clone();
            let o = w.observe(opts);
            w.seen = seen;
            o
        }))
    }

    fn screenshot(&self, max_width: u32) -> Result<Screenshot, DesktopError> {
        std::thread::sleep(self.latency.screenshot);
        let canvas = self.with(|w| w.draw());
        let (jpeg, width, height) = canvas.jpeg(max_width);
        Ok(Screenshot { jpeg, width, height, points_per_pixel: SCREEN.w / f64::from(width) })
    }

    fn screenshot_area(&self, area: Rect, max_width: u32) -> Result<Screenshot, DesktopError> {
        std::thread::sleep(self.latency.screenshot);
        let canvas = self.with(|w| w.draw()).crop(area);
        let (jpeg, width, height) = canvas.jpeg(max_width);
        Ok(Screenshot { jpeg, width, height, points_per_pixel: canvas.w as f64 / f64::from(width) })
    }

    fn element_frame(&self, id: ElementId) -> Option<Rect> {
        self.with(|w| w.live(id).ok().map(|(_, r)| r))
    }

    fn perform(&self, action: &Action) -> Result<String, DesktopError> {
        self.with(|w| w.log.push(action.describe()));
        let pause = match action {
            Action::Type { text } => self.latency.per_char * text.chars().count() as u32,
            _ => self.latency.action,
        };
        std::thread::sleep(pause);
        match action {
            Action::Click { target, count, .. } => self.with(|w| {
                let p = w.point_of(*target)?;
                w.pointer = p;
                match w.hit_at(p) {
                    Some(hit) => w.act_on(hit, *count >= 2).map(|()| "clicked".into()),
                    None => {
                        w.open_menu = None;
                        Ok("clicked (nothing there)".into())
                    }
                }
            }),
            Action::Press { id } => self.with(|w| {
                let hit = w.hit_of(*id)?;
                w.act_on(hit, false).map(|()| "pressed".into())
            }),
            Action::Type { text } => self.with(|w| {
                w.open_menu = None;
                let files = &mut w.files;
                let i = w.front.ok_or_else(|| DesktopError::Failed("no app in front".into()))?;
                w.apps[i].type_text(text, files);
                Ok(format!("typed {} characters", text.chars().count()))
            }),
            Action::Key { combo } => self.with(|w| {
                w.key(combo);
                Ok("pressed".into())
            }),
            Action::SetValue { id, text } => self.with(|w| match w.hit_of(*id)? {
                Hit::Widget(i) => w.app()?.set_value(i, text).map(|()| "value set".into()).map_err(DesktopError::Failed),
                _ => Err(DesktopError::Failed("not a field".into())),
            }),
            Action::Focus { id } => self.with(|w| w.hit_of(*id).map(|_| "focused".into())),
            Action::Scroll { .. } => Ok("scrolled".into()),
            Action::Drag { to, .. } | Action::MovePointer { to } => self.with(|w| {
                w.pointer = w.point_of(*to)?;
                Ok("moved".into())
            }),
            Action::OpenUrl { url } => {
                // As on a Mac: a folder's address opens in Finder.
                if let Some(path) = url.strip_prefix("file://") {
                    self.open("Finder");
                    self.with(|w| {
                        let finder = Finder::at(path, &w.files);
                        w.apps.retain(|a| a.name() != "Finder");
                        w.apps.push(Box::new(finder));
                        w.front = Some(w.apps.len() - 1);
                    });
                    return Ok(format!("opened {url}"));
                }
                self.open("Google Chrome");
                if ["mail.google", "gmail"].iter().any(|s| url.contains(s)) {
                    self.with(|w| {
                        w.apps.retain(|a| a.name() != "Google Chrome");
                        w.apps.push(Box::new(crate::apps::webmail::Webmail::load()));
                        w.front = Some(w.apps.len() - 1);
                    });
                } else if !url.contains("localhost") {
                    self.with(|w| {
                        let been: Vec<String> = w.apps.iter().filter(|a| a.name() == "Google Chrome" && a.title().contains('.')).map(|a| a.state()).collect();
                        let mut page = crate::apps::page::Page::at(url);
                        page.been.splice(0..0, been);
                        w.apps.retain(|a| a.name() != "Google Chrome");
                        w.apps.push(Box::new(page));
                        w.front = Some(w.apps.len() - 1);
                    });
                }
                Ok(format!("opened {url}"))
            }
            Action::OpenApp { name } => {
                if self.open(name) {
                    Ok(format!("opened {name}"))
                } else {
                    Err(DesktopError::Failed(format!("Unable to find application named '{name}'")))
                }
            }
            Action::Wait { ms } => {
                // As on the Mac: a short wait ends once the screen holds still (here: at once,
                // after the quiet period); a long one waits for something that won't show.
                let waited = if *ms <= 1_000 { (*ms).min(200) } else { (*ms).min(10_000) };
                std::thread::sleep(Duration::from_millis(waited));
                Ok(format!("waited {waited} ms"))
            }
        }
    }

    fn pointer(&self) -> Point {
        self.with(|w| w.pointer)
    }

    fn screen(&self) -> Rect {
        SCREEN
    }

    fn watch_user(&self, on_signal: Box<dyn Fn(UserSignal) + Send + Sync>) -> Result<(), DesktopError> {
        *self.watcher.lock().unwrap_or_else(|p| p.into_inner()) = Some(on_signal);
        Ok(())
    }

    fn open_places(&self) -> Vec<glide_desktop::OpenPlace> {
        std::thread::sleep(self.latency.observe * 3);
        self.with(|w| w.apps.iter().map(|a| a.name().to_string()).collect::<Vec<_>>()).into_iter().map(|app| glide_desktop::OpenPlace { app, titles: vec![] }).collect()
    }

    fn screen_words(&self) -> Vec<String> {
        self.with(|w| w.widgets().into_iter().map(|w| w.label).filter(|l| !l.is_empty()).collect())
    }

    fn settle(&self, _quiet: Duration, max: Duration) -> Duration {
        let d = self.latency.settle.min(max);
        std::thread::sleep(d);
        d
    }

    fn front(&self) -> Option<(String, Option<String>)> {
        self.with(|w| w.front.map(|i| (w.apps[i].name().to_string(), Some(w.apps[i].title()))))
    }

    fn front_frame(&self) -> Option<Rect> {
        Some(SCREEN)
    }

    /// The apps it can open, as on a Mac that has them installed.
    fn app_names(&self) -> Vec<String> {
        ["Calculator", "Finder", "Google Chrome", "Safari", "TextEdit"].iter().map(|s| s.to_string()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quick() -> SimDesktop {
        let zero = Duration::ZERO;
        let latency = Latency { launch: zero, switch: zero, action: zero, per_char: zero, observe: zero, screenshot: zero, settle: zero };
        SimDesktop { latency, ..Default::default() }
    }

    fn id_of(d: &SimDesktop, label: &str) -> ElementId {
        let o = d.observe(&ObserveOptions::default()).unwrap();
        o.nodes.iter().find(|n| n.label == label).unwrap_or_else(|| panic!("no {label:?} in {:?}", o.nodes)).id
    }

    #[test]
    fn opens_an_app_and_types_into_it() {
        let d = quick();
        d.perform(&Action::OpenApp { name: "TextEdit".into() }).unwrap();
        d.perform(&Action::Type { text: "Buy milk".into() }).unwrap();
        assert_eq!(d.front(), Some(("TextEdit".into(), Some("Untitled".into()))));
        assert_eq!(d.state_of("TextEdit").as_deref(), Some("Buy milk"));
        assert!(d.perform(&Action::OpenApp { name: "Photoshop".into() }).is_err());
    }

    #[test]
    fn a_menu_item_runs_its_chord() {
        let d = quick();
        let file = id_of(&d, "File");
        d.perform(&Action::Press { id: file }).unwrap();
        let new_folder = id_of(&d, "New Folder");
        d.perform(&Action::Click { target: Target::Element(new_folder), button: Default::default(), count: 1 }).unwrap();
        d.perform(&Action::Type { text: "Invoices\n".into() }).unwrap();
        assert!(d.files().is_folder("~/Documents/Invoices"));
    }

    #[test]
    fn an_id_whose_element_changed_fails_instead_of_hitting_another() {
        let d = quick();
        let docs = id_of(&d, "Documents");
        d.perform(&Action::OpenApp { name: "Calculator".into() }).unwrap();
        assert!(matches!(d.perform(&Action::Press { id: docs }), Err(DesktopError::NotFound(_))));
    }

    #[test]
    fn calculator_buttons_are_pressed_by_id() {
        let d = quick();
        d.perform(&Action::OpenApp { name: "Calculator".into() }).unwrap();
        for label in ["7", "Multiply", "6", "Equals"] {
            let id = id_of(&d, label);
            d.perform(&Action::Press { id }).unwrap();
        }
        assert_eq!(d.state_of("Calculator").as_deref(), Some("42"));
    }

    #[test]
    fn the_users_hand_reaches_the_watcher() {
        let d = quick();
        let seen = std::sync::Arc::new(Mutex::new(vec![]));
        let s = seen.clone();
        d.watch_user(Box::new(move |sig| s.lock().unwrap().push(sig))).unwrap();
        d.user_moves_pointer(Point { x: 10.0, y: 10.0 });
        assert_eq!(*seen.lock().unwrap(), vec![UserSignal::Pointer(Point { x: 10.0, y: 10.0 })]);
    }

    #[test]
    fn a_screenshot_is_a_jpeg_of_the_screen() {
        let d = quick();
        d.open_game(3);
        let s = d.screenshot(1280).unwrap();
        assert_eq!((s.width, s.height), (1280, 800));
        std::fs::write(std::env::temp_dir().join("glide-sim-shot.jpg"), &s.jpeg).unwrap();
    }
}
