#!/bin/sh
# Release pipeline for Rimble DB Client.
#
#   scripts/release.sh build <version> [notes.md]
#       Sets the version, builds, signs with Developer ID, notarizes and staples the app,
#       and writes to dist/release/<version>/:
#         Rimble-DB-Client-<version>.dmg               first-time install
#         Rimble-DB-Client-<version>-macos-arm64.zip   in-app updates
#         latest.json                                  update manifest (read via rimble-db-client.io/api/update)
#
#   scripts/release.sh publish <version> [notes.md]
#       Commits the version bump, tags v<version>, pushes, and creates the GitHub release
#       with those three files. The site's /api/update and /download then point at it.
#
# Environment:
#   RIMBLE_SIGN_IDENTITY     codesign identity (default "Developer ID Application")
#   RIMBLE_NOTARY_PROFILE    notarytool keychain profile (default "rimble-notary"),
#                            created once with `xcrun notarytool store-credentials`
set -eu
cd "$(dirname "$0")/.."

REPO="hidemikimura/rimble-db-client"
SITE="https://rimble-db-client.io"
APP_NAME="Rimble DB Client"
IDENTITY="${RIMBLE_SIGN_IDENTITY:-Developer ID Application}"
PROFILE="${RIMBLE_NOTARY_PROFILE:-rimble-notary}"
MIN_MACOS="26.0"

usage() { echo "usage: $0 build|publish <version> [notes.md]" >&2; exit 2; }
[ $# -ge 2 ] || usage
COMMAND="$1"
VERSION="$2"
NOTES="${3:-}"
echo "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' || { echo "version must be x.y.z" >&2; exit 2; }
OUT="dist/release/$VERSION"
DMG="$OUT/Rimble-DB-Client-$VERSION.dmg"
ZIP="$OUT/Rimble-DB-Client-$VERSION-macos-arm64.zip"
MANIFEST="$OUT/latest.json"

set_version() {
  # Only the package's own version line (the first one) in the app crate.
  sed -i '' "1,/^version = /s/^version = \".*\"/version = \"$VERSION\"/" crates/rimble-app/Cargo.toml
  plutil -replace CFBundleShortVersionString -string "$VERSION" packaging/Info.plist
  plutil -replace CFBundleVersion -string "$VERSION" packaging/Info.plist
}

notarize() {
  # $1: file to submit (zip or dmg). Waits for Apple's verdict and prints the log on failure.
  OUTPUT=$(xcrun notarytool submit "$1" --keychain-profile "$PROFILE" --wait 2>&1) || true
  echo "$OUTPUT"
  if ! echo "$OUTPUT" | grep -q "status: Accepted"; then
    ID=$(echo "$OUTPUT" | awk '/  id: /{print $2; exit}')
    [ -n "$ID" ] && xcrun notarytool log "$ID" --keychain-profile "$PROFILE" || true
    echo "notarization failed: $1" >&2
    exit 1
  fi
}

build() {
  set_version
  rm -rf "$OUT"
  mkdir -p "$OUT"
  RIMBLE_SIGN_IDENTITY="$IDENTITY" scripts/bundle.sh
  APP="dist/$APP_NAME.app"

  echo "== notarizing the app"
  ditto -c -k --keepParent "$APP" "$OUT/notarize.zip"
  notarize "$OUT/notarize.zip"
  rm "$OUT/notarize.zip"
  xcrun stapler staple "$APP"

  echo "== update zip"
  ditto -c -k --sequesterRsrc --keepParent "$APP" "$ZIP"

  echo "== disk image"
  STAGE="$OUT/dmg"
  mkdir -p "$STAGE"
  cp -R "$APP" "$STAGE/"
  ln -s /Applications "$STAGE/Applications"
  hdiutil create -volname "$APP_NAME" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null
  rm -rf "$STAGE"
  codesign --force --timestamp --sign "$IDENTITY" "$DMG"
  notarize "$DMG"
  xcrun stapler staple "$DMG"
  spctl --assess --type open --context context:primary-signature --verbose=1 "$DMG"

  echo "== manifest"
  BASE="https://github.com/$REPO/releases/download/v$VERSION"
  python3 - "$VERSION" "$ZIP" "$BASE" "$SITE" "$MIN_MACOS" "$NOTES" > "$MANIFEST" <<'PY'
import datetime, hashlib, json, os, sys
version, zip_path, base, site, min_macos, notes_path = sys.argv[1:7]
notes = open(notes_path, encoding="utf-8").read() if notes_path else ""
digest = hashlib.sha256(open(zip_path, "rb").read()).hexdigest()
print(json.dumps({
    "version": version,
    "published_at": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "notes": notes,
    "notes_url": f"{site}/releases/",
    "minimum_system_version": min_macos,
    "macos_arm64": {
        "zip_url": f"{base}/{os.path.basename(zip_path)}",
        "zip_sha256": digest,
        "zip_size": os.path.getsize(zip_path),
        "dmg_url": f"{base}/Rimble-DB-Client-{version}.dmg",
    },
}, ensure_ascii=False, indent=2))
PY
  ls -lh "$OUT"
}

publish() {
  for f in "$DMG" "$ZIP" "$MANIFEST"; do
    [ -f "$f" ] || { echo "missing $f: run '$0 build $VERSION' first" >&2; exit 1; }
  done
  if [ -n "$(git status --porcelain -- crates/rimble-app/Cargo.toml packaging/Info.plist Cargo.lock)" ]; then
    git add crates/rimble-app/Cargo.toml packaging/Info.plist Cargo.lock
    git commit -m "chore: release v$VERSION"
  fi
  git tag -a "v$VERSION" -m "Rimble DB Client $VERSION"
  git push origin HEAD "v$VERSION"
  NOTES_ARGS="--generate-notes"
  [ -n "$NOTES" ] && NOTES_ARGS="--notes-file $NOTES"
  # shellcheck disable=SC2086
  gh release create "v$VERSION" "$DMG" "$ZIP" "$MANIFEST" --repo "$REPO" --title "$APP_NAME $VERSION" $NOTES_ARGS
}

case "$COMMAND" in
  build) build ;;
  publish) publish ;;
  *) usage ;;
esac
