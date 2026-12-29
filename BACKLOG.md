# Prioritized backlog

Story IDs (E1.1 …) refer to [PLAN.md](PLAN.md).

| Priority | Item | Target | Status |
| --- | --- | --- | --- |
| P0 | Folder / device / Photos sources | Sprint 1 | Implemented |
| P0 | editor / prores / dnxhr / original presets with CFR + HDR handling | Sprint 1 | Implemented |
| P0 | HEIC conversion (sips / heif-convert / ffmpeg) | Sprint 1 | Implemented |
| P1 | Verify EXIF/orientation/ICC survive every still path; exiftool copy fallback | Sprint 2 | Implemented; macOS sips path and Linux heif-convert path covered by tests |
| P0 | Incremental manifest, atomic writes, tests, CI, Docker | Sprint 1 | Implemented, CI green |
| P0 | Desktop app: drag-and-drop (incl. Photos) + file picker + auto photo/video | Sprint 1b | Implemented, manual drag test pending |
| P2 | macOS .app bundle + icon, Linux .desktop file | Sprint 2 | Implemented (notarization in Sprint 3) |
| P1 | Real-device test on iPhone + iPad (macOS and Linux) | Sprint 2 | Planned |
| P1 | Slo-mo (120/240 fps) keep-rate option and Cinematic/Dolby Vision fixtures | Sprint 2 | Implemented (slo-mo option, DV detection + warning, Cinematic main-track mapping, synthetic fixtures); real-device captures pending |
| P1 | Progress bar, `--json` report, per-file log | Sprint 2 | Implemented (JSON report is the per-file log) |
| P1 | Copy GPS/creation date into video metadata reliably (exiftool fallback) | Sprint 2 | Implemented (use_metadata_tags + exiftool) |
| P1 | `ifuse` mount source as an alternative to gphoto2 | Sprint 2 | Implemented (`--via ifuse`, `--mount`); needs a real-device run |
| P1 | 500-item library run with no failures | Sprint 2 | Implemented (synthetic stress test in CI) |
| P0 | Never overwrite originals or unrelated files (E3.1) | Sprint 4 | Implemented |
| P2 | Proxy generation (E2.5) | Sprint 4 | Implemented |
| P2 | Hardware H.264 encoders: VideoToolbox, VAAPI, NVENC (E2.6) | Sprint 4 | Implemented; real-hardware runs pending |
| P2 | Hardware HEVC output | Future | Backlog |
| P2 | Homebrew tap, release binaries via GitHub Actions, crates.io, AppImage/Flatpak | Sprint 3 | Implemented; Flatpak built and smoke-tested in CI (Sprint 5); needs secrets + tap repo |
| P2 | GUI front-end | Sprint 3 | Done (desktop app, Sprint 1–2) |
| P2 | 4K60 cap and vertical Shorts presets (E2.3, E2.4) | Sprint 4 | Implemented |
| P1 | Stop button and remembered settings (E3.2, E4.2) | Sprint 4 | Implemented |
| P1 | Thumbnails and per-file progress (E4.3) | Sprint 5 | Implemented |
| P1 | Free disk space check (E3.3) | Sprint 5 | Implemented |
| P2 | `--verify` for copies (E3.4) | Sprint 5 | Implemented |
| P2 | Submit the Flatpak to Flathub (E5.4) | Sprint 6 | App side ready; submission is the owner's ([docs/flathub.md](docs/flathub.md)) |
| P2 | Device browser, trimming, joining, name templates (E1.3, E2.7) | Sprint 6 | Implemented; real iPhone run pending |
| P2 | Editor guides (E6.2) | Sprint 6 | Implemented |
| P2 | Landing page (E6.1) | Sprint 7 | Implemented (`site/`); GitHub Pages has to be turned on |
| P2 | Demo video (E6.1) | Sprint 8 | Backlog; needs a screen recording |
| P2 | Keyboard and screen-reader access (E4.4) | Sprint 7 | Implemented; VoiceOver/Orca listening test pending |
| P2 | Android, cameras and memory cards (E1.4) | Sprint 7 | Implemented; real-device runs pending |
| P1 | Stable CLI contract | Sprint 7 | Implemented ([docs/cli.md](docs/cli.md)), enforced by tests |
| P3 | Limit a device import from the CLI | Sprint 7 | Implemented (`device --since`, `--camera`); new items only is the default |
| P3 | Join the 4 GB parts cameras split long recordings into | Future | Backlog |

Prioritization: P0 blocks a usable MVP; P1 improves reliability; P2 optional enhancements. A backlog entry is not evidence that the work is done.
