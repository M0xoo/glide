use super::cf::{self, Cf};
use super::ffi::*;
use glide_core::Permissions;
use std::ptr;

pub fn current() -> Permissions {
    // SAFETY: plain status queries.
    unsafe { Permissions { accessibility: AXIsProcessTrusted() != 0, screen_recording: CGPreflightScreenCaptureAccess() } }
}

/// Show the system prompts, and open Settings at the right pane for anything still missing.
pub fn request() {
    let now = current();
    if !now.accessibility {
        let key = cf::string("AXTrustedCheckOptionPrompt");
        // SAFETY: a one-entry dictionary of CF objects that outlive the call.
        unsafe {
            let keys = [key.as_ptr()];
            let values = [kCFBooleanTrue];
            let dict = CFDictionaryCreate(ptr::null(), keys.as_ptr(), values.as_ptr(), 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
            let dict = Cf::owned(dict);
            AXIsProcessTrustedWithOptions(dict.as_ref().map_or(ptr::null(), Cf::as_ptr));
        }
        open_settings("Privacy_Accessibility");
    }
    if !now.screen_recording {
        // SAFETY: plain request; shows the system prompt once per app.
        unsafe { CGRequestScreenCaptureAccess() };
        open_settings("Privacy_ScreenCapture");
    }
}

fn open_settings(pane: &str) {
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{pane}");
    let _ = std::process::Command::new("open").arg(url).spawn();
}
