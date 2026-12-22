//! Handing the keyboard to another app. Glide is a regular app (it's in the Dock): once the user
//! types into its panel it is the active app, and hiding the panel gives up the key window but
//! not activation, so keys still go nowhere. Since macOS 14 activation is cooperative: another
//! app comes forward when the active one hands it over, which is what Glide does here.

use std::ffi::{c_char, c_void};

type Id = *mut c_void;
type Sel = *mut c_void;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

/// Makes the app with process id `pid` the active one (`NSRunningApplication`, safe off the
/// main thread). Whether it took the request.
pub fn activate(pid: i32) -> bool {
    // SAFETY: objc_msgSend called through the exact signatures of the two methods; the class and
    // selectors exist in AppKit; the returned app is autoreleased into the pool around it.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let class = objc_getClass(c"NSRunningApplication".as_ptr());
        let lookup: extern "C" fn(Id, Sel, i32) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let app = lookup(class, sel_registerName(c"runningApplicationWithProcessIdentifier:".as_ptr()), pid);
        let done = !app.is_null() && {
            let activate: extern "C" fn(Id, Sel, usize) -> bool = std::mem::transmute(objc_msgSend as *const ());
            activate(app, sel_registerName(c"activateWithOptions:".as_ptr()), 0)
        };
        objc_autoreleasePoolPop(pool);
        done
    }
}

/// The process id of `NSWorkspace`'s frontmost (active) app.
pub fn frontmost() -> Option<i32> {
    // SAFETY: objc_msgSend through the exact signatures of the methods named; the objects are
    // autoreleased into the pool around the calls.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let send: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let pid: extern "C" fn(Id, Sel) -> i32 = std::mem::transmute(objc_msgSend as *const ());
        let ws = send(objc_getClass(c"NSWorkspace".as_ptr()), sel_registerName(c"sharedWorkspace".as_ptr()));
        let app = if ws.is_null() { ws } else { send(ws, sel_registerName(c"frontmostApplication".as_ptr())) };
        let out = (!app.is_null()).then(|| pid(app, sel_registerName(c"processIdentifier".as_ptr())));
        objc_autoreleasePoolPop(pool);
        out
    }
}

/// The names the app with process id `pid` goes by: its display name ("iTerm2", "Code") and its
/// bundle's file name ("iTerm", "Visual Studio Code"), which is what `open -a` takes.
pub fn names_of(pid: i32) -> Vec<String> {
    // SAFETY: objc_msgSend called through the exact signatures of the methods named; every
    // object returned is autoreleased into the pool, and the C strings copied before it drains.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let send: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let lookup: extern "C" fn(Id, Sel, i32) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let utf8: extern "C" fn(Id, Sel) -> *const c_char = std::mem::transmute(objc_msgSend as *const ());
        let text = |s: Id| -> Option<String> {
            if s.is_null() {
                return None;
            }
            let p = utf8(s, sel_registerName(c"UTF8String".as_ptr()));
            (!p.is_null()).then(|| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned())
        };
        let mut out = Vec::new();
        let app = lookup(objc_getClass(c"NSRunningApplication".as_ptr()), sel_registerName(c"runningApplicationWithProcessIdentifier:".as_ptr()), pid);
        if !app.is_null() {
            out.extend(text(send(app, sel_registerName(c"localizedName".as_ptr()))));
            let url = send(app, sel_registerName(c"bundleURL".as_ptr()));
            if !url.is_null() {
                let file = text(send(url, sel_registerName(c"lastPathComponent".as_ptr())));
                out.extend(file.map(|f| f.trim_end_matches(".app").to_string()));
            }
        }
        objc_autoreleasePoolPop(pool);
        out
    }
}

/// Whether an app named `asked` runs without a Dock icon or windows of its own to bring forward
/// (a menu-bar app, a background agent: `activationPolicy` other than regular). Such an app
/// never comes to the front, so there's nothing to wait for once it runs.
pub fn runs_in_background(asked: &str) -> bool {
    pids(|policy| policy != 0).into_iter().any(|p| is_named(asked, &names_of(p)))
}

/// The apps with a Dock icon that are running (NSApplicationActivationPolicyRegular).
pub fn regular_pids() -> Vec<i32> {
    pids(|policy| policy == 0)
}

/// The running apps whose activation policy passes `wanted` (NSApplicationActivationPolicyRegular = 0).
fn pids(wanted: impl Fn(isize) -> bool) -> Vec<i32> {
    // SAFETY: objc_msgSend through the exact signatures of the methods named; the array and its
    // apps are autoreleased into the pool around the walk, which copies what it needs out first.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let send: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let count: extern "C" fn(Id, Sel) -> usize = std::mem::transmute(objc_msgSend as *const ());
        let at: extern "C" fn(Id, Sel, usize) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let policy: extern "C" fn(Id, Sel) -> isize = std::mem::transmute(objc_msgSend as *const ());
        let pid: extern "C" fn(Id, Sel) -> i32 = std::mem::transmute(objc_msgSend as *const ());
        let workspace = send(objc_getClass(c"NSWorkspace".as_ptr()), sel_registerName(c"sharedWorkspace".as_ptr()));
        let apps = if workspace.is_null() { std::ptr::null_mut() } else { send(workspace, sel_registerName(c"runningApplications".as_ptr())) };
        let mut found = Vec::new();
        if !apps.is_null() {
            for i in 0..count(apps, sel_registerName(c"count".as_ptr())) {
                let app = at(apps, sel_registerName(c"objectAtIndex:".as_ptr()), i);
                if !app.is_null() && wanted(policy(app, sel_registerName(c"activationPolicy".as_ptr()))) {
                    found.push(pid(app, sel_registerName(c"processIdentifier".as_ptr())));
                }
            }
        }
        objc_autoreleasePoolPop(pool);
        found
    }
}

/// Whether `asked` (what was passed to `open -a`: "iterm", "TextEdit.app") names one of `names`.
pub fn is_named(asked: &str, names: &[String]) -> bool {
    let asked = asked.trim();
    let asked = asked.strip_suffix(".app").unwrap_or(asked);
    let asked = asked.rsplit('/').next().unwrap_or(asked);
    names.iter().any(|n| n.eq_ignore_ascii_case(asked))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_answers_to_its_display_and_bundle_names() {
        let iterm = ["iTerm2".to_string(), "iTerm".to_string()];
        assert!(is_named("iterm", &iterm));
        assert!(is_named("iTerm2", &iterm));
        assert!(is_named("/Applications/iTerm.app", &iterm));
        assert!(!is_named("Terminal", &iterm));
    }

    #[test]
    fn a_regular_app_is_not_a_background_one() {
        assert!(!runs_in_background("Finder"));
        assert!(!runs_in_background("no such app"));
    }

    #[test]
    fn finder_is_found_by_its_pid() {
        let finder = std::process::Command::new("pgrep").args(["-x", "Finder"]).output().unwrap();
        let Ok(pid) = String::from_utf8_lossy(&finder.stdout).trim().parse::<i32>() else { return };
        assert!(is_named("finder", &names_of(pid)), "{:?}", names_of(pid));
    }
}
