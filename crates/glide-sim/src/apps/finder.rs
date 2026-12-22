//! A file browser over the simulated disk: a sidebar, the folder's items, Go to Folder,
//! New Folder with its name being edited, Move to Trash.

use crate::app::{chord, App, Menu, Widget};
use crate::files::{Files, HOME};
use glide_core::Rect;

pub struct Finder {
    dir: String,
    /// Names in `dir`, as last listed (kept so indexes hold between a look and an action).
    items: Vec<(String, bool)>,
    selected: Option<String>,
    /// The selected item's name being edited, and the text so far.
    renaming: Option<String>,
    /// The Go to Folder sheet's text, while it's open.
    go_to: Option<String>,
}

const SIDEBAR: [(&str, &str); 4] = [("Desktop", "/Desktop"), ("Documents", "/Documents"), ("Downloads", "/Downloads"), ("sim", "")];

impl Finder {
    pub fn new(files: &Files) -> Self {
        let mut f = Self { dir: format!("{HOME}/Documents"), items: vec![], selected: None, renaming: None, go_to: None };
        f.items = files.list(&f.dir);
        f
    }

    /// Showing `path`, in whoever's home the agent says it is.
    pub fn at(path: &str, files: &Files) -> Self {
        let mut f = Self::new(files);
        let path = &path.replace("%20", " ");
        let inside = path.trim_end_matches('/').strip_prefix("/Users/").map(|p| p.split_once('/').map_or("", |(_, p)| p));
        f.go(&inside.map_or_else(|| path.to_string(), |p| format!("{HOME}/{p}")), files);
        f
    }

    fn open_dir(&mut self, dir: &str, files: &Files) {
        self.dir = Files::full(dir);
        self.items = files.list(&self.dir);
        self.selected = None;
        self.renaming = None;
    }

    fn refresh(&mut self, files: &Files) {
        self.items = files.list(&self.dir);
    }

    fn row(i: usize) -> Rect {
        let w = super::WINDOW;
        Rect::new(w.x + 180.0, w.y + 60.0 + i as f64 * 24.0, w.w - 190.0, 22.0)
    }

    fn finish_rename(&mut self, files: &mut Files) {
        if let (Some(old), Some(new)) = (self.selected.clone(), self.renaming.take()) {
            let new = new.trim().to_string();
            if !new.is_empty() && new != old && files.rename(&format!("{}/{old}", self.dir), &format!("{}/{new}", self.dir)) {
                self.selected = Some(new);
            }
        }
        self.refresh(files);
    }

    fn go(&mut self, path: &str, files: &Files) {
        let p = Files::full(path);
        if files.is_folder(&p) {
            self.open_dir(&p, files);
        } else if files.is_file(&p) {
            let (dir, name) = p.rsplit_once('/').unwrap_or(("/", &p));
            self.open_dir(dir, files);
            self.selected = Some(name.to_string());
        }
    }
}

