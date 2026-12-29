# FrameFerry project plan

The product plan: goals, epics, stories and the sprint roadmap. [SPRINTS.md](SPRINTS.md) records what each sprint delivered and [BACKLOG.md](BACKLOG.md) holds the prioritized item list.

## Goal and users

**Goal:** the fastest free way to get iPhone, iPad and Apple Photos media into any video editor on macOS and Linux, without codec, frame-rate or HDR problems.

| User | Needs |
| --- | --- |
| Creator on a Mac | Drag from Photos, get files the editor opens, no terminal |
| Linux editor (Resolve, Kdenlive) | iPhone footage without a Mac, in a codec Resolve accepts |
| Shorts/Reels creator | Vertical clips ready to post |
| Archivist / power user | Scriptable, incremental, originals never touched |

**1.0 is reached when** a new user can install with one command on either OS, import from a real iPhone, and get files that open correctly in the main editors, with no known way to lose an original.

## Working agreement

- **Cadence:** sprints are large batches with a goal, not a fixed calendar. Build a lot, test, fix, repeat.
- **Board:** Backlog → Ready → In progress → In review (PR) → Done. BACKLOG.md is the board.
- **Sizes:** S (under half a day), M (about a day), L (several days, split if possible).
- **Definition of ready:** user and outcome are clear, acceptance is testable, needed hardware or accounts are named.
- **Definition of done:** fmt, clippy and tests pass; CI green on Ubuntu, macOS and Docker; new presets have an ffprobe test; originals proven untouched; docs updated; PR reviewed and merged. Work needing hardware is not Done until someone ran it there.
- **Review and retro:** each sprint in SPRINTS.md ends with its outcome, what was not tested, and what changes next.

## Epics and stories

| ID | Story | Acceptance | Size | Sprint | Status |
| --- | --- | --- | --- | --- | --- |
| **E1** | **Import** | | | | |
| E1.1 | Import from a folder, a USB device or Photos | All three sources convert, re-runs are incremental | L | 1–2 | Done (device: not yet run on hardware) |
| E1.2 | Drag from Photos and get originals | A dragged video arrives as a video | M | 3 | Built; drag needs a manual check |
| E1.3 | Browse a connected iPhone in the app and pick items | Thumbnails by date, "new only" filter, import selected | L | 6 | Built and tested with gphoto2; real iPhone run pending |
| E1.4 | Import from Android/cameras over USB or SD card | DCIM of a non-Apple device converts | M | 7 | Built and tested with card folders and gphoto2; real devices pending |
| **E2** | **Conversion** | | | | |
| E2.1 | Presets for the main editors | Codec, audio, CFR and SDR verified by ffprobe | L | 1 | Done |
| E2.2 | Slo-mo, Dolby Vision and Cinematic clips behave | Fixture tests; warnings where data is dropped | M | 2 | Done (real captures pending) |
| E2.3 | Vertical clips for Shorts/Reels/TikTok | 1080x1920 with the whole picture visible | M | 4 | Done |
| E2.4 | Lighter files for older computers | Capped at 4K/60 | S | 4 | Done |
| E2.5 | Edit proxies | Same frame count as the full-size file; can be added later | M | 4 | Done |
| E2.6 | Hardware encoding with a safe fallback | Unavailable or failing hardware still gives a good file | M | 4 | Built; needs runs on real GPUs/Macs |
| E2.7 | Trim, join and rename on import | In/out points per clip; name templates | L | 6 | Done |
| **E3** | **Safety** | | | | |
| E3.1 | Never overwrite an original or an unrelated file | Converting into the source folder leaves every original identical | M | 4 | Done |
| E3.2 | Stop a run cleanly | Stop ends within a second and leaves no partial files | S | 4 | Done |
| E3.3 | Check free disk space first | A run that can't fit warns before it starts | S | 5 | Done |
| E3.4 | Verify copies | `--verify` compares checksums for `original` copies | S | 5 | Done |
| **E4** | **Desktop app** | | | | |
| E4.1 | Drag, pick, convert | Mixed selection gives JPEGs and MP4s | L | 1b–3 | Done |
| E4.2 | Settings are remembered | Options survive a restart | S | 4 | Done |
| E4.3 | Thumbnails and per-file progress | Rows show a preview and a percentage | M | 5 | Done |
| E4.4 | Keyboard and screen-reader access | Every action reachable without a mouse | M | 7 | Done; a listen with VoiceOver and Orca pending |
| **E5** | **Distribution** | | | | |
| E5.1 | Release pipeline | A tag builds all packages with checksums | L | 3 | Built; never run |
| E5.2 | One-command install | `brew install` works on a clean machine | M | 5 | Blocked: tap repo and token |
| E5.3 | Notarized Mac app | Opens without a Gatekeeper warning | M | 5 | Blocked: Apple Developer ID |
| E5.4 | Flatpak on Flathub | Builds on Linux, then submitted | M | 5–6 | App side ready; the submission must be written by a person ([docs/flathub.md](docs/flathub.md)) |
| **E6** | **Audience** (runs alongside, never blocks) | | | | |
| E6.1 | Landing page and demo video | Install steps and a before/after clip | M | 7 | Page done (`site/`, before/after picture); publishing and demo video pending |
| E6.2 | Editor guides | One page per editor: preset and import steps | S | 6 | Done ([docs/guides](docs/guides/README.md)) |

