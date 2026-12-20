#!/usr/bin/env bash
# Install FrameFerry for the current user (no root): binaries, menu entry and icon.
#   packaging/linux/install.sh            # build release and install into ~/.local
#   PREFIX=/usr/local sudo -E packaging/linux/install.sh
#   packaging/linux/install.sh --uninstall
set -euo pipefail
cd "$(dirname "$0")/../.."

PREFIX="${PREFIX:-$HOME/.local}"
BIN="$PREFIX/bin"
APPS="$PREFIX/share/applications"
ICONS="$PREFIX/share/icons/hicolor"

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$BIN/frameferry" "$BIN/frameferry-gui" "$APPS/frameferry.desktop"
  for s in 64 128 256 512; do rm -f "$ICONS/${s}x${s}/apps/frameferry.png"; done
  echo "uninstalled from $PREFIX"
  exit 0
fi

cargo build --release --bins
install -Dm755 target/release/frameferry "$BIN/frameferry"
install -Dm755 target/release/frameferry-gui "$BIN/frameferry-gui"
install -Dm644 packaging/linux/frameferry.desktop "$APPS/frameferry.desktop"
for s in 64 128 256 512; do
  dir="$ICONS/${s}x${s}/apps"
  mkdir -p "$dir"
  if command -v ffmpeg >/dev/null; then
    ffmpeg -v error -y -i assets/icon.png -vf "scale=$s:$s" "$dir/frameferry.png"
  else
    cp assets/icon.png "$dir/frameferry.png"
  fi
done
command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q "$ICONS" 2>/dev/null || true
echo "installed into $PREFIX (make sure $BIN is on your PATH)"
