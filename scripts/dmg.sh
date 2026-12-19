#!/bin/sh
# Package a signed, notarized target/Glide.app (scripts/bundle.sh release --notarize) as
# target/Glide.dmg and target/Glide.zip for a release. The DMG is signed, notarized and stapled
# too. Uses the same GLIDE_NOTARY_* credentials as bundle.sh.
set -eu
cd "$(dirname "$0")/.."
app="target/Glide.app"
xcrun stapler validate "$app" >/dev/null || { echo "$app isn't notarized: run scripts/bundle.sh release --notarize" >&2; exit 1; }
identity=$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application[^"]*\)".*/\1/p' | head -1)
[ -n "$identity" ] || { echo "no Developer ID Application identity" >&2; exit 1; }
if [ -n "${GLIDE_NOTARY_PROFILE:-}" ]; then
  set -- --keychain-profile "$GLIDE_NOTARY_PROFILE"
else
  set -- --key "${GLIDE_NOTARY_KEY:?}" --key-id "${GLIDE_NOTARY_KEY_ID:?}" --issuer "${GLIDE_NOTARY_ISSUER:?}"
fi

rm -rf target/dmg target/Glide.dmg target/Glide.zip
mkdir -p target/dmg
ditto "$app" target/dmg/Glide.app
ln -s /Applications target/dmg/Applications
hdiutil create -volname Glide -srcfolder target/dmg -ov -format UDZO -fs HFS+ target/Glide.dmg >/dev/null
rm -rf target/dmg
codesign --force --sign "$identity" --timestamp target/Glide.dmg
xcrun notarytool submit target/Glide.dmg "$@" --wait --timeout 30m
xcrun stapler staple target/Glide.dmg
spctl --assess --type open --context context:primary-signature -v target/Glide.dmg
ditto -c -k --keepParent "$app" target/Glide.zip
ls -la target/Glide.dmg target/Glide.zip
