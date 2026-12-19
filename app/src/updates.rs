//! Updates from the menu-bar menu: a quiet check after launch and once a day, "Check for
//! Updates…" on demand, and "Install … and Relaunch" once a newer release is out.
//! Only what the user asked for gets an answer on screen (in the panel).

use glide_engine::Engine;
use glide_update::{Status, Step, Updater, Version};
use rune::TrayItem;
use std::sync::OnceLock;
use std::time::Duration;

static UPDATER: OnceLock<Updater> = OnceLock::new();

const FIRST_CHECK: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// Start updates for this app (nothing when it isn't running from a bundle).
pub fn start(engine: Option<Engine>, show_panel: fn()) {
    let updater = Updater::for_this_app(move |status, asked| {
        crate::menubar::refresh();
        eprintln!("glide: update: {}", log_line(status));
        if asked {
            let current = UPDATER.get().map(|u| u.current().version.clone());
            if let (Some(text), Some(e)) = (current.and_then(|c| message(&c, status)), engine.as_ref()) {
                e.tell(&text);
                show_panel();
            }
        }
        if matches!(status, Status::Installed(_)) {
            if let Some(e) = engine.as_ref() {
                e.shutdown();
            }
            std::process::exit(0);
        }
    });
    if let Some(u) = updater {
        u.check_periodically(FIRST_CHECK, EVERY);
        let _ = UPDATER.set(u);
    }
}

/// What the panel says after something the user asked for.
pub fn message(current: &Version, status: &Status) -> Option<String> {
    Some(match status {
        Status::UpToDate => format!("Glide {current} is up to date."),
        Status::Available(r) => format!(
            "Glide {} is available (you have {current}). [What's new]({})\n\nTo install it, choose **Install Glide {} and Relaunch** in the menu-bar menu.",
            r.version, r.page, r.version
        ),
        Status::Failed(why) => why.clone(),
        _ => return None,
    })
}

/// One line for the log (the e2e tests read it).
fn log_line(status: &Status) -> String {
    match status {
        Status::Available(r) => format!("available {}", r.version),
        Status::Working(r, step) => format!("{step:?} {}", r.version).to_lowercase(),
        Status::Installed(r) => format!("installed {}", r.version),
        Status::Failed(why) => format!("failed: {why}"),
        other => format!("{other:?}").to_lowercase(),
    }
}

/// The menu's update items, as things stand.
pub fn menu_items() -> Vec<TrayItem> {
    let Some(u) = UPDATER.get() else { return Vec::new() };
    let action = |id: &str, label: String, enabled: bool| TrayItem::Action { id: id.into(), label, enabled };
    match u.status() {
        Status::Idle | Status::UpToDate | Status::Failed(_) => vec![action("update-check", "Check for Updates…".into(), true)],
        Status::Checking => vec![action("update-check", "Checking for Updates…".into(), false)],
        Status::Available(r) => vec![
            action("update-install", format!("Install Glide {} and Relaunch", r.version), true),
            action("update-notes", format!("What's New in {}…", r.version), true),
        ],
        Status::Working(r, step) => {
            let doing = match step {
                Step::Downloading => "Downloading",
                Step::Verifying => "Verifying",
                Step::Installing => "Installing",
            };
            vec![action("update-check", format!("{doing} Glide {}…", r.version), false)]
        }
        Status::Installed(_) => vec![action("update-check", "Relaunching…".into(), false)],
    }
}

/// Handle a picked update item; false if `id` isn't one.
pub fn pick(id: &str) -> bool {
    let Some(u) = UPDATER.get() else { return false };
    match id {
        "update-check" => u.check(true),
        "update-install" => u.install(),
        "update-notes" => {
            if let Status::Available(r) = u.status() {
                let _ = std::process::Command::new("/usr/bin/open").arg(&r.page).spawn();
            }
        }
        _ => return false,
    }
    true
}
