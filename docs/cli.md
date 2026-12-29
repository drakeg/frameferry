# The command line, for scripts

What scripts can rely on. Until 1.0 this can still change, with a note in [RELEASES.md](../RELEASES.md). From 1.0 on, changes that break a script need a new major version.

## What stays the same

- Commands, options, their short forms, allowed values and defaults, as listed in [`tests/cli-contract.txt`](../tests/cli-contract.txt). A test compares that list with the program.
- Exit codes.
- JSON fields and their meaning, for the same `schema` number.
- Files that were converted before are recognized by later versions.
- Originals are never changed, and files FrameFerry didn't make are never overwritten.

**Can change at any time:** the wording of messages, help texts, the progress bar and everything else meant for people. New commands, options, presets, JSON fields and warnings can appear in any version, so ignore fields you don't know. How a preset encodes can be improved within its format.

**Removing something:** it keeps working, with a warning on stderr, for at least one minor version before the major version that drops it.

## Commands

| Command | What it does |
| --- | --- |
| `convert SOURCE -o OUT` | Converts a folder |
| `device -o OUT` | Copies new items from a phone, camera or card, then converts them |
| `photos -o OUT` | Exports originals from Apple Photos, then converts them (macOS) |
| `devices` | Lists connected phones, cameras and memory cards |
| `presets` | Lists the presets |
| `doctor` | Checks the tools FrameFerry uses |

`frameferry COMMAND --help` explains every option.

`device` without `--camera` takes the first USB device, or the first memory card when no USB device is connected. `--camera` takes a part of the name, a port or a folder from `frameferry devices`. `--since` limits what is copied from the device; items copied by earlier runs into the same output folder are still converted if they haven't been.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Done. Files that were already converted count as done |
| 1 | It ran, but something is missing: a file failed or couldn't be copied, no media was found, `devices` found nothing, or `doctor` misses a required tool |
| 2 | It didn't run: wrong options, a folder or device that isn't there, or a tool that isn't installed |

Pressing Ctrl+C ends the program by signal, which shells report as 130. Finished files are kept; the next run continues with the rest.

## Output

Results go to stdout, and progress and warnings to stderr. With `--json -`, stdout holds the report and nothing else.

## JSON report (`--json PATH` or `--json -`)

Written by `convert`, `device` and `photos`, also when nothing was found (exit code 1). There is no report when the run didn't start (exit code 2).

| Field | Type | Meaning |
| --- | --- | --- |
| `schema` | number | Format version, now 1 |
| `frameferry` | string | Program version |
| `preset`, `out` | string | Preset and output folder |
| `dry_run` | boolean | Nothing was written |
| `seconds` | number | Duration of the run |
| `summary` | object | Counts: `converted`, `skipped`, `failed`, `planned`, `verified` |
| `warnings` | strings | About the whole run, including items that couldn't be copied from a device |
| `files` | objects | One for every output file |

Each entry of `files`:

| Field | Type | Meaning |
| --- | --- | --- |
| `src`, `dst` | string | Original and output file |
| `joined` | strings | The clips of a joined video, otherwise empty |
| `trim` | object or null | `start` and `end` in seconds; `end` is null when the clip runs to its end |
| `kind` | string | `video`, `image` or `copy` |
| `status` | string | `converted`, `skipped` (done before), `failed` or `planned` (dry run) |
| `error`, `warning` | string or null | For people |
| `proxy` | string or null | The edit proxy |
| `verified` | boolean | The copy was compared with its original |
| `sha256` | string or null | Their checksum (`--verify`) |
| `seconds` | number | Time spent on this file |

A dry run of `device` or `photos` only looks at the source: `files` is empty and `warnings` says what would be copied.

## Other JSON

All have `schema`.

- `frameferry devices --json`: `devices`, each with `kind` (`usb` or `folder`), `name`, `port` (USB) and `path` (folder).
- `frameferry presets --json`: `presets`, each with `name`, `summary`, and the file types it writes as `video` and `photo` (null: unchanged).
- `frameferry doctor --json`: `frameferry`, `os`, `ok`, and `checks`, each with `name`, `ok`, `required` and `hint` (null when `ok`).

## Example

```bash
if frameferry device -o ~/Videos/trip --layout date --json report.json; then
  jq -r '.files[] | select(.status == "converted") | .dst' report.json
fi
```
