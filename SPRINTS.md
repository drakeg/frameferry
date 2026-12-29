# Product vision and sprint plan

Epics, stories, roadmap and definition of done are in [PLAN.md](PLAN.md).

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
- [ ] Real-device runs on iPhone + iPad (macOS and Linux) — run `scripts/device-smoke.sh` with the device plugged in; reports land in `device-runs/`

Batch 2 (PR `feat/sprint-2-batch-2`):

- [x] `ifuse` source: `device --via auto|gphoto2|ifuse` and `--mount PATH`; incremental DCIM copy that keeps `100APPLE/...` folders and never writes to the device; `doctor` reports ifuse/libimobiledevice
- [x] Dolby Vision: detected from the `dvh1`/`dvhe` tag or DOVI record (profile reported); per-file warning that only the base layer survives re-encoding; `original` keeps it untouched
- [x] Cinematic: the main (largest) picture track is mapped, not the disparity track; synthetic ffprobe fixtures for both clip types (`tests/fixtures/`)
- [x] Linux heif-convert path: end-to-end test that GPS/Make/Model/date survive HEIC→JPEG via heif-convert + exiftool (runs on Ubuntu CI and in Docker; skipped on macOS where sips is used)
- [x] 500-item library stress test (JPEG/PNG/TIFF/MOV incl. Live Photo pairs): 0 failures, fully incremental re-run; runs in CI
- [x] Fixes found by the new tests: sips cannot decode some TIFFs (YCbCr/PackBits) → ffmpeg fallback; ffmpeg builds without `zscale` (Homebrew ffmpeg 8+) failed every HDR clip → swscale tone-mapping fallback; test HDR clips were silently SDR on ffmpeg 9 → fixed and asserted; photo/video now decided by contents first (a drag-and-dropped video was queued as a photo)
- [x] Drag from Photos: file promises are taken before file URLs and Photos-library paths are ignored — Photos also offers a URL to a JPEG preview, which is why dropped videos kept coming out as JPEGs
- [x] CI: libheif x265/libde265 plugins on Ubuntu + Docker (heif-enc/heif-convert had no HEVC codec)

**Acceptance:** documented real-device runs on both OSes; slo-mo keeps its high frame rate; no failed files on a 500-item library (synthetic library: met).

## Sprint 3 — Distribution + GUI

**Goal:** Homebrew tap (and cask for `FrameFerry.app`), notarization, prebuilt release binaries (macOS universal, Linux x86_64/arm64), crates.io, AppImage/Flatpak, and a simple drag-and-drop GUI (or Claude artifact front-end) on top of the CLI.

**Acceptance:** one-command install on both OSes; GUI converts a folder with any preset.

Batch 1 (PR `feat/sprint-3`, stacked on `feat/sprint-2-batch-2`):

- [x] `release.yml` on `v*` tags: Linux x86_64 + aarch64 tarballs (CLI + app + .desktop), x86_64 AppImage, macOS universal (lipo) CLI tarball + `FrameFerry.app` zip, SHA256SUMS, GitHub release
- [x] Notarization: `build-app.sh` takes `BIN_DIR` and `SIGN_ID` (hardened runtime, timestamp); `notarize.sh` submits with notarytool, staples and verifies; skipped with a warning when the Developer ID secrets are missing
- [x] Homebrew: `packaging/homebrew/render.sh` writes `Formula/frameferry.rb` (CLI, macOS + Linux) and `Casks/frameferry.rb` (app + CLI shim); the release pushes them to `drakeg/homebrew-tap` when `HOMEBREW_TAP_TOKEN` is set
- [x] crates.io publish when `CARGO_REGISTRY_TOKEN` is set
- [x] CI: shellcheck on all scripts; formula/cask render + Ruby syntax check
- [ ] Create `drakeg/homebrew-tap` and add secrets: `MACOS_CERT_P12`, `MACOS_CERT_PASSWORD`, `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD`, `HOMEBREW_TAP_TOKEN`, `CARGO_REGISTRY_TOKEN`
- [ ] Tag `v0.2.0` and verify `brew install drakeg/tap/frameferry` and `brew install --cask drakeg/tap/frameferry`
- [x] Flatpak manifest (`packaging/flatpak/`, batch 2)

Batch 2 (PR `feat/sprint-3-batch-2`):

