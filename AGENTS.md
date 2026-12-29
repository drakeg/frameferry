# Agent operating instructions — FrameFerry

## Project specifics (take precedence over the shared rules below)

- **Product:** a macOS/Linux CLI and app that pull photos/videos from phones, cameras and memory cards (USB via gphoto2, or the card's folders), the macOS Photos app (via osxphotos) or any folder, and converts them into editor-friendly files (presets: `editor`, `prores`, `dnxhr`, `compat`, `shorts`, `original`).
- **Plan:** `PLAN.md` has the epics, stories, roadmap and definition of done.
- **Language:** Rust (stable, edition 2021). `cargo fmt`, `cargo clippy -D warnings` and `cargo test` must pass.
- **Code:** `src/` — `sources.rs` (inputs), `probe.rs` (ffprobe), `presets.rs` (codecs, framing), `encoder.rs` (hardware H.264), `device.rs` (browse and copy from a phone), `edit.rs` (trim, join, name templates), `photos.rs` (Photos export), `settings.rs` (app settings), `disk.rs` (free space), `thumbs.rs` (previews), `convert.rs` (planning, manifest, workers), `main.rs` (clap CLI), `lib.rs`; desktop app in `src/bin/gui/` (egui; `browser.rs` is the iPhone view, `trim.rs` the trim window, `macos.rs` adds native drag-and-drop for Photos file promises) behind the default `gui` feature; end-to-end tests in `tests/cli.rs`. Docker builds use `--no-default-features` (CLI only). The Flatpak is built and smoke-tested in CI (`packaging/flatpak/`); read `docs/flathub.md` before touching anything meant for Flathub (AI tools may not write its manifest or PR).
- **Never modify or delete originals.** Sources are read-only; outputs are written to a `.part` temp file and atomically renamed. The manifest (`OUT/.frameferry/manifest.json`) makes repeat runs incremental.
- **CLI contract:** `docs/cli.md` is a promise to scripts. `tests/cli-contract.txt` lists every command and option, and tests compare it; after adding one, run `UPDATE_CONTRACT=1 cargo test --bin frameferry`. Never remove or rename an option, JSON field or exit code without a major version.
- **Accessibility:** every new control needs a name and has to work from the keyboard; `src/bin/gui/access_tests.rs` checks both. Take text colors from `theme.rs`, which keeps them readable.
- **Landing page:** `site/` is plain HTML without a build step. Don't claim an install method there before it works.
- **Video rules:** always constant frame rate, even dimensions, `-map_metadata 0`; tone-map HDR to SDR unless `--keep-hdr`. Any new preset needs an integration test that checks codec + audio with ffprobe.
- **Platforms:** CI must stay green on `ubuntu-latest` and `macos-latest`. No Windows-only or GPU-only code paths without a fallback.
- **Test environment:** `docker compose run --rm test` (Linux) and `docker compose run --rm frameferry` against `./media/in`. No server, accounts or first-run admin setup apply — it is a local CLI.
- Sprints are large batches: develop a lot, test, fix, then the next batch.

## Shared Mad Mallard rules

Scope: this repository and voluntary adopters only. Preserve application architecture, credentials, deployment constraints, product-specific instructions, and any stricter security or quality rules. Project-level requirements take precedence where appropriate; escalate material conflicts for review.

1. Read README, SPRINTS, BACKLOG, CONTRIBUTING, RELEASES, SECURITY and existing workflow definitions before editing.
2. Associate ordinary changes with a planned sprint issue or prioritized backlog item. Break/fix changes may be expedited, then documented.
3. Use feature branches and pull requests; document changes, tests, risk and rollback. Formal review approval is optional by default; owners may merge directly when GitHub permits it. Never silently merge or deploy to another project.
4. Keep the standard README badges directly beneath the first project H1. Inspect configuration, lockfiles, workflows, releases, licenses and infrastructure **before claiming** a technology or status.
5. Use official dynamic GitHub Actions badges, Shields.io dynamic release/license/issues/PR badges. Never hardcode passing results or invent licenses or supported versions.
6. Run `python3 scripts/badges.py --mode dry-run` then `--mode write`, review the diff and run `--mode check`. Do not duplicate markers or replace application-specific sections.
7. Update standards and badges in the same feature PR when supported technologies/workflows change. Include regression tests for generator behavior.
8. Request minimal `contents: read` permissions for validation. Write automations require explicit opting in and narrow `contents: write` / `pull-requests: write` permissions.
9. Never expose secrets in command output, logs or PR comments. Run local tests and report failures accurately.
10. Keep changelog/release documentation aligned with SemVer; no release without user-visible change and validated tag.

## Development continuity and commercialization

**Commercialization is an ultimate goal, never a development gate.** The owner explicitly permits build-first, exploratory, personal-use, community, open-source, and "if you build it, they will come" development. Do not require customer interviews, outreach, pricing evidence, revenue, product-market fit, or sales validation before continuing approved implementation.

- Follow **Build → Deploy → Test → Fix → Redeploy → Continue** when a deployment/test environment is available. Do not claim unrun tests or deployments.
- Read the current Sprint and prioritized backlog; implement the next ready task, satisfy acceptance criteria, test, fix defects, update docs, and proceed to the next ready Sprint or backlog item **within the current authorized execution session**. A completed PR, Sprint, milestone, or release is not a stopping condition.
- Treat customer discovery, pricing, sales, and outreach as **parallel, optional workstreams**, not prerequisites. Record opportunities honestly; never fabricate demand, customers, feedback, or revenue.
- If external outreach or another action needs permission, pause **only that action** and continue unrelated authorized work. If a task is blocked, select another ready task rather than declaring the whole project blocked.
- Make ordinary technical decisions autonomously; ask only for consequential authorization, genuinely missing essential information, or unavoidable dependencies. Maintain CI, security and existing branch protections; formal GitHub PR review approval remains optional by default.
- Development runs during authorized sessions only. Do not promise unattended/background work or imply activity continues after the session ends.

## First-deployment account setup

Every application with authentication must provide a documented, usable first-run administrator setup workflow. On a fresh installation, guide the operator to create their own initial administrator account before normal login. Automatically show the browser owner-creation form before normal login on an uninitialized installation. Never require an application-generated or operator-entered setup token, preconfigured administrator credentials, or a terminal command for first-run account creation. Use a trusted installation context (local/private access or existing hosting access controls) until the owner claims the installation. Use database-backed authentication and framework password hashing and validation. Close bootstrap registration atomically after successful setup, including concurrent requests; never promote subsequent registrants automatically. Preserve existing accounts and data on upgrades and restarts. Do not ship default credentials or log passwords. Document administrator recovery and test fresh installation, successful setup, repeat/concurrent attempts, existing installations, and normal login. Include these acceptance criteria in the MVP deployment checklist.

## Mandatory pre-merge code review

Run OpenCodeReview delegation against the final PR diff after tests; inspect actual changes, callers and applicable rules. Fix verified security/correctness defects and rerun tests and review. Style findings are non-blocking. Record reviewed SHA, findings, disposition and limitations in the PR. If OCR is unavailable, document an equivalent manual/agent review; never claim an unperformed review. Preserve required CI and branch protections. See the [central review policy](https://github.com/drakeg/madmallard-repository-standards/blob/main/CODE_REVIEW.md).

## Mandatory Django admin theme

Django applications using Django admin must follow the [central administration appearance standard](https://github.com/drakeg/madmallard-repository-standards/blob/main/DEPLOYMENT_PORTABILITY.md#mandatory-django-administration-appearance) from Sprint 0. Share the product's visual identity and customer branding across login and admin screens while preserving native permissions, security and accessibility. Include automated, desktop/mobile visual and deployed static-asset verification in acceptance criteria.
