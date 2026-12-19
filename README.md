# FrameFerry

<!-- madmallard-badges:start -->
![Docker](https://img.shields.io/badge/Docker-2496ED?logo=docker&logoColor=white) ![Docker Compose](https://img.shields.io/badge/Docker%20Compose-2496ED?logo=docker&logoColor=white) ![Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)

[![ci](https://github.com/drakeg/frameferry/actions/workflows/ci.yml/badge.svg)](https://github.com/drakeg/frameferry/actions/workflows/ci.yml) [![codeql](https://github.com/drakeg/frameferry/actions/workflows/codeql.yml/badge.svg)](https://github.com/drakeg/frameferry/actions/workflows/codeql.yml) [![License](https://img.shields.io/github/license/drakeg/frameferry)](https://github.com/drakeg/frameferry/blob/HEAD/LICENSE) [![Issues](https://img.shields.io/github/issues/drakeg/frameferry)](https://github.com/drakeg/frameferry/issues) [![Pull requests](https://img.shields.io/github/issues-pr/drakeg/frameferry)](https://github.com/drakeg/frameferry/pulls)
<!-- madmallard-badges:end -->

Pull photos and videos off your iPhone, iPad or the macOS Photos app and turn them into files your editor actually likes — on macOS and Linux.

iPhones shoot HEIC stills and variable-frame-rate HEVC (often HDR/Dolby Vision) video. Many editors choke on that: audio drifts, clips look washed out, Linux builds of DaVinci Resolve won't open H.264/AAC at all. FrameFerry copies the originals, then converts them with a preset matched to your editor.

## Features

- **Three sources:** a USB-connected iPhone/iPad (`device`), the macOS Photos app including iCloud originals (`photos`), or any folder — AirDrop, Image Capture, a mounted phone or a backup (`convert`).
- **Editor presets:** `editor` (H.264/AAC MP4 + JPEG — Filmora, CapCut, iMovie, Premiere, Final Cut, Shotcut, Kdenlive), `prores` (ProRes 422 HQ + TIFF), `dnxhr` (DNxHR HQ + PCM + PNG — DaVinci Resolve on Linux), `original` (plain copy).
- **Fixes the iPhone quirks:** constant frame rate, HDR→SDR tone-mapping (or `--keep-hdr`), rotation, even dimensions, HEIC → JPEG/TIFF/PNG (via `sips` on macOS, `heif-convert` or ffmpeg on Linux).
- **Live Photos:** keep both parts, only the still, or only the motion clip.
- **Incremental and safe:** originals are never changed; a manifest skips anything already converted; outputs are written atomically.
- **Layouts:** mirror source folders, flat, or `YYYY/YYYY-MM-DD`.

## Desktop app

```bash
frameferry-gui
```

Drag photos or videos straight out of **Photos**, Finder or your Linux file manager onto the window (folders work too), or click **Choose photos or videos…** (on macOS the picker's sidebar includes your Photos library). Each item is detected as a photo or video by its contents, shown with the format it will become, and converted with the selected preset into `~/Movies/FrameFerry` (macOS) or `~/Videos/FrameFerry` (Linux).

## Install

A single Rust binary that drives `ffmpeg` (and `gphoto2` / `osxphotos` for device and Photos import).

```bash
# macOS
brew install ffmpeg gphoto2 && pipx install osxphotos
cargo install --git https://github.com/drakeg/frameferry   # installs frameferry and frameferry-gui

# Debian/Ubuntu
sudo apt install ffmpeg gphoto2 libheif-examples libgtk-3-dev   # GTK only needed to build the desktop app
cargo install --git https://github.com/drakeg/frameferry

frameferry doctor   # checks ffmpeg, HEIC support, gphoto2, osxphotos and connected devices
```

## Usage

```bash
# iPhone/iPad over USB: unlock it, tap "Trust", then
frameferry device -o ~/Videos/trip -p editor --layout date

# Apple Photos (macOS), one album, since a date
frameferry photos -o ~/Videos/trip --album "Florida 2026" --since 2026-12-01 -p prores

# A folder you already have
frameferry convert ~/Downloads/AirDrop -o ~/Videos/trip -p dnxhr --live-photos still

frameferry presets   # list presets
```

Add `--dry-run` to preview, `-j 4` for more parallel work, `--force` to redo files.

**iPhone tip:** for full-quality originals, set *Settings → Photos → Transfer to Mac or PC → Keep Originals*.

## Testing

```bash
cargo fmt --check && cargo clippy --all-targets -- -D warnings
cargo test                         # unit + ffmpeg end-to-end tests
docker compose run --rm test       # same suite in a Linux container
```

CI runs on Ubuntu and macOS, plus the Docker suite and CodeQL.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md), [AGENTS.md](AGENTS.md), [SPRINTS.md](SPRINTS.md) and [BACKLOG.md](BACKLOG.md). Licensed under [MIT](LICENSE).
