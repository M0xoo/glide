//! A second, older-looking copy of Glide in a folder of its own, driven through its real
//! menu-bar menu (System Events), for the update cases.
//!
//! The copy is `target/Glide.app` with its version set to whatever the case needs and re-signed
//! with the local certificate. It runs with its own settings (voice off) and the `claude` stub,
//! so nothing happens on screen. The user's Glide is quit for the case and reopened afterwards.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::app::{app_path, glide_running, quit_glide};
use crate::{out_dir, run, sign_identity, wait_for};

pub struct GlideCopy {
    pub dir: PathBuf,
    pub app: PathBuf,
    log: PathBuf,
    user_had_glide: bool,
}

impl GlideCopy {
    /// Put a copy of the Glide under test in `target/e2e/update/<label>/Glide.app`, claiming
    /// `version`. `writable: false` locks the folder, as a non-admin user's /Applications is.
    pub fn install(label: &str, version: &str, writable: bool) -> GlideCopy {
        let built = app_path();
        assert!(built.exists(), "{} is missing: run scripts/bundle.sh debug first", built.display());
        let user_had_glide = glide_running();
        quit_glide();
        let dir = out_dir().join("update").join(label);
        unlock(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("support")).unwrap();
        std::fs::write(dir.join("support/settings.json"), r#"{"voice":false}"#).unwrap();
        let folder = dir.join("Applications");
        std::fs::create_dir_all(&folder).unwrap();
        let app = folder.join("Glide.app");
        run("ditto", &[s(&built), s(&app)]);
        let plist = app.join("Contents/Info.plist");
        run("plutil", &["-replace", "CFBundleShortVersionString", "-string", version, s(&plist)]);
        let id = sign_identity();
        run("codesign", &["--force", "--preserve-metadata=identifier,entitlements,flags,runtime", "-s", &id, s(&app)]);
        let stub = dir.join("claude.sh");
        std::fs::write(&stub, "#!/bin/bash\ncat > /dev/null\n").unwrap();
        run("chmod", &["+x", s(&stub)]);
        if !writable {
            run("chmod", &["555", s(&folder)]);
        }
        GlideCopy { log: dir.join("glide.log"), dir, app, user_had_glide }
    }

    /// Open the copy and wait until its menu-bar item is up.
    pub fn launch(&self) {
        std::fs::write(&self.log, "").unwrap();
        let support = self.dir.join("support");
        let stub = self.dir.join("claude.sh");
        let status = Command::new("open")
            .args(["-n", "--stdout", s(&self.log), "--stderr", s(&self.log)])
            .args(["--env", &format!("GLIDE_SUPPORT_DIR={}", support.display())])
            .args(["--env", &format!("GLIDE_CLAUDE_BIN={}", stub.display())])
            .arg(&self.app)
            .status()
            .unwrap();
        assert!(status.success(), "couldn't open {}", self.app.display());
        let up = wait_for(Duration::from_secs(20), || self.pid().filter(|_| !self.menu().is_empty()));
        assert!(up.is_some(), "the copy's menu-bar item never appeared");
    }

    /// The copy's process, if it runs.
    pub fn pid(&self) -> Option<u32> {
        let exe = self.app.join("Contents/MacOS/glide");
        let out = Command::new("pgrep").args(["-f", &format!("^{}$", exe.display())]).output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().next()?.trim().parse().ok()
    }

    /// The copy's menu-bar menu, opened and closed again.
    pub fn menu(&self) -> Vec<String> {
        self.menu_and_pick(None)
    }

    /// Open the menu and pick `item`. Panics if it isn't there.
    pub fn pick(&self, item: &str) {
        let items = self.menu_and_pick(Some(item));
        assert!(items.iter().any(|i| i == item), "no {item:?} in the menu: {items:?}");
    }

    fn menu_and_pick(&self, item: Option<&str>) -> Vec<String> {
        let Some(pid) = self.pid() else { return Vec::new() };
        let out = Command::new("osascript").arg("-e").arg(MENU_SCRIPT).arg(pid.to_string()).args(item).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        text.trim().split(", ").filter(|i| !i.is_empty() && *i != "missing value").map(str::to_string).collect()
    }

    /// What Glide logged about updates so far ("glide: update: …" lines, without the prefix).
    pub fn update_log(&self) -> Vec<String> {
        let text = std::fs::read_to_string(&self.log).unwrap_or_default();
        text.lines().filter_map(|l| l.strip_prefix("glide: update: ")).map(str::to_string).collect()
    }

    /// Wait for an update log line starting with `prefix`.
    pub fn wait_log(&self, prefix: &str, timeout: Duration) -> Option<String> {
        wait_for(timeout, || self.update_log().into_iter().find(|l| l.starts_with(prefix)))
    }

    /// The bundle's version now.
    pub fn version(&self) -> String {
        run("plutil", &["-extract", "CFBundleShortVersionString", "raw", "-o", "-", s(&self.app.join("Contents/Info.plist"))]).trim().to_string()
    }
}

impl Drop for GlideCopy {
    fn drop(&mut self) {
        // Bounded: a copy that won't quit (or one that keeps relaunching) gets SIGKILL, and the
        // test run never hangs here.
        for attempt in 0..5 {
            let Some(pid) = self.pid() else { break };
            let signal = if attempt < 2 { "-TERM" } else { "-KILL" };
            let _ = Command::new("kill").args([signal, &pid.to_string()]).status();
            wait_for(Duration::from_secs(5), || (self.pid() != Some(pid)).then_some(()));
        }
        unlock(&self.dir);
        let _ = std::fs::remove_dir_all(&self.dir);
        if self.user_had_glide {
            let _ = Command::new("open").arg("/Applications/Glide.app").status();
        }
    }
}

fn unlock(dir: &Path) {
    let folder = dir.join("Applications");
    if folder.exists() {
        let _ = Command::new("chmod").args(["755"]).arg(&folder).status();
    }
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// `osascript -e MENU_SCRIPT <pid> [item]`: click the process's menu-bar item, list the menu,
/// pick `item` (or close the menu).
const MENU_SCRIPT: &str = r#"on run argv
  set pid to (item 1 of argv) as integer
  tell application "System Events"
    tell (first process whose unix id is pid)
      click menu bar item 1 of menu bar 2
      delay 0.5
      set m to menu 1 of menu bar item 1 of menu bar 2
      set names to name of every menu item of m
      if (count of argv) > 1 then
        click menu item (item 2 of argv) of m
      else
        key code 53
      end if
      return names
    end tell
  end tell
end run"#;
