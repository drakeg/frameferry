# Prioritized backlog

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
| P2 | Proxy generation (low-res edit proxies alongside masters) | Future | Backlog |
| P2 | Hardware encoders (VideoToolbox, VAAPI/NVENC) for faster H.264/HEVC | Future | Backlog |
| P2 | Homebrew tap, release binaries via GitHub Actions, crates.io, AppImage/Flatpak | Sprint 3 | Implemented except Flatpak; needs secrets + tap repo |
| P2 | GUI front-end | Sprint 3 | Done (desktop app, Sprint 1–2) |
| P2 | Editor-specific presets (e.g. Filmora/CapCut 4K60 caps, vertical Shorts) | Future | Backlog |

Prioritization: P0 blocks a usable MVP; P1 improves reliability; P2 optional enhancements. A backlog entry is not evidence that the work is done.