impl App for Finder {
    fn name(&self) -> &str {
        "Finder"
    }
    fn title(&self) -> String {
        if self.dir == HOME { "sim".into() } else { self.dir.rsplit('/').next().unwrap_or("/").to_string() }
    }
    fn frame(&self) -> Rect {
        super::WINDOW
    }
    fn widgets(&self) -> Vec<Widget> {
        let w = super::WINDOW;
        let mut out = vec![];
        for (i, (label, _)) in SIDEBAR.iter().enumerate() {
            out.push(Widget::new("Row", *label, Rect::new(w.x + 10.0, w.y + 60.0 + i as f64 * 24.0, 160.0, 22.0)));
        }
        for (i, (name, folder)) in self.items.iter().enumerate() {
            let selected = self.selected.as_deref() == Some(name);
            let shown = match (&self.renaming, selected) {
                (Some(text), true) => Widget::new("TextField", "Name", Self::row(i)).value(text.clone()).focused(self.go_to.is_none()),
                _ => Widget::new("Row", name.clone(), Self::row(i)).value(if *folder { "Folder" } else { "Document" }).focused(selected),
            };
            out.push(shown);
        }
        if let Some(text) = &self.go_to {
            let s = Rect::new(w.x + 200.0, w.y + 40.0, 500.0, 120.0);
            out.push(Widget::new("StaticText", "Go to Folder:", Rect::new(s.x + 10.0, s.y + 10.0, 200.0, 20.0)));
            out.push(Widget::new("TextField", "Go to the folder", Rect::new(s.x + 10.0, s.y + 40.0, 480.0, 24.0)).value(text.clone()).focused(true));
            out.push(Widget::new("Button", "Cancel", Rect::new(s.x + 300.0, s.y + 80.0, 80.0, 28.0)));
            out.push(Widget::new("Button", "Go", Rect::new(s.x + 400.0, s.y + 80.0, 80.0, 28.0)));
        }
        out
    }
    fn menus(&self) -> Vec<Menu> {
        vec![
            ("File", vec![("New Folder", "cmd+shift+n"), ("Rename", "return"), ("Move to Trash", "cmd+delete"), ("Open", "cmd+o")]),
            ("Go", vec![("Enclosing Folder", "cmd+up"), ("Documents", "cmd+shift+o"), ("Desktop", "cmd+shift+d"), ("Downloads", "cmd+alt+l"), ("Home", "cmd+shift+h"), ("Go to Folder…", "cmd+shift+g")]),
        ]
    }
    fn press(&mut self, index: usize, files: &mut Files) -> Result<(), String> {
        let widgets = self.widgets();
        let w = widgets.get(index).ok_or("no such element")?;
        if self.go_to.is_some() {
            match w.label.as_str() {
                "Go" => {
                    let path = self.go_to.take().unwrap_or_default();
                    self.go(&path, files);
                }
                "Cancel" => self.go_to = None,
                _ => {}
            }
            return Ok(());
        }
        if index < SIDEBAR.len() {
            self.open_dir(&format!("{HOME}{}", SIDEBAR[index].1), files);
            return Ok(());
        }
        if self.renaming.is_some() && w.role != "TextField" {
            self.finish_rename(files);
        }
        if w.role == "Row" {
            self.selected = Some(w.label.clone());
        }
        Ok(())
    }
    fn key(&mut self, combo: &str, files: &mut Files) -> bool {
        let k = chord(combo);
        if let Some(text) = self.go_to.as_mut() {
            match k.as_str() {
                "return" => {
                    let path = self.go_to.take().unwrap_or_default();
                    self.go(&path, files);
                }
                "escape" => self.go_to = None,
                "delete" => {
                    text.pop();
                }
                "cmd+a" => text.clear(),
                _ => return false,
            }
            return true;
        }
        if let Some(text) = self.renaming.as_mut() {
            match k.as_str() {
                "return" | "tab" => self.finish_rename(files),
                "escape" => self.renaming = None,
                "delete" => {
                    text.pop();
                }
                "cmd+a" => text.clear(),
                _ => return false,
            }
            return true;
        }
        match k.as_str() {
            "cmd+shift+g" => self.go_to = Some(String::new()),
            "cmd+shift+n" => {
                let mut name = "untitled folder".to_string();
                let mut n = 2;
                while files.is_folder(&format!("{}/{name}", self.dir)) {
                    name = format!("untitled folder {n}");
                    n += 1;
                }
                files.add_folder(&format!("{}/{name}", self.dir));
                self.refresh(files);
                self.selected = Some(name.clone());
                // A new folder's name is selected for editing: typing replaces it.
                self.renaming = Some(String::new());
            }
            "return" => {
                if self.selected.is_some() {
                    self.renaming = Some(String::new());
                }
            }
            "cmd+delete" => {
                if let Some(name) = self.selected.take() {
                    files.trash(&format!("{}/{name}", self.dir));
                    self.refresh(files);
                }
            }
            "cmd+o" | "cmd+down" => {
                if let Some(name) = self.selected.clone().filter(|n| self.items.iter().any(|(i, folder)| i == n && *folder)) {
                    self.open_dir(&format!("{}/{name}", self.dir), files);
                }
            }
            "cmd+up" => {
                let up = self.dir.rsplit_once('/').map(|(d, _)| d.to_string()).filter(|d| !d.is_empty()).unwrap_or("/".into());
                self.open_dir(&up, files);
            }
            "cmd+shift+o" => self.open_dir("~/Documents", files),
            "cmd+shift+d" => self.open_dir("~/Desktop", files),
            "cmd+alt+l" => self.open_dir("~/Downloads", files),
            "cmd+shift+h" => self.open_dir("~", files),
            "up" | "down" => {
                let at = self.selected.as_ref().and_then(|s| self.items.iter().position(|(n, _)| n == s));
                let next = match (at, k.as_str()) {
                    (None, _) => 0,
                    (Some(i), "up") => i.saturating_sub(1),
                    (Some(i), _) => (i + 1).min(self.items.len().saturating_sub(1)),
                };
                self.selected = self.items.get(next).map(|(n, _)| n.clone());
            }
            "escape" | "left" | "right" | "cmd+a" => {}
            _ => return false,
        }
        true
    }
    fn type_text(&mut self, text: &str, files: &mut Files) {
        if let Some(t) = self.go_to.as_mut() {
            t.push_str(text.trim_end_matches('\n'));
            if text.ends_with('\n') {
                self.key("return", files);
            }
        } else if let Some(t) = self.renaming.as_mut() {
            t.push_str(text.trim_end_matches('\n'));
            if text.ends_with('\n') {
                self.finish_rename(files);
            }
        } else if let Some(first) = text.chars().next() {
            // Typing in a folder jumps to the first item starting with it.
            let lower = first.to_lowercase().to_string();
            if let Some((name, _)) = self.items.iter().find(|(n, _)| n.to_lowercase().starts_with(&lower)) {
                self.selected = Some(name.clone());
            }
        }
    }
    fn set_value(&mut self, index: usize, text: &str) -> Result<(), String> {
        let widgets = self.widgets();
        match widgets.get(index) {
            Some(w) if w.label == "Go to the folder" => self.go_to = Some(text.to_string()),
            Some(w) if w.role == "TextField" => self.renaming = Some(text.to_string()),
            _ => return Err("not a field".into()),
        }
        Ok(())
    }
    fn state(&self) -> String {
        self.dir.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_and_names_a_folder_then_trashes_a_file_found_by_path() {
        let mut files = Files::new();
        files.add_file("~/Documents/Drafts/old.txt");
        let mut f = Finder::new(&files);
        f.key("cmd+shift+n", &mut files);
        f.type_text("Projects\n", &mut files);
        assert!(files.is_folder("~/Documents/Projects"));
        f.key("cmd+shift+g", &mut files);
        f.type_text("~/Documents/Drafts/old.txt", &mut files);
        f.key("return", &mut files);
        assert_eq!(f.selected.as_deref(), Some("old.txt"));
        f.key("cmd+delete", &mut files);
        assert!(!files.is_file("~/Documents/Drafts/old.txt"));
    }

    #[test]
    fn a_folders_address_shows_that_folder() {
        assert_eq!(Finder::at("/Users/someone/Desktop/", &Files::new()).title(), "Desktop");
    }
}
