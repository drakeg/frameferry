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
- [ ] Green CI on GitHub for the Rust build (Ubuntu + macOS, Docker, CodeQL)

**Acceptance:** each video preset produces the expected codec/audio verified by ffprobe; HEIC converts upright; a second run converts nothing.

## Sprint 2 — Real-device hardening + polish

**Goal:** Validate on a physical iPhone/iPad (macOS and Linux), cover Dolby Vision, slo-mo and Cinematic clips, and add a progress bar and JSON report.

**Acceptance:** documented real-device runs on both OSes; slo-mo keeps its high frame rate; no failed files on a 500-item library.

## Sprint 3 — Distribution + GUI

**Goal:** Homebrew tap, prebuilt release binaries (macOS universal, Linux x86_64/arm64), crates.io, AppImage/Flatpak, and a simple drag-and-drop GUI (or Claude artifact front-end) on top of the CLI.

**Acceptance:** one-command install on both OSes; GUI converts a folder with any preset.
