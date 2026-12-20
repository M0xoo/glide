#!/bin/sh
# Build Glide.app so macOS lists it under its own name in Privacy & Security.
# Usage: scripts/bundle.sh [debug|release] [--notarize] [--install]   (default: release)
#   --notarize  with a Developer ID: send it to Apple's notary service and staple the ticket, so
#               it opens on any Mac without warnings. Credentials, one of:
#                 GLIDE_NOTARY_PROFILE   a `xcrun notarytool store-credentials` keychain profile
#                 GLIDE_NOTARY_KEY, GLIDE_NOTARY_KEY_ID, GLIDE_NOTARY_ISSUER
#                                        an App Store Connect API key (.p8 path, key id, issuer)
#   --install   copies it to /Applications and restarts it.
set -eu
profile="${1:-release}"
shift || true
install=""; notarize=""
for arg in "$@"; do
  case "$arg" in
    --install) install="--install" ;;
    --notarize) notarize=1 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done
cd "$(dirname "$0")/.."
if [ "$profile" = release ]; then cargo build -q --release -p glide; else cargo build -q -p glide; fi

app="target/Glide.app"
# The version is the workspace's (Cargo.toml); the build number counts commits, so it only grows.
version="$(awk -F'"' '/^version *=/ {print $2; exit}' Cargo.toml)"
build="$(git rev-list --count HEAD 2>/dev/null || echo 1)"
mkdir -p "$app/Contents/MacOS"
cp "target/$profile/glide" "$app/Contents/MacOS/glide"
# Voice input's speech helper (built by crates/glide-voice/build.rs). Optional: without it,
# voice input reports itself unavailable.
if [ -x "target/$profile/glide-voice" ]; then cp "target/$profile/glide-voice" "$app/Contents/MacOS/glide-voice"; fi
# The `watch` tool's capture helper (built by crates/glide-watch/build.rs). Optional: without
# it, the tool reports itself unavailable.
if [ -x "target/$profile/glide-watch" ]; then cp "target/$profile/glide-watch" "$app/Contents/MacOS/glide-watch"; fi
# The app icon, from app/assets/glide.png (drawn by scripts/icons.swift).
mkdir -p "$app/Contents/Resources"
iconset="$(mktemp -d)/Glide.iconset"
mkdir -p "$iconset"
for px in 16 32 128 256 512; do
  sips -z $px $px app/assets/glide.png --out "$iconset/icon_${px}x${px}.png" >/dev/null
  sips -z $((px * 2)) $((px * 2)) app/assets/glide.png --out "$iconset/icon_${px}x${px}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Glide.icns"
# The end-of-turn model the speech helper uses (scripts/smart-turn.sh; optional: without it,
# Glide waits for pauses as before).
if model="$(scripts/smart-turn.sh)"; then
  rm -rf "$app/Contents/Resources/smart_turn.mlmodelc"
  cp -R "$model" "$app/Contents/Resources/smart_turn.mlmodelc"
  cp target/smart-turn/LICENSE "$app/Contents/Resources/smart_turn.LICENSE"
fi
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>dev.glide.Glide</string>
  <key>CFBundleName</key><string>Glide</string>
  <key>CFBundleDisplayName</key><string>Glide</string>
  <key>CFBundleExecutable</key><string>glide</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$build</string>
  <key>LSMinimumSystemVersion</key><string>26.0</string>
  <key>CFBundleIconFile</key><string>Glide</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAccessibilityUsageDescription</key><string>Glide reads and operates apps on your behalf.</string>
  <key>NSMicrophoneUsageDescription</key><string>Talk to Glide: hold right Option, or turn on the mic in its panel. Speech is recognized on this Mac, and by Claude Code or Codex when Glide runs on one of them.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>Glide turns what you say into instructions.</string>
  <key>NSScreenCaptureUsageDescription</key><string>Glide looks at the screen when an app has no accessibility info, and watches a window when you ask it to.</string>
</dict></plist>
PLIST
# Sign with a stable identity when there is one, so macOS keeps Accessibility and Screen
# Recording grants across rebuilds. An ad-hoc signature changes with every build, and macOS
# then treats each build as a new app. Override with GLIDE_SIGN_IDENTITY.
identity="${GLIDE_SIGN_IDENTITY:-}"
if [ -z "$identity" ]; then
  for name in "Developer ID Application" "Apple Development" "Glide Local Signing"; do
    if security find-identity -p codesigning | grep -q "\"$name"; then identity="$name"; break; fi
  done
fi
# A Developer ID build is what others can run: hardened runtime (required for notarization),
# a secure timestamp, and only the entitlements in glide.entitlements.
flags=""
case "$identity" in
  "Developer ID Application"*) flags="--options runtime --timestamp --entitlements scripts/glide.entitlements" ;;
esac
if [ -f "$app/Contents/MacOS/glide-voice" ]; then
  # shellcheck disable=SC2086
  codesign --force --sign "${identity:--}" $flags --identifier dev.glide.Glide.voice "$app/Contents/MacOS/glide-voice" >/dev/null
fi
if [ -f "$app/Contents/MacOS/glide-watch" ]; then
  # shellcheck disable=SC2086
  codesign --force --sign "${identity:--}" $flags --identifier dev.glide.Glide.watch "$app/Contents/MacOS/glide-watch" >/dev/null
fi
# shellcheck disable=SC2086
codesign --force --sign "${identity:--}" $flags --identifier dev.glide.Glide "$app" >/dev/null
codesign --verify --deep --strict "$app"
echo "$app (signed: ${identity:-ad-hoc})"

if [ -n "$notarize" ]; then
  case "$identity" in "Developer ID Application"*) ;; *) echo "--notarize needs a Developer ID Application identity" >&2; exit 1 ;; esac
  if [ -n "${GLIDE_NOTARY_PROFILE:-}" ]; then
    set -- --keychain-profile "$GLIDE_NOTARY_PROFILE"
  else
    set -- --key "${GLIDE_NOTARY_KEY:?set GLIDE_NOTARY_PROFILE or GLIDE_NOTARY_KEY}" --key-id "${GLIDE_NOTARY_KEY_ID:?}" --issuer "${GLIDE_NOTARY_ISSUER:?}"
  fi
  zip="target/Glide-notarize.zip"
  rm -f "$zip"
  ditto -c -k --keepParent "$app" "$zip"
  xcrun notarytool submit "$zip" "$@" --wait --timeout 30m
  xcrun stapler staple "$app"
  rm -f "$zip"
  spctl --assess --type execute --verbose=2 "$app"
  echo "$app notarized and stapled"
fi

if [ "$install" = "--install" ]; then
  pkill -f "Glide.app/Contents/MacOS/glide" 2>/dev/null || true
  sleep 0.5
  rm -rf /Applications/Glide.app
  cp -R "$app" /Applications/Glide.app
  open /Applications/Glide.app
  echo "installed /Applications/Glide.app"
fi
