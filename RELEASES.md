# Releases and versioning

Use Semantic Versioning: MAJOR for incompatible interfaces or adoption behavior; MINOR for backward-compatible new features, presets and sources; PATCH for backward-compatible fixes and documentation corrections where a release is justified.

Initial stable `v1.0.0` requires maintainer acceptance of the CLI contract ([docs/cli.md](docs/cli.md)), a recorded import from a real iPhone, validated CI, and documented presets and sources. Prior to stability use `v0.x.y` if releases are needed. No release is created simply because a PR merged; publish when a meaningful, tested change is ready for consumers.

**Release checklist:** reviewed changes, green required tests, no exposed secrets, verified README badges, updated roadmap/backlog, release notes with migration/compatibility guidance, and signed-off version/tag selection. Publish a GitHub release tied to the version tag. Reverts and security fixes may justify an expedited PATCH. Breaking behavior must state migration steps and target the next MAJOR version.

Prefer Conventional Commits to clarify changes, but manually verify impact before choosing a release version; no workflow assumes commit prefixes are sufficient evidence of compatibility.

## Release history

| Version | Date | Notes |
| --- | --- | --- |
| Unreleased (0.6.0) | 2026-12-28 | Sprint 7: imports from Android phones, cameras and memory cards; camera formats (AVCHD, MXF, MKV, WebM, RAW) with deinterlacing; `devices`, `device --camera` and `--since`; `--json` for `devices`, `presets` and `doctor`; the app works with the keyboard and screen readers; documented CLI contract ([docs/cli.md](docs/cli.md)). **Changed:** `device` over gphoto2 keeps the device's folders (`100APPLE/…`), as it already did with ifuse, so with the default `mirror` layout new files land in those folders; use `--layout flat` for one folder. Files imported before are recognized and stay where they are. Dry runs of `device` and `photos` write a JSON report when `--json` is given, and a run that finds nothing does too. |
| Unreleased (0.5.0) | 2026-12-26 | Sprint 6: import picked items from a connected iPhone in the app; trim, join and name templates (`--trim`, `--join`, `--name`; the JSON report gains `trim` and `joined`); editor guides. Fixed: the Mac app didn't find Homebrew's tools when opened from Finder. Existing manifests and settings keep working. |
| Unreleased (0.4.0) | 2026-12-25 | Sprint 5: previews and per-file progress in the app, free disk space check, `--verify` (JSON report gains `verified` and `sha256`), working Flatpak. Fixed: read-only originals failed to copy. Existing manifests and settings keep working. |
| Unreleased (0.3.0) | 2026-12-22 | Sprint 4: outputs never replace originals or unrelated files (existing names get `_1`), `--proxies`, `--encoder`, `shorts` and `compat` presets; app: Stop, remembered settings. Existing manifests keep working. |
| Unreleased (0.2.0) | 2026-12-21 | Sprint 3: release pipeline, Flatpak manifest, Photos originals import, redesigned app with a native macOS menu. |
| Unreleased (0.1.0) | 2026-12-19 | Sprint 2 batch 2: `device --via ifuse` / `--mount`, Dolby Vision detection + warning, Cinematic main-track mapping, content-first photo/video detection, sips→ffmpeg still fallback, swscale HDR tone-mapping when ffmpeg lacks zscale, Linux heif-convert metadata test, 500-item stress test. |
| Unreleased (0.1.0) | 2026-12-19 | Sprint 2 batch 1: `--slomo`, exiftool metadata copy and `--no-metadata`, progress bar, `--json` report, macOS .app bundle + icon, Linux .desktop entry. |
| Unreleased (0.1.0) | 2026-12-19 | Sprint 1 MVP (Rust): device/Photos/folder sources, four presets, HEIC conversion, Live Photos, incremental manifest. |
