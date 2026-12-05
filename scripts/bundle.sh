#!/bin/sh
# Builds a release binary and wraps it in "dist/Rimble DB Client.app" (Apple Silicon only).
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p rimble-db-client
APP="dist/Rimble DB Client.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/aarch64-apple-darwin/release/rimble-db-client "$APP/Contents/MacOS/"
cp packaging/Info.plist "$APP/Contents/"
# Ad-hoc signature so Gatekeeper and the Keychain can identify the app locally.
codesign --force --sign - "$APP"
echo "built: $APP"
