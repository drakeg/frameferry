# FrameFerry

<!-- madmallard-badges:start -->
![Docker](https://img.shields.io/badge/Docker-2496ED?logo=docker&logoColor=white) ![Docker Compose](https://img.shields.io/badge/Docker%20Compose-2496ED?logo=docker&logoColor=white) ![Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)

[![ci](https://github.com/drakeg/frameferry/actions/workflows/ci.yml/badge.svg)](https://github.com/drakeg/frameferry/actions/workflows/ci.yml) [![codeql](https://github.com/drakeg/frameferry/actions/workflows/codeql.yml/badge.svg)](https://github.com/drakeg/frameferry/actions/workflows/codeql.yml) [![License](https://img.shields.io/github/license/drakeg/frameferry)](https://github.com/drakeg/frameferry/blob/HEAD/LICENSE) [![Issues](https://img.shields.io/github/issues/drakeg/frameferry)](https://github.com/drakeg/frameferry/issues) [![Pull requests](https://img.shields.io/github/issues-pr/drakeg/frameferry)](https://github.com/drakeg/frameferry/pulls)
<!-- madmallard-badges:end -->

Pull photos and videos off your phone, camera, memory card or the macOS Photos app and turn them into files your editor actually likes — on macOS and Linux.

iPhones shoot HEIC stills and variable-frame-rate HEVC (often HDR/Dolby Vision) video. Many editors choke on that: audio drifts, clips look washed out, Linux builds of DaVinci Resolve won't open H.264/AAC at all. FrameFerry copies the originals, then converts them with a preset matched to your editor.

## Features

- **Three sources:** a phone, camera or memory card (`device`: iPhone, iPad, Android, cameras over USB, SD cards), the macOS Photos app including iCloud originals (`photos`), or any folder — AirDrop, Image Capture or a backup (`convert`).
- **Camera files:** AVCHD (`.MTS`), MXF, MKV and WebM video; interlaced video is deinterlaced and stretched pixels become square. RAW photos (CR3, NEF, ARW, RAF, DNG and others) are copied unchanged.
- **Editor presets:** `editor` (H.264/AAC MP4 + JPEG — Filmora, CapCut, iMovie, Premiere, Final Cut, Shotcut, Kdenlive), `prores` (ProRes 422 HQ + TIFF), `dnxhr` (DNxHR HQ + PCM + PNG — DaVinci Resolve on Linux), `compat` (like `editor`, max 4K/60), `shorts` (vertical 1080x1920 for Shorts/Reels/TikTok, blurred background behind landscape clips), `original` (plain copy).
- **Fixes the iPhone quirks:** constant frame rate, HDR→SDR tone-mapping (or `--keep-hdr`), rotation, even dimensions, HEIC → JPEG/TIFF/PNG (via `sips` on macOS with an ffmpeg fallback, `heif-convert` or ffmpeg on Linux). Photo vs. video is decided by file contents, so a clip with the wrong extension is still treated as video.
- **Dolby Vision and Cinematic clips:** Dolby Vision is detected; re-encoding keeps the HLG/HDR10 base layer (tone-mapped or `--keep-hdr`) and the report warns that the Dolby Vision layer was dropped — use `-p original` to keep it. Cinematic-mode clips convert their main picture track; the depth/disparity track is left out.
- **Live Photos:** keep both parts, only the still, or only the motion clip.
- **Pick, trim, join, name:** choose items on a connected phone, camera or card in the app, keep part of a clip, make one video out of several, and name files with templates like `{date}_{name}`.
- **Edit proxies:** `--proxies` adds a small H.264 copy of every video in a `Proxy` folder next to it.
- **Checked copies:** `--verify` compares every plain copy with its original by SHA-256, including copies from earlier runs.
- **Incremental and safe:** originals and files FrameFerry didn't make are never overwritten; a manifest skips anything already converted; outputs are written atomically.
- **Layouts:** mirror source folders, flat, or `YYYY/YYYY-MM-DD`.

## Desktop app

```bash
frameferry-gui
```

Drag photos or videos straight out of **Photos**, Finder or your Linux file manager onto the window (folders work too), click **Add Files…**, or on macOS select items in Photos and click **Add from Photos**. Each item is detected as a photo or video by its contents, shown with a preview and the format it will become, and converted with the selected preset into `~/Movies/FrameFerry` (macOS) or `~/Videos/FrameFerry` (Linux).

**Import from a phone, camera or card:** connect it by USB and unlock it (iPhone: tap *Trust*; Android: choose *File transfer* or *PTP* in the USB notification), or insert the card, and click **Import from Device…**. *Switch to* lists memory cards that are plugged in. Tick single items, whole days or a range (Shift-click). *New only* hides what you imported before. USB devices need `gphoto2` (or `ifuse` for iPhones), cards don't; nothing on the device is changed. The copied originals stay in a hidden folder in your output folder (`.frameferry/picked`) until the app is started a day or more later. **Open folder…** in the same view browses any other folder.

**Trim and join:** **More → Trim…** on a video sets its start and end. **More → Join with the video above** writes both as one file; the first clip sets the size, and clips of another shape get a blurred background.

**File names:** `{date}_{name}`, `Florida {n}` and so on; an example is shown while you type.

**Keyboard and screen readers:** everything works without a mouse. **Help → Keyboard Shortcuts** lists the keys: Tab moves between controls, the arrow keys between items on a device, Space selects, Shift+Space selects a range, Cmd/Ctrl with + and − changes the size. Controls have names for VoiceOver and Orca, and status messages are announced. Dropping files is the only thing that needs a mouse; **Add Files…** does the same.

Which preset for which editor: see the [editor guides](docs/guides/README.md).

### App bundle (macOS) and menu entry (Linux)

```bash
packaging/macos/build-app.sh      # -> dist/FrameFerry.app (drag it to /Applications); CLI inside at Contents/Resources/bin/frameferry
packaging/linux/install.sh        # binaries to ~/.local/bin, FrameFerry in the app menu, "Open with FrameFerry" for photos/videos
packaging/linux/install.sh --uninstall
```

The macOS bundle is ad-hoc signed, not notarized: the first time, right-click it and choose **Open**. The icon comes from `assets/icon.png` (regenerate with `packaging/icon/make-icon.sh`).

## Install

A single Rust binary that drives `ffmpeg` (and `gphoto2` or `ifuse` / `osxphotos` for device and Photos import). HDR tone-mapping uses ffmpeg's `zscale` when your build has it and swscale otherwise (Homebrew's ffmpeg has no `zscale`); `frameferry doctor` shows which.

Prebuilt releases (from v0.2.0):

```bash
brew install drakeg/tap/frameferry          # CLI, macOS + Linux
brew install --cask drakeg/tap/frameferry   # FrameFerry.app (macOS)
# Linux: frameferry-<ver>-linux-<arch>.tar.gz or FrameFerry-<ver>-x86_64.AppImage from GitHub Releases
```

From source:

```bash
# macOS
brew install ffmpeg gphoto2 && pipx install osxphotos
cargo install --git https://github.com/drakeg/frameferry   # installs frameferry and frameferry-gui

# Debian/Ubuntu
sudo apt install ffmpeg gphoto2 libheif-examples libheif-plugin-libde265 libgtk-3-dev   # GTK only needed to build the desktop app
cargo install --git https://github.com/drakeg/frameferry

frameferry doctor   # checks ffmpeg, HEIC support, gphoto2, osxphotos and connected devices
```

## Usage

```bash
# phone, camera or memory card: connect and unlock it, then
frameferry device -o ~/Videos/trip -p editor --layout date
frameferry devices                                   # what is connected
frameferry device -o ~/Videos/trip --camera pixel --since 2026-12-01
#   --via gphoto2 (USB)  or  --via ifuse (mounts an iPhone's camera roll; Linux: apt install ifuse,
#   macOS: macFUSE + brew install gromgit/fuse/ifuse-mac). Default --via auto prefers ifuse
#   when it sees a device. Already mounted? frameferry device --mount /path/to/mount -o ...

# Apple Photos (macOS), one album, since a date
frameferry photos -o ~/Videos/trip --album "Florida 2026" --since 2026-12-01 -p prores

# A folder you already have
frameferry convert ~/Downloads/AirDrop -o ~/Videos/trip -p dnxhr --live-photos still

frameferry presets   # list presets
```

Add `--dry-run` to preview, `-j 4` for more parallel work, `--force` to redo files.

Writing a script? [docs/cli.md](docs/cli.md) says which commands, exit codes and JSON fields stay the same.

- **Trim:** `--trim IMG_0001.MOV=0:05-1:20` keeps that part; leave out either end (`0:05-`). Repeat it for more clips. With `-p original` the clip is cut without re-encoding.
- **Join:** `--join "Day 1=IMG_0001.MOV,IMG_0002.MOV"` writes one video, in that order, at up to 60 fps. Works together with `--trim`; not with `-p original`.
- **Names:** `--name "{date}_{name}"` with `{name}`, `{date}`, `{time}`, `{n}` (counter; `{n:4}` for four digits) and `{preset}`. Files converted before keep their names.
- **Progress and reports:** a progress bar shows on the terminal, including how far the current files are (`--no-progress` for one line per file). `--json report.json` writes every file's source, destination, status, checksum (with `--verify`), error/warning and time; `--json -` prints it to stdout.
- **Slo-mo (120/240 fps):** `--slomo keep` (default) keeps the high frame rate so your editor can slow it down; `--slomo slow` bakes in slow motion at 30 fps (every frame kept, audio dropped); `--slomo realtime` plays at normal speed capped at 60 fps.
- **Hardware encoding:** `--encoder auto` uses VideoToolbox, NVENC or VAAPI for the H.264 presets when it really works on your computer, and software otherwise. The default is `software` (best quality for the size).
- **Verify copies:** `--verify` applies to files that are copied unchanged (everything with `-p original`; JPEG, DNG and GIF with the other presets). A new copy that doesn't match is discarded and reported. An earlier copy that no longer matches is reported and left alone; `--force` copies it again. Converted files can't be compared this way.
- **Disk space:** before starting, FrameFerry estimates the size of the result and warns if it may not fit. The app asks before going on.
- **Metadata:** dates, GPS and camera tags are carried over by ffmpeg/sips, then copied again with [exiftool](https://exiftool.org) when it is installed (`brew install exiftool` / `sudo apt install libimage-exiftool-perl`), so locations survive HEIC→JPEG/TIFF and MOV→MP4/ProRes. Orientation is left to the converter. `--no-metadata` skips the exiftool step.

**iPhone tip:** for full-quality originals, set *Settings → Photos → Transfer to Mac or PC → Keep Originals*.

## Testing

```bash
cargo fmt --check && cargo clippy --all-targets -- -D warnings
cargo test                         # unit, ffmpeg end-to-end and keyboard/accessibility tests
cargo test --release --test cli -- --ignored   # 500-item library stress run (~1-2 min)
docker compose run --rm test       # same suite in a Linux container (covers heif-convert)
```

CI runs on Ubuntu and macOS, plus the Docker suite, CodeQL, and a Flatpak build that converts files and opens the app inside the sandbox (`packaging/flatpak/build.sh`, then `packaging/flatpak/smoke.sh`).

## Contributing

The landing page is in `site/` and is published by `.github/workflows/pages.yml` once GitHub Pages is turned on (Settings → Pages → Source: GitHub Actions).

See [CONTRIBUTING.md](CONTRIBUTING.md), [AGENTS.md](AGENTS.md), [PLAN.md](PLAN.md), [SPRINTS.md](SPRINTS.md) and [BACKLOG.md](BACKLOG.md). Licensed under [MIT](LICENSE).