## Roadmap

| Sprint | Goal | Version | Exit criteria |
| --- | --- | --- | --- |
| 1–2 | Working CLI and app, hard iPhone formats | – | Done, except real-device runs |
| 3 | Distribution and app redesign | 0.2.0 | Code merged; first tag waits on accounts |
| **4** | **Safe and fast: no overwrites, proxies, hardware encoding, Shorts** | 0.3.0 | Tests for each story; CI green |
| 5 | First public release: thumbnails, disk check, verify, packages proven | 0.4.0 | Clean-machine install on macOS and Linux; device runs recorded |
| 6 | Pick, trim and name: device browser, trimming, templates, guides | 0.5.0 | Import chosen clips from a phone without the terminal |
| 7 | 1.0 readiness: accessibility, other cameras, stable CLI contract | 0.6.0 | Tests for each story; CI green |
| 8 | 1.0: accounts, first tag, real-device results, demo video | 1.0.0 | RELEASES.md 1.0 conditions met |

## Risks

| Risk | Effect | Response |
| --- | --- | --- |
| No real-device run yet | iPhone import could fail for the first users | `scripts/device-smoke.sh`; required before the first public release |
| Photos AppleScript changes between macOS versions | App import breaks | Errors shown in the app; the file picker and `osxphotos` still work |
| ffmpeg builds differ | Missing filters or encoders | Detect at run time, fall back, test on Ubuntu, Homebrew and Docker |
| Hardware encoder quality varies | Softer or larger files | Software stays the default |
| Notarization needs a paid Apple account | Gatekeeper warning on first open | Homebrew CLI and documented right-click → Open until then |

## Needs the owner

1. Drag a photo and a video from Photos onto the app and check both arrive correctly.
2. Run `scripts/device-smoke.sh` with an iPhone and an iPad plugged in.
3. Create `drakeg/homebrew-tap` and add the release secrets listed in SPRINTS.md (Sprint 3, batch 1).
4. Approve the first release tag.
5. Turn on GitHub Pages (Settings → Pages → Source: GitHub Actions) to publish the landing page.
6. Import once from an Android phone, a camera and an SD card, and listen to the app with VoiceOver.
7. Accept the CLI contract ([docs/cli.md](docs/cli.md)) for 1.0.
8. Submit to Flathub: its rules don't allow AI tools to write the manifest or the PR ([docs/flathub.md](docs/flathub.md)).
