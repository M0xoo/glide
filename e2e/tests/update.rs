//! Updating Glide from its menu-bar menu, against the real latest release on GitHub.
//!
//! `scripts/e2e.sh update`. Each case runs a copy of the Glide under test that claims an older
//! (or the current) version, and drives its real menu through System Events, so the terminal
//! running the tests needs Accessibility.

use std::time::{Duration, Instant};

use glide_e2e::copy::GlideCopy;
use glide_e2e::report::record;
use glide_e2e::run;
use serde_json::json;

/// The latest published release, straight from GitHub.
fn latest() -> glide_update::Release {
    let json = run("curl", &["-fsSL", "-H", "Accept: application/vnd.github+json", glide_update::LATEST]);
    glide_update::parse_release(&json).expect("GitHub's latest release")
}

#[test]
#[ignore = "real Mac: GitHub, System Events; run with scripts/e2e.sh update"]
fn an_older_glide_updates_itself_from_the_menu_and_relaunches() {
    let latest = latest();
    let v = latest.version.to_string();
    let copy = GlideCopy::install("older", "0.1.0", true);
    copy.launch();
    assert!(copy.menu().iter().any(|i| i == "Check for Updates…"), "menu: {:?}", copy.menu());

    let asked = Instant::now();
    copy.pick("Check for Updates…");
    copy.wait_log(&format!("available {v}"), Duration::from_secs(30)).expect("the check didn't find the release");
    let check_ms = asked.elapsed().as_millis();
    let install_item = format!("Install Glide {v} and Relaunch");
    let menu = copy.menu();
    assert!(menu.contains(&install_item) && menu.contains(&format!("What's New in {v}…")), "menu: {menu:?}");

    let old = copy.pid().unwrap();
    let started = Instant::now();
    copy.pick(&install_item);
    let relaunched = glide_e2e::wait_for(Duration::from_secs(300), || copy.pid().filter(|p| *p != old));
    let install_ms = started.elapsed().as_millis();
    let steps = copy.update_log();
    let passed = relaunched.is_some() && copy.version() == v;
    record("update: an older Glide updates itself", passed, json!({ "check_ms": check_ms, "install_ms": install_ms, "to": v }));
    assert!(relaunched.is_some(), "Glide didn't come back after the update: {steps:?}");
    assert_eq!(copy.version(), v);
    for step in ["downloading", "verifying", "installing", "installed"] {
        assert!(steps.iter().any(|l| l.starts_with(step)), "no {step} step: {steps:?}");
    }
    // The bundle in place is the notarized release, from our team.
    let app = copy.app.to_str().unwrap();
    run("codesign", &["--verify", "--deep", "--strict", "-R", &glide_update::requirement(), app]);
    run("spctl", &["--assess", "--type", "execute", app]);
    let leftovers: Vec<_> = std::fs::read_dir(copy.app.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(leftovers, vec![std::ffi::OsString::from("Glide.app")], "staging bundles left behind");
}

#[test]
#[ignore = "real Mac: GitHub, System Events; run with scripts/e2e.sh update"]
fn the_latest_glide_says_it_is_up_to_date() {
    let v = latest().version.to_string();
    let copy = GlideCopy::install("latest", &v, true);
    copy.launch();
    copy.pick("Check for Updates…");
    let said = copy.wait_log("uptodate", Duration::from_secs(30));
    record("update: the latest says up to date", said.is_some(), json!({}));
    assert!(said.is_some(), "log: {:?}", copy.update_log());
    let menu = copy.menu();
    assert!(menu.iter().any(|i| i == "Check for Updates…") && !menu.iter().any(|i| i.starts_with("Install")), "menu: {menu:?}");
}

#[test]
#[ignore = "real Mac: GitHub, System Events; run with scripts/e2e.sh update"]
fn a_folder_glide_cannot_write_to_leaves_it_untouched() {
    let copy = GlideCopy::install("locked", "0.1.0", false);
    copy.launch();
    let pid = copy.pid();
    copy.pick("Check for Updates…");
    let v = latest().version.to_string();
    copy.wait_log(&format!("available {v}"), Duration::from_secs(30)).expect("the check didn't find the release");
    copy.pick(&format!("Install Glide {v} and Relaunch"));
    let failed = copy.wait_log("failed: Couldn't update Glide: Glide can't write to", Duration::from_secs(30));
    record("update: a locked folder leaves Glide untouched", failed.is_some(), json!({}));
    assert!(failed.is_some(), "log: {:?}", copy.update_log());
    assert_eq!(copy.version(), "0.1.0");
    assert_eq!(copy.pid(), pid, "Glide shouldn't quit when it can't update");
    assert!(copy.menu().iter().any(|i| i == "Check for Updates…"));
}
