//! Builds the Swift speech helper (`helper/main.swift`) and puts it next to the binaries
//! (`target/<profile>/glide-voice`), where Glide looks for it and `scripts/bundle.sh` copies it
//! into Glide.app. Without a Swift toolchain the build goes on and voice input reports itself
//! unavailable at runtime.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=helper/main.swift");
    println!("cargo:rerun-if-changed=helper/turn.swift");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let built = out.join("glide-voice");
    let mut swiftc = Command::new("xcrun");
    // The Command Line Tools' Swift may not match the SDK; prefer Xcode's when it's there.
    if std::env::var_os("DEVELOPER_DIR").is_none() && Path::new("/Applications/Xcode.app").exists() {
        swiftc.env("DEVELOPER_DIR", "/Applications/Xcode.app/Contents/Developer");
    }
    let status = swiftc
        .args(["swiftc", "-O", "-swift-version", "5", "-target", "arm64-apple-macos26.0", "helper/main.swift", "helper/turn.swift", "-o"])
        .arg(&built)
        .status();
    match status {
        Ok(s) if s.success() => {
            // OUT_DIR is target/<profile>/build/…/out: the binaries are in build's parent.
            if let Some(bin_dir) = out.ancestors().find(|p| p.file_name().is_some_and(|n| n == "build")).and_then(Path::parent) {
                let _ = std::fs::copy(&built, bin_dir.join("glide-voice"));
            }
        }
        _ => println!("cargo:warning=glide-voice: couldn't build the Swift speech helper; voice input will be unavailable"),
    }
}
