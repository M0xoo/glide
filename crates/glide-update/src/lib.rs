//! Glide updates itself from its GitHub releases.
//!
//! - [`Updater::check`] asks GitHub for the latest release (quietly once after launch and once a
//!   day, or when the user picks "Check for Updates…");
//! - [`Updater::install`] downloads it, proves it's a notarized Glide from our team, swaps the
//!   bundle in place and relaunches (see [`install`]).
//!
//! The menu-bar menu reads [`Updater::status`] each time it opens; `on_change` hears every change
//! along with whether the user asked for it, so only those get an answer on screen.

mod bundle;
mod install;
mod release;
mod shell;
mod version;

pub use bundle::Bundle;
pub use install::{requirement, verify, Step, BUNDLE_ID, TEAM};
pub use release::{parse as parse_release, Release, LATEST};
pub use version::Version;

use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where the updater stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    /// Downloading, verifying or swapping in this release.
    Working(Release, Step),
    /// The new version is in place; the app should quit so it can reopen.
    Installed(Release),
    Failed(String),
}

impl Status {
    pub fn busy(&self) -> bool {
        matches!(self, Status::Checking | Status::Working(..) | Status::Installed(_))
    }
}

type Fetch = dyn Fn() -> Result<Release, String> + Send + Sync;
type OnChange = dyn Fn(&Status, bool) + Send + Sync;

#[derive(Clone)]
pub struct Updater {
    current: Bundle,
    status: Arc<Mutex<Status>>,
    fetch: Arc<Fetch>,
    on_change: Arc<OnChange>,
}

impl Updater {
    /// The updater for the running app; `None` outside an app bundle (`cargo run`), where
    /// there's nothing to replace. `on_change(status, asked)`: `asked` is true when the user
    /// started what changed.
    pub fn for_this_app(on_change: impl Fn(&Status, bool) + Send + Sync + 'static) -> Option<Self> {
        let current = Bundle::current()?;
        let agent = format!("Glide/{}", current.version);
        Some(Self::new(current, move || release::fetch(LATEST, &agent), on_change))
    }

    pub fn new(
        current: Bundle,
        fetch: impl Fn() -> Result<Release, String> + Send + Sync + 'static,
        on_change: impl Fn(&Status, bool) + Send + Sync + 'static,
    ) -> Self {
        Updater { current, status: Arc::new(Mutex::new(Status::Idle)), fetch: Arc::new(fetch), on_change: Arc::new(on_change) }
    }

