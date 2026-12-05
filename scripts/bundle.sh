#!/bin/sh
# Builds a release binary and wraps it in "dist/Rimble DB Client.app" (Apple Silicon only).
#
# Signing: with RIMBLE_SIGN_IDENTITY set (e.g. "Developer ID Application"), the app is
# signed with that identity, the hardened runtime and a secure timestamp, as notarization
# requires. Without it, an ad-hoc signature lets Gatekeeper and the Keychain identify the
# app on this Mac only.
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p rimble-db-client
APP="dist/Rimble DB Client.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/aarch64-apple-darwin/release/rimble-db-client "$APP/Contents/MacOS/"
cp packaging/Info.plist "$APP/Contents/"
cp packaging/AppIcon.icns "$APP/Contents/Resources/"
if [ -n "${RIMBLE_SIGN_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$RIMBLE_SIGN_IDENTITY" "$APP"
  codesign --verify --strict --verbose=1 "$APP"
else
  codesign --force --sign - "$APP"
fi
echo "built: $APP"
