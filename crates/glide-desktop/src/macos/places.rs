//! What's open on this Mac: apps with windows, their titles, and browser tabs, read through
//! accessibility without bringing anything forward.

use super::activate::regular_pids;
use super::ax::Ax;
use crate::OpenPlace;
use glide_core::quick::is_browser;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The whole read stops here: it runs while the user talks, for the end of what they say.
const BUDGET: Duration = Duration::from_millis(700);
/// Tabs are looked for until this long before that, so what was found still arrives.
const SPARE: Duration = Duration::from_millis(200);
/// One answer from an app, at most.
const ANSWER_S: f32 = 0.15;
const MAX_WINDOWS: usize = 6;
const MAX_TABS: usize = 30;
/// Elements looked at to find a window's tab strip.
const MAX_LOOKED: usize = 250;

/// Apps still being read: a hung one is left alone until it answers.
static READING: Mutex<BTreeSet<i32>> = Mutex::new(BTreeSet::new());
/// Each browser's tabs when last read whole, for when there isn't time to.
static LAST: Mutex<BTreeMap<i32, Vec<String>>> = Mutex::new(BTreeMap::new());

struct Done(i32);

impl Drop for Done {
    fn drop(&mut self) {
        reading().remove(&self.0);
    }
}

pub fn open(glide: i32) -> Vec<OpenPlace> {
    let until = Instant::now() + BUDGET;
    // Each app on its own thread: one that's hung holds up only itself.
    let (tx, rx) = std::sync::mpsc::channel();
    for pid in regular_pids().into_iter().filter(|p| *p != glide) {
        if !reading().insert(pid) {
            continue;
        }
        let tx = tx.clone();
        std::thread::spawn(move || {
            let _done = Done(pid);
            one(pid, until - SPARE, &|place| drop(tx.send((pid, place))));
        });
    }
    drop(tx);
    let mut found = BTreeMap::new();
    while let Ok((pid, place)) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
        found.insert(pid, place);
    }
    let mut out: Vec<OpenPlace> = found.into_values().collect();
    // The same order each time, browsers first: what's told is compared with what was told before.
    out.sort_by_cached_key(|p| (!is_browser(&p.app), p.app.to_lowercase(), p.titles.clone()));
    out
}

fn reading() -> std::sync::MutexGuard<'static, BTreeSet<i32>> {
    READING.lock().unwrap_or_else(|p| p.into_inner())
}

/// An app with windows: its name at once, then again with its tabs.
fn one(pid: i32, until: Instant, found: &dyn Fn(OpenPlace)) {
    let app = Ax::application(pid);
    let Some(name) = app.string("AXTitle") else { return };
    let windows = app.elements("AXWindows");
    if windows.is_empty() {
        return;
    }
    found(OpenPlace { app: name.clone(), titles: Vec::new() });
    // Only a browser's titles, for its tabs: other apps' are mail subjects and names in chats.
    if !is_browser(&name) {
        return;
    }
    let (mut titles, mut hidden) = (Vec::new(), false);
    for w in windows.iter().take(MAX_WINDOWS) {
        if Instant::now() >= until {
            break;
        }
        w.answers_within(ANSWER_S);
        if w.string("AXTitle").is_some_and(|t| is_public(&t, &name)) {
            titles.extend(tabs(w, until));
        } else {
            hidden = true;
        }
    }
    let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
    if Instant::now() < until || hidden {
        last.insert(pid, titles.clone());
    } else if let Some(whole) = last.get(&pid) {
        titles.clone_from(whole);
    }
    drop(last);
    if !titles.is_empty() {
        found(OpenPlace { app: name, titles });
    }
}

/// A browser window that's surely not a private one. Chrome and its kind end a title with their
/// own name ("Inbox - Google Chrome", then " – Sam" for a profile) and mark a private one there
/// ("Google Chrome (Incognito)", in whatever language). One that doesn't say (Safari) isn't read.
fn is_public(title: &str, browser: &str) -> bool {
    let Some((_, end)) = title.rsplit_once(" - ") else { return false };
    // Edge says so before its name.
    let marked = title.contains("InPrivate") || ["incognito", "private"].iter().any(|w| end.to_lowercase().contains(w));
    let own = end.split(" – ").next().unwrap_or(end);
    !marked && !end.contains('(') && ["chrome", "chromium", "edge", "brave"].iter().any(|b| browser.to_lowercase().contains(b)) && is_browser(own) && own.ends_with(browser)
}

/// The titles of a browser window's tabs: the buttons of its tab strip. Never into a page.
fn tabs(window: &Ax, until: Instant) -> Vec<String> {
    let in_time = || Instant::now() < until;
    let is = |el: &Ax, role: &str| el.string("AXRole").as_deref() == Some(role);
    let mut queue = VecDeque::from([window.clone()]);
    for _ in 0..MAX_LOOKED {
        let Some(el) = queue.pop_front().filter(|_| in_time()) else { break };
        let children = el.elements("AXChildren");
        children.iter().for_each(|c| c.answers_within(ANSWER_S));
        if is(&el, "AXTabGroup") {
            let found: Vec<String> = children
                .iter()
                .take_while(|_| in_time())
                .filter(|c| is(c, "AXRadioButton"))
                .filter_map(|c| c.string("AXTitle").or_else(|| c.string("AXDescription")))
                .take(MAX_TABS)
                .collect();
            if !found.is_empty() {
                return found;
            }
        }
        queue.extend(children.into_iter().take_while(|_| in_time()).filter(|c| !is(c, "AXWebArea")));
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_private_window_is_never_read() {
        let chrome = |t: &str| super::is_public(t, "Chrome");
        assert!(chrome("Private repo - Google Chrome") && chrome("Inbox - Google Chrome") && chrome("Inbox (3) - Google Chrome – Sam"));
        assert!(!chrome("Clinic - Google Chrome (Incognito)") && !chrome("Clinique - Google Chrome (Navigation privée)"));
        assert!(!super::is_public("Clinic - InPrivate - Microsoft Edge", "Microsoft Edge"));
        assert!(!super::is_public("Clinic", "Safari") && !super::is_public("Clinic - Safari", "Safari"), "can't tell: not read");
    }

    /// `cargo test -p glide-desktop places -- --ignored --nocapture`: only counts are printed.
    #[test]
    #[ignore = "reads this Mac's open windows (needs Accessibility for the terminal)"]
    fn reads_what_is_open() {
        println!("trusted: {}", crate::macos::permissions::current().accessibility);
        let names: Vec<String> = super::regular_pids().into_iter().filter_map(|p| super::Ax::application(p).string("AXTitle")).collect();
        println!("{} apps named, browsers: {:?}", names.len(), names.iter().filter(|n| super::is_browser(n) || n.to_lowercase().contains("chrome")).collect::<Vec<_>>());
        let browsers = super::regular_pids().into_iter().map(super::Ax::application).filter_map(|a| a.string("AXTitle").map(|n| (n, a))).filter(|(n, _)| super::is_browser(n));
        for (name, app) in browsers {
            let windows: Vec<String> = app.elements("AXWindows").iter().filter_map(|w| w.string("AXTitle")).collect();
            println!("{name}: {} windows, {} read", windows.len(), windows.iter().filter(|t| super::is_public(t, &name)).count());
        }
        let t = std::time::Instant::now();
        let open = super::open(std::process::id() as i32);
        println!("{} apps, {} titles in {} ms", open.len(), open.iter().map(|p| p.titles.len()).sum::<usize>(), t.elapsed().as_millis());
    }
}