- [x] Flatpak: `io.github.drakeg.FrameFerry.yml` (freedesktop 24.08 + rust-stable, ffmpeg-full extension, libheif/libde265, exiftool, libgphoto2 + gphoto2, USB access), AppStream metainfo, `build.sh` (generates `cargo-sources.json`, builds and installs)
- [x] GUI: items dragged from Photos (or paths inside a `.photoslibrary`) are swapped for their originals via Photos AppleScript export (`src/photos.rs`), so videos stay videos; new **Add selected from Photos** button imports the current Photos selection; `NSAppleEventsUsageDescription` added
- [x] GUI redesign: theme (accent, rounded cards, follows light/dark), header toolbar with logo, settings sidebar, card rows with kind/status pills, empty-state drop zone, primary Convert button with count, About window
- [x] Native macOS menu bar (App/File/View/Window/Help, ⌘O, ⇧⌘I, ⌘↩, ⌘⌫, ⌥⌘O, ⇧⌘O, ⌘?); in-window menu + Ctrl shortcuts on Linux
- [x] Version 0.2.0; local `FrameFerry.app` (ad-hoc signed) built for testing
- [ ] Verify the Flatpak build on a Linux box
- [ ] Real-device results from `scripts/device-smoke.sh` (iPhone + iPad, macOS + Linux) — record below
- [ ] Release test tag — blocked on `drakeg/homebrew-tap` + secrets (see batch 1)

> The GUI and Photos items above were pushed after PR #13 had merged and landed in PR #14.

### GUI test pass (2026-12-21, macOS, Photos library)

