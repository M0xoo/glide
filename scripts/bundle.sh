#!/bin/sh
# Build Glide.app so macOS lists it under its own name in Privacy & Security.
# Usage: scripts/bundle.sh [debug|release]   (default: release)
set -eu
profile="${1:-release}"
cd "$(dirname "$0")/.."
if [ "$profile" = release ]; then cargo build -q --release -p glide; else cargo build -q -p glide; fi

app="target/Glide.app"
mkdir -p "$app/Contents/MacOS"
cp "target/$profile/glide" "$app/Contents/MacOS/glide"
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
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAccessibilityUsageDescription</key><string>Glide reads and operates apps on your behalf.</string>
  <key>NSScreenCaptureUsageDescription</key><string>Glide looks at the screen when an app has no accessibility info.</string>
</dict></plist>
PLIST
# Ad-hoc signature with a stable identifier so grants survive rebuilds of the same bundle.
codesign --force --sign - --identifier dev.glide.Glide "$app" >/dev/null 2>&1
echo "$app"
