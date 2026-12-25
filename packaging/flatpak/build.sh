#!/usr/bin/env bash
# Build and install the FrameFerry Flatpak for the current user (Linux).
# Needs flatpak, flatpak-builder and python3 (with venv). BUNDLE=file.flatpak also writes a
# single-file bundle that installs on another computer.
set -euo pipefail
cd "$(dirname "$0")"
app=io.github.drakeg.FrameFerry
# pinned: this script runs code from another repository
rev=9d86d336a39b9af38b86f114b6ce5820fe260f91
gen=flatpak-cargo-generator-$rev.py
if [[ ! -f $gen ]]; then
  curl -fsSLo "$gen.tmp" "https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/$rev/cargo/flatpak-cargo-generator.py"
  mv "$gen.tmp" "$gen"
fi
[[ -x .venv/bin/pip ]] || python3 -m venv .venv
.venv/bin/pip install --quiet aiohttp tomlkit PyYAML
.venv/bin/python "$gen" ../../Cargo.lock -o cargo-sources.json
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
read -ra extra <<<"${FLATPAK_BUILDER_ARGS:-}"
flatpak-builder --user --install-deps-from=flathub --force-clean --install --repo=repo "${extra[@]}" build-dir "$app.yml"
if [[ -n ${BUNDLE:-} ]]; then
  flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo repo "$BUNDLE" "$app"
fi
echo "Run: flatpak run $app"
