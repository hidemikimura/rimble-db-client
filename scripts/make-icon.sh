#!/bin/sh
# Regenerates the app icon from scripts/make-icon.swift:
#   packaging/AppIcon.icns          (used by scripts/bundle.sh)
#   site/src/assets/app-icon.png    (docs site hero, 512 px)
#   site/public/apple-touch-icon.png (180 px)
# Needs only the Xcode command line tools (swift, sips, iconutil).
set -eu
cd "$(dirname "$0")/.."
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

swift scripts/make-icon.swift "$WORK/icon-1024.png"

SET="$WORK/AppIcon.iconset"
mkdir "$SET"
for size in 16 32 128 256 512; do
  sips -z $size $size "$WORK/icon-1024.png" --out "$SET/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double "$WORK/icon-1024.png" --out "$SET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o packaging/AppIcon.icns

sips -z 512 512 "$WORK/icon-1024.png" --out site/src/assets/app-icon.png >/dev/null
sips -z 180 180 "$WORK/icon-1024.png" --out site/public/apple-touch-icon.png >/dev/null
echo "icon: packaging/AppIcon.icns"