- [x] Menu bar present: FrameFerry / File / View / Window / Help
- [x] Add Selected from Photos (menu + toolbar button): video IMG_2168.MOV → VIDEO, photo HPIM1095_1.JPG → PHOTO
- [x] Convert (⌘↩): H.264/AAC 1080×1920 30 fps CFR MP4 + JPEG copy; both rows "Done · Show"; status "Finished 2 of 2"
- [x] Remove row (×), Clear List, Clear disabled when empty
- Fixed during the pass: icons rendered as empty boxes (emoji not in the font: now drawn/plain text); Photos selection export failed ("Can't get media item … of album": ids now parsed from the selection and exported by id); re-importing the same item added a duplicate (now deduped by name + size); stale status after Clear
- Not covered: drag-and-drop from Photos (can't drag between apps from the background), About/Help/Window menu items, Choose Output Folder dialog

### Device smoke results

| Date | Host | Device | Result | Notes |
|------|------|--------|--------|-------|
| _pending_ | | | | |

## Sprint 4 — Safe and fast (2026-12-22)

**Goal:** No way to lose an original, faster conversions, and output for Shorts and slower computers.

- [x] Outputs never replace a source or a file FrameFerry didn't make: they get a `_1` name (before this, converting `clip.mp4` into its own folder overwrote the original)
- [x] Converting into or below the source folder no longer re-converts earlier results
- [x] `--proxies` / **Make edit proxies**: 960 px H.264 in `Proxy/`; can be added to an earlier run without redoing it
- [x] `--encoder software|auto|videotoolbox|nvenc|vaapi` / **Hardware encoding**: tested with a real encode first, falls back to software per file; `doctor` shows what was found
- [x] New presets: `shorts` (1080x1920, blurred background) and `compat` (max 4K, 60 fps)
- [x] App: Stop button, remembered settings, drops accepted during a run, duplicates compared by contents, old Photos exports cleaned from the temp folder after a day
- [x] Full project plan (PLAN.md)
- [ ] Hardware encoding on a real Mac, NVIDIA and Intel/AMD machine
- [ ] Manual app check on macOS: Stop, settings after restart, drag from Photos

**Acceptance:** originals byte-identical after converting into their own folder; proxy frame count equals the full-size file; every `--encoder` value gives a valid file on a machine without that hardware.

## Sprint 5 — First public release (2026-12-25)

**Goal:** Someone else can install FrameFerry and import from their phone.

- [x] App: preview on every row (HEIC, RAW, HDR video), loaded in the background for rows on screen; percentage per file, also for proxies, large copies and verification
- [x] CLI: the progress bar counts how far the running files are
- [x] Free disk space check: estimates from clip length, size, preset and proxies; the CLI warns (also in the JSON report), the app asks first; `device` imports over ifuse check too
- [x] `--verify` / **Verify copies**: SHA-256 of original and copy, for new and earlier copies; checksums in the JSON report
- [x] Flatpak: moved to the 25.08 runtime, added the missing Perl and popt and an ffmpeg that can tone-map HDR (the runtime's can't), pinned the generator; CI builds it, converts H.264, HDR and HEIC files inside the sandbox, opens the app and keeps the bundle as an artifact
- [x] Fixed: read-only originals failed to copy ("Permission denied" when setting the date); status pills no longer stretch with the row
- [ ] Device smoke runs recorded (owner)
- [ ] Homebrew tap, secrets and first tag (owner)

**Acceptance:** clean-machine install on both OSes; at least one recorded iPhone run per OS.

**Not tested:** the Flatpak with a real iPhone (USB) or on a desktop session; the disk space check does not cover the import step of gphoto2 (only ifuse).

## Sprint 6 — Pick, trim and name (2026-12-26)

**Goal:** Import chosen clips from a phone without the terminal.

- [x] App: **Import from iPhone…** shows previews by day, with photo/video and "New only" filters, day and range selection (Shift-click), sizes, progress and Stop; copies only what was picked, through gphoto2 or ifuse; **Open folder…** does the same for a card or a mounted phone
- [x] Imported items are remembered once they are converted; copies made for an import are removed after a day, the phone is only read
- [x] Trim: in and out point with pictures in the app, `--trim FILE=START-END` in the CLI; `original` cuts without re-encoding
- [x] Join: **More → Join with the video above**, `--join NAME=FILE,FILE`; different sizes, rates, rotations, HDR and missing sound are evened out
- [x] Name templates in the app and with `--name`: `{name}`, `{date}`, `{time}`, `{n}`, `{preset}`; numbers continue on later runs
- [x] Guides for eight editors (`docs/guides/`)
- [x] Flathub: store listing with screenshots, release notes and colors; [docs/flathub.md](docs/flathub.md) with what is left
- [x] Fixed: the Mac app opened from Finder didn't look in Homebrew's folder for ffmpeg and the other tools; the default output folder ignored the desktop's own name for Videos
- [ ] Browse and import from a real iPhone on macOS and Linux (owner)
- [ ] Flathub submission (owner; AI tools may not write it)

**Acceptance:** chosen clips go from the phone to finished files inside the app: met with a simulated phone (the real gphoto2 on a folder).

**Not tested:** a physical iPhone; the new windows on macOS (built in CI only); the guides' steps inside each editor. E6.1 (landing page, demo video) moved to Sprint 7.

## Sprint 7 — 1.0 readiness (2026-12-28)

**Goal:** Usable without a mouse, with any phone or camera, and safe to script.

- [x] Keyboard: every control is reached with Tab and shows a clear focus ring; arrow keys, Home/End, Page Up/Down and range selection in the device view; focus stays put after removing or moving a row; Stop, Clear and the output folder have shortcuts; **Help → Keyboard Shortcuts**
- [x] Screen readers: AccessKit is on; every control has a name, titles are headings, status messages are announced, and errors are text instead of a tooltip
- [x] Text and status colors meet WCAG AA contrast in light and dark mode (tested)
- [x] Android phones and cameras over USB; memory cards are found by themselves, in the app (**Switch to**) and with `frameferry devices`
- [x] Card layouts of Sony, Canon and Panasonic (AVCHD, XAVC, MXF) without their thumbnails and low-resolution copies; Android's app data and preview caches are left out
- [x] AVCHD, MXF, MKV, WebM and RAW; deinterlacing; square pixels; exact trims in camcorder files
- [x] CLI contract: [docs/cli.md](docs/cli.md), `schema` in all JSON, `--json` for `devices`, `presets` and `doctor`, reports also when nothing was found; tests fail when a command, option, field or exit code changes
- [x] Landing page (`site/`) with a before/after comparison made by FrameFerry, and a workflow that publishes it
- [x] Fixed: `device` over gphoto2 put all folders of a phone into one, so a second `IMG_0001` was silently skipped; Cmd+Delete cleared the list while typing a file name
- [ ] Turn on GitHub Pages (owner)
- [ ] Real Android phone, camera and SD card; VoiceOver and Orca (owner)

**Acceptance:** the app is driven by keyboard in tests, from choosing options to importing 60 items; a card with RAW, MKV and interlaced AVCHD converts and a second run finds nothing to do.

**Not tested:** physical devices; listening with a real screen reader; the new windows on a Mac's screen (the same tests run there, without looking at them).

## Sprint 8 — 1.0 (next)

**Goal:** First public release: accounts and secrets, first tag, real-device results, demo video. Mostly waits on the owner's list in [PLAN.md](PLAN.md).
