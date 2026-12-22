//! The simulated disk: paths of folders and files, and a Trash.

use std::collections::BTreeSet;

#[derive(Clone, Debug, Default)]
pub struct Files {
    folders: BTreeSet<String>,
    files: BTreeSet<String>,
    trash: Vec<String>,
}

pub const HOME: &str = "/Users/sim";

impl Files {
    pub fn new() -> Self {
        let mut f = Self::default();
        for d in ["", "/Desktop", "/Documents", "/Downloads"] {
            f.folders.insert(format!("{HOME}{d}"));
        }
        f
    }

    /// `~/x` and `x/` written the way the user would, as a full path without a trailing slash.
    pub fn full(path: &str) -> String {
        let p = path.trim();
        let p = p.strip_prefix('~').map(|r| format!("{HOME}{r}")).unwrap_or_else(|| p.to_string());
        let p = p.trim_end_matches('/');
        if p.is_empty() { "/".into() } else { p.to_string() }
    }

    pub fn add_folder(&mut self, path: &str) {
        let p = Self::full(path);
        // Its parents too, as `mkdir -p` would.
        let mut at = String::new();
        for part in p.split('/').filter(|s| !s.is_empty()) {
            at = format!("{at}/{part}");
            self.folders.insert(at.clone());
        }
    }

    pub fn add_file(&mut self, path: &str) {
        let p = Self::full(path);
        if let Some((dir, _)) = p.rsplit_once('/') {
            self.add_folder(dir);
        }
        self.files.insert(p);
    }

    pub fn is_folder(&self, path: &str) -> bool {
        self.folders.contains(&Self::full(path))
    }

    /// A folder called `name` (whatever the case), wherever it is.
    pub fn has_folder(&self, name: &str) -> bool {
        self.folders.iter().any(|f| f.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    }

    pub fn is_file(&self, path: &str) -> bool {
        self.files.contains(&Self::full(path))
    }

    /// Names in folder `dir`, folders first, each sorted.
    pub fn list(&self, dir: &str) -> Vec<(String, bool)> {
        let dir = Self::full(dir);
        let child = |p: &String| p.strip_prefix(&format!("{dir}/")).filter(|r| !r.is_empty() && !r.contains('/')).map(str::to_string);
        let mut out: Vec<(String, bool)> = self.folders.iter().filter_map(child).map(|n| (n, true)).collect();
        out.extend(self.files.iter().filter_map(child).map(|n| (n, false)));
        out
    }

    pub fn rename(&mut self, from: &str, to: &str) -> bool {
        let (from, to) = (Self::full(from), Self::full(to));
        if self.folders.contains(&to) || self.files.contains(&to) {
            return false;
        }
        if self.files.remove(&from) {
            self.files.insert(to);
            return true;
        }
        if !self.folders.contains(&from) {
            return false;
        }
        let moved: Vec<String> = self.folders.iter().filter(|p| **p == from || p.starts_with(&format!("{from}/"))).cloned().collect();
        for p in moved {
            self.folders.remove(&p);
            self.folders.insert(format!("{to}{}", &p[from.len()..]));
        }
        let moved: Vec<String> = self.files.iter().filter(|p| p.starts_with(&format!("{from}/"))).cloned().collect();
        for p in moved {
            self.files.remove(&p);
            self.files.insert(format!("{to}{}", &p[from.len()..]));
        }
        true
    }

    /// Move to the Trash.
    pub fn trash(&mut self, path: &str) -> bool {
        let p = Self::full(path);
        let gone = self.files.remove(&p) || self.folders.remove(&p);
        if gone {
            self.trash.push(p);
        }
        gone
    }

    pub fn trashed(&self) -> &[String] {
        &self.trash
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_lists_its_children_and_renames_with_them() {
        let mut f = Files::new();
        f.add_file("~/Documents/Drafts/a.txt");
        assert!(f.is_folder("~/Documents/Drafts/"));
        assert_eq!(f.list("~/Documents"), vec![("Drafts".to_string(), true)]);
        assert!(f.rename("~/Documents/Drafts", "~/Documents/Old"));
        assert!(f.is_file("~/Documents/Old/a.txt"));
        assert!(f.trash("~/Documents/Old/a.txt"));
        assert_eq!(f.trashed(), ["/Users/sim/Documents/Old/a.txt"]);
    }
}