    pub fn current(&self) -> &Bundle {
        &self.current
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn set(&self, status: Status, asked: bool) {
        *self.status.lock().unwrap_or_else(|p| p.into_inner()) = status.clone();
        (self.on_change)(&status, asked);
    }

    /// Move to what `next` makes of the current status, deciding and changing under one lock,
    /// so a daily check, a check the user asked for and an install can't step on each other.
    /// Returns the status it moved from; `None` (and no change) when `next` says no.
    fn transition(&self, asked: bool, next: impl FnOnce(&Status) -> Option<Status>) -> Option<Status> {
        let mut status = self.status.lock().unwrap_or_else(|p| p.into_inner());
        let to = next(&status)?;
        let from = std::mem::replace(&mut *status, to.clone());
        drop(status);
        (self.on_change)(&to, asked);
        Some(from)
    }

    /// Check now, on this thread. `asked`: the user picked "Check for Updates…". A check the user
    /// didn't ask for that fails leaves no trace (they're offline; the next one will tell).
    pub fn check_now(&self, asked: bool) {
        let Some(before) = self.transition(asked, |s| (!s.busy()).then_some(Status::Checking)) else { return };
        let after = match (self.fetch)() {
            Ok(r) if r.version > self.current.version => Status::Available(r),
            Ok(_) => Status::UpToDate,
            Err(_) if !asked => before,
            Err(e) => Status::Failed(format!("Couldn't check for updates: {e}")),
        };
        self.transition(asked, |s| (*s == Status::Checking).then_some(after));
    }

    /// Check on a worker thread.
    pub fn check(&self, asked: bool) {
        let me = self.clone();
        std::thread::spawn(move || me.check_now(asked));
    }

    /// Check `first` after launch, then every `every`, for as long as the app runs.
    pub fn check_periodically(&self, first: Duration, every: Duration) {
        let me = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(first);
            loop {
                me.check_now(false);
                std::thread::sleep(every);
            }
        });
    }

    /// Install the release found by the last check, on a worker thread; ends in
    /// [`Status::Installed`] (relaunch arranged; the app should now quit) or [`Status::Failed`].
    /// Only one install runs: the status turns to Working before this returns, so a second pick
    /// of the menu item (or a check) finds it busy.
    pub fn install(&self) {
        let started = self.transition(true, |s| match s {
            Status::Available(r) => Some(Status::Working(r.clone(), Step::Downloading)),
            _ => None,
        });
        let Some(Status::Available(release)) = started else { return };
        let me = self.clone();
        std::thread::spawn(move || {
            let step = |s: Step| me.set(Status::Working(release.clone(), s), true);
            let after = match install::install(&release, &me.current, &step) {
                Err(e) => Status::Failed(format!("Couldn't update Glide: {e}")),
                Ok(()) => match install::relaunch_after_exit(&me.current.path) {
                    Ok(()) => Status::Installed(release),
                    // The new version is in place; only the reopening is left to the user.
                    Err(e) => Status::Failed(format!(
                        "Glide {} is installed, but Glide couldn't reopen itself ({e}). Quit Glide and open it again.",
                        release.version
                    )),
                },
            };
            me.set(after, true);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(v: &str) -> Release {
        parse_release(&format!(r#"{{"tag_name":"v{v}","html_url":"h","assets":[{{"name":"Glide.zip","browser_download_url":"u"}}]}}"#)).unwrap()
    }

    /// Every status change the updater reported, with whether it was asked for.
    type Seen = Arc<Mutex<Vec<(Status, bool)>>>;

    fn updater(installed: &str, latest: Result<Release, String>) -> (Updater, Seen) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let current = Bundle { path: "/Applications/Glide.app".into(), version: Version::parse(installed).unwrap() };
        let u = Updater::new(current, move || latest.clone(), move |s, asked| log.lock().unwrap().push((s.clone(), asked)));
        (u, seen)
    }

    #[test]
    fn a_newer_release_is_offered() {
        let (u, seen) = updater("0.2.0", Ok(release("0.3.0")));
        u.check_now(true);
        assert_eq!(u.status(), Status::Available(release("0.3.0")));
        assert_eq!(seen.lock().unwrap()[0], (Status::Checking, true));
    }

    #[test]
    fn the_same_or_an_older_release_means_up_to_date() {
        for latest in ["0.2.0", "0.1.9"] {
            let (u, _) = updater("0.2.0", Ok(release(latest)));
            u.check_now(false);
            assert_eq!(u.status(), Status::UpToDate);
        }
    }

    #[test]
    fn a_failed_check_is_only_reported_when_the_user_asked() {
        let (u, _) = updater("0.2.0", Err("offline".into()));
        u.check_now(false);
        assert_eq!(u.status(), Status::Idle);
        u.check_now(true);
        assert_eq!(u.status(), Status::Failed("Couldn't check for updates: offline".into()));
    }

    #[test]
    fn a_quiet_failure_keeps_an_update_already_found() {
        let (u, _) = updater("0.2.0", Ok(release("0.3.0")));
        u.check_now(false);
        let u = Updater { fetch: Arc::new(|| Err("offline".to_string())), ..u };
        u.check_now(false);
        assert_eq!(u.status(), Status::Available(release("0.3.0")));
    }

    #[test]
    fn picking_install_twice_starts_one_install() {
        let (u, seen) = updater("0.2.0", Ok(release("0.3.0")));
        // A folder that doesn't exist: the install fails at once, before any download.
        let current = Bundle { path: "/nonexistent-glide-update-test/Glide.app".into(), ..u.current.clone() };
        let u = Updater { current, ..u };
        u.check_now(false);
        u.install();
        assert!(matches!(u.status(), Status::Working(..) | Status::Failed(_)), "busy as soon as install returns");
        u.install();
        let failed = (0..500).find_map(|_| match u.status() {
            Status::Failed(why) => Some(why),
            _ => {
                std::thread::sleep(Duration::from_millis(10));
                None
            }
        });
        assert!(failed.expect("the install ended").contains("can't write to"));
        let installs = seen.lock().unwrap().iter().filter(|(s, _)| matches!(s, Status::Working(..))).count();
        assert_eq!(installs, 1);
    }
}
