#!/bin/sh
# Build Glide.app so macOS lists it under its own name in Privacy & Security.
# Usage: scripts/bundle.sh [debug|release] [--install]   (default: release)
#   --install copies it to /Applications and restarts it.
set -eu
profile="${1:-release}"
install="${2:-}"
cd "$(dirname "$0")/.."
if [ "$profile" = release ]; then cargo build -q --release -p glide; else cargo build -q -p glide; fi

app="target/Glide.app"
mkdir -p "$app/Contents/MacOS"
cp "target/$profile/glide" "$app/Contents/MacOS/glide"
# Voice input's speech helper (built by crates/glide-voice/build.rs). Optional: without it,
# voice input reports itself unavailable.
if [ -x "target/$profile/glide-voice" ]; then cp "target/$profile/glide-voice" "$app/Contents/MacOS/glide-voice"; fi
# The app icon, from app/assets/glide.png (drawn by scripts/icons.swift).
mkdir -p "$app/Contents/Resources"
iconset="$(mktemp -d)/Glide.iconset"
mkdir -p "$iconset"
for px in 16 32 128 256 512; do
  sips -z $px $px app/assets/glide.png --out "$iconset/icon_${px}x${px}.png" >/dev/null
  sips -z $((px * 2)) $((px * 2)) app/assets/glide.png --out "$iconset/icon_${px}x${px}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Glide.icns"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>dev.glide.Glide</string>
  <key>CFBundleName</key><string>Glide</string>
  <key>CFBundleDisplayName</key><string>Glide</string>
  <key>CFBundleExecutable</key><string>glide</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>CFBundleIconFile</key><string>Glide</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAccessibilityUsageDescription</key><string>Glide reads and operates apps on your behalf.</string>
  <key>NSMicrophoneUsageDescription</key><string>Talk to Glide: hold right Option, or turn on the mic in its panel. Speech is recognized on this Mac.</string>
  <key>NSSpeechRecognitionUsageDescription</key><string>Glide turns what you say into instructions, on this Mac.</string>
  <key>NSScreenCaptureUsageDescription</key><string>Glide looks at the screen when an app has no accessibility info.</string>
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
if [ -f "$app/Contents/MacOS/glide-voice" ]; then
  codesign --force --sign "${identity:--}" --identifier dev.glide.Glide.voice "$app/Contents/MacOS/glide-voice" >/dev/null
fi
codesign --force --sign "${identity:--}" --identifier dev.glide.Glide "$app" >/dev/null
echo "$app (signed: ${identity:-ad-hoc})"

if [ "$install" = "--install" ]; then
  pkill -f "Glide.app/Contents/MacOS/glide" 2>/dev/null || true
  sleep 0.5
  rm -rf /Applications/Glide.app
  cp -R "$app" /Applications/Glide.app
  open /Applications/Glide.app
  echo "installed /Applications/Glide.app"
fi
