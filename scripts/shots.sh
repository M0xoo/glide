#!/bin/sh
# Render every panel and stage scene headlessly, then compose the README images in docs/.
# Usage: scripts/shots.sh   (macOS, needs Xcode for the compose step)
set -eu
cd "$(dirname "$0")/.."
cargo build -q -p glide
for scene in idle listening working working_voice speaking talking typing review ask answer long_answer paused setup; do
  GLIDE_PREVIEW=panel ./target/debug/glide --snap "shots/panel-$scene.png" --scene "$scene" >/dev/null 2>&1
done
GLIDE_PREVIEW=stage ./target/debug/glide --snap shots/stage-acting.png --scene acting >/dev/null 2>&1
sips -c 760 1700 --cropOffset 250 1000 shots/stage-acting.png --out docs/stage.png >/dev/null
DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}" xcrun swift scripts/compose-shots.swift
