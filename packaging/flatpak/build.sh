#!/usr/bin/env bash
# Build and install the FrameFerry Flatpak locally (Linux). Needs flatpak, flatpak-builder, python3.
set -euo pipefail
cd "$(dirname "$0")"
gen=flatpak-cargo-generator.py
[[ -f $gen ]] || curl -fsSLo "$gen" https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py
python3 -m pip install --user --quiet aiohttp toml 2>/dev/null || true
python3 "$gen" ../../Cargo.lock -o cargo-sources.json
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak-builder --user --install-deps-from=flathub --force-clean --install build-dir io.github.drakeg.FrameFerry.yml
echo "Run: flatpak run io.github.drakeg.FrameFerry"
