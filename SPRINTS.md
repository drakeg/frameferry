# Product vision and sprint plan

**Vision:** The fastest free way for creators on macOS and Linux to get iPhone/iPad/Photos media into any video editor without codec, frame-rate or HDR problems.

Sprints are large batches: build a lot, test, fix, then the next batch. Each sprint records goal, deliverables, acceptance and outcome.

## Sprint 1 — Working CLI MVP (2026-12-19)

**Goal:** End-to-end import and conversion from all three sources with editor presets.

- [x] Rust single-binary CLI (clap), shelling out to ffmpeg/ffprobe, gphoto2, osxphotos, sips/heif-convert
- [x] Repository, standards docs, MIT license, CI (Ubuntu + macOS), CodeQL, Renovate, Docker Compose test environment
- [x] Sources: folder scan, iPhone/iPad via gphoto2 (incremental `--skip-existing`), macOS Photos via osxphotos (albums, date, iCloud download)
- [x] Presets: `editor`, `prores`, `dnxhr`, `original`
- [x] Video: CFR, standard-rate snapping, HDR tone-mapping / `--keep-hdr`, even dimensions, metadata copy, atomic writes
- [x] Stills: HEIC → JPEG/TIFF/PNG (sips on macOS, heif-convert/ffmpeg on Linux); DNG/GIF passed through
- [x] Live Photo handling, mirror/flat/date layouts, manifest-based incremental runs, parallel jobs, dry run, `doctor`
- [x] 11 unit + end-to-end tests passing locally (Rust 1.97, ffmpeg 7); fmt + clippy clean
- [x] Green CI on GitHub for the Rust build (Ubuntu + macOS, Docker, CodeQL)

**Acceptance:** each video preset produces the expected codec/audio verified by ffprobe; HEIC converts upright; a second run converts nothing.

## Sprint 1b — Desktop app (2026-12-19)

**Goal:** Let users drop items from Photos/Finder or pick them in a dialog, with automatic photo/video handling.

- [x] `frameferry-gui` (egui): drop zone, multi-select file picker, per-item photo/video detection and target format, preset/output/date-folder/HDR options, progress, open output
- [x] macOS: accepts Photos file promises and file URLs on the window's content view
- [x] Content sniffing (HEIC/MOV/MP4/JPEG/PNG/TIFF/WebP/AVI) for files without a useful extension
- [x] Builds and clippy-clean on macOS 27 (arm64) and Linux; app launches on macOS
- [ ] Manual check: drag several items from Photos and from Finder on macOS; drag from Nautilus/Dolphin on Linux

**Acceptance:** dropping a mixed selection from Photos produces JPEGs for photos and MP4s for videos with the `editor` preset.

## Sprint 2 — Real-device hardening + polish (in progress, 2026-12-19)

**Goal:** Validate on a physical iPhone/iPad (macOS and Linux), cover Dolby Vision, slo-mo and Cinematic clips, and add a progress bar and JSON report.

Batch 1 (PR `feat/sprint-2`, stacked on the desktop-app PR):

- [x] Slo-mo: `--slomo keep|slow|realtime` (CLI + app); keep 120/240 fps by default, bake in 30 fps slow motion, or cap at 60 fps
- [x] Metadata: `use_metadata_tags` on every video preset plus an exiftool copy (EXIF/GPS/XMP/QuickTime keys) on converted stills and video; `--no-metadata`; `doctor` reports exiftool
- [x] Terminal progress bar (`--no-progress` fallback) and `--json PATH|-` per-file report with timings, errors and warnings
- [x] macOS `FrameFerry.app` bundle + icon (`packaging/macos/build-app.sh`, ad-hoc signed), Linux `.desktop` entry + user install script; app opens files passed on the command line
- [x] Tests: slo-mo rates/audio, JSON report (incl. a failing file and a skipped re-run), GPS/Make/date surviving JPEG→TIFF and MOV→ProRes; CI validates the .desktop file and builds the .app
- [ ] Real-device runs on iPhone + iPad (macOS and Linux)

Batch 2 (PR `feat/sprint-2-batch-2`):

- [x] `ifuse` source: `device --via auto|gphoto2|ifuse` and `--mount PATH`; incremental DCIM copy that keeps `100APPLE/...` folders and never writes to the device; `doctor` reports ifuse/libimobiledevice
- [x] Dolby Vision: detected from the `dvh1`/`dvhe` tag or DOVI record (profile reported); per-file warning that only the base layer survives re-encoding; `original` keeps it untouched
- [x] Cinematic: the main (largest) picture track is mapped, not the disparity track; synthetic ffprobe fixtures for both clip types (`tests/fixtures/`)
- [x] Linux heif-convert path: end-to-end test that GPS/Make/Model/date survive HEIC→JPEG via heif-convert + exiftool (runs on Ubuntu CI and in Docker; skipped on macOS where sips is used)
- [x] 500-item library stress test (JPEG/PNG/TIFF/MOV incl. Live Photo pairs): 0 failures, fully incremental re-run; runs in CI
- [x] Fixes found by the new tests: sips cannot decode some TIFFs (YCbCr/PackBits) → ffmpeg fallback; ffmpeg builds without `zscale` (Homebrew ffmpeg 8+) failed every HDR clip → swscale tone-mapping fallback; test HDR clips were silently SDR on ffmpeg 9 → fixed and asserted; photo/video now decided by contents first (a drag-and-dropped video was queued as a photo)

**Acceptance:** documented real-device runs on both OSes; slo-mo keeps its high frame rate; no failed files on a 500-item library (synthetic library: met).

## Sprint 3 — Distribution + GUI

**Goal:** Homebrew tap (and cask for `FrameFerry.app`), notarization, prebuilt release binaries (macOS universal, Linux x86_64/arm64), crates.io, AppImage/Flatpak, and a simple drag-and-drop GUI (or Claude artifact front-end) on top of the CLI.

**Acceptance:** one-command install on both OSes; GUI converts a folder with any preset.
