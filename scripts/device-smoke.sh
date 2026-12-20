#!/usr/bin/env bash
# Real-device smoke run (Sprint 2 acceptance). Plug in and unlock an iPhone or iPad, tap "Trust",
# then run on macOS or Linux:
#   scripts/device-smoke.sh            # tries gphoto2 and ifuse, whichever is installed
# Writes reports to device-runs/<date>-<os>-<via>/ (report.json + summary.txt) for SPRINTS.md.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
BIN="${BIN:-target/release/frameferry}"
[ -x "$BIN" ] || cargo build --release --bin frameferry
OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
STAMP="$(date +%Y%m%d-%H%M)"
"$BIN" doctor || true
status=0
for via in gphoto2 ifuse; do
  command -v "$via" >/dev/null || { echo "skip $via: not installed"; continue; }
  DIR="device-runs/$STAMP-$OS-$via"; mkdir -p "$DIR"
  echo "== $via -> $DIR"
  start=$(date +%s)
  "$BIN" device --via "$via" -o "$DIR/out" --json "$DIR/report.json" --no-progress \
    2>&1 | tee "$DIR/log.txt"
  rc=${PIPESTATUS[0]}
  # Second run must be fully incremental.
  "$BIN" device --via "$via" -o "$DIR/out" --no-progress > "$DIR/rerun.txt" 2>&1
  {
    echo "via: $via  os: $OS  exit: $rc  seconds: $(( $(date +%s) - start ))"
    echo "device: $( (ideviceinfo -k ProductType 2>/dev/null; ideviceinfo -k ProductVersion 2>/dev/null) | paste -sd' ' -)"
    tail -n 3 "$DIR/log.txt"
    echo "rerun: $(tail -n 1 "$DIR/rerun.txt")"
  } | tee "$DIR/summary.txt"
  [ "$rc" -eq 0 ] || status=1
done
exit $status
