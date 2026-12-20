#!/usr/bin/env bash
# Build FrameFerry.app (desktop app + bundled CLI) into dist/.
#   packaging/macos/build-app.sh            # release build
#   PROFILE=debug packaging/macos/build-app.sh
set -euo pipefail
cd "$(dirname "$0")/../.."

PROFILE="${PROFILE:-release}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
APP="dist/FrameFerry.app"

if [ "$PROFILE" = "release" ]; then
  cargo build --release --bins
else
  cargo build --bins
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/bin"
cp "target/$PROFILE/frameferry-gui" "$APP/Contents/MacOS/FrameFerry"
# The CLI lives apart: APFS is case-insensitive, so MacOS/frameferry would replace MacOS/FrameFerry.
cp "target/$PROFILE/frameferry" "$APP/Contents/Resources/bin/frameferry"
sed "s/@VERSION@/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist" >/dev/null

# Icon: assets/icon.png (1024x1024) -> AppIcon.icns
WORK="$(mktemp -d)"
ICONSET="$WORK/AppIcon.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/icon.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$WORK"

# Ad-hoc signature so Gatekeeper treats the bundle as one unit (not notarized).
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || echo "note: codesign skipped"

echo "built $APP ($VERSION, $PROFILE)"
