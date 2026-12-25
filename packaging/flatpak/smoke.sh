#!/usr/bin/env bash
# Check that the installed FrameFerry Flatpak really works: tools, conversions and the app window.
# Needs xvfb-run for the last step.
set -euo pipefail
app=io.github.drakeg.FrameFerry
fixtures=$(cd "$(dirname "$0")/../../tests/fixtures" && pwd)
# the sandbox sees the home folder, not /tmp
work=$(mktemp -d "$HOME/frameferry-smoke.XXXXXX")
trap 'rm -rf "$work"' EXIT
in_app() { flatpak run --command="$1" "$app" "${@:2}"; }
fail() { echo "FAIL: $*" >&2; exit 1; }

echo "== doctor"
in_app frameferry doctor | tee "$work/doctor.txt"
for tool in ffmpeg ffprobe 'ffmpeg zscale' heif-convert exiftool gphoto2; do
  grep -q "\[ok\] $tool" "$work/doctor.txt" || fail "$tool is missing from the sandbox"
done

echo "== conversions"
mkdir "$work/in"
cp "$fixtures/gradient.heic" "$work/in/photo.HEIC"
in_app ffmpeg -v error -f lavfi -i testsrc2=s=640x360:r=30:d=1 -f lavfi -i sine=d=1 \
  -c:v libx264 -pix_fmt yuv420p -c:a aac "$work/in/clip.MOV"
in_app ffmpeg -v error -f lavfi -i testsrc2=s=640x360:r=30:d=1 \
  -vf setparams=color_trc=arib-std-b67:color_primaries=bt2020:colorspace=bt2020nc \
  -c:v libx264 -pix_fmt yuv420p10le "$work/in/hdr.MOV"
while read -r preset ext codec still; do
  out=$work/$preset
  in_app frameferry convert "$work/in" -o "$out" -p "$preset" --no-progress
  for name in clip hdr; do
    got=$(in_app ffprobe -v error -select_streams v:0 -show_entries stream=codec_name -of csv=p=0 "$out/$name.$ext")
    [[ $got == "$codec"* ]] || fail "$preset $name: expected $codec, got '$got'"
  done
  [[ -s $out/photo.$still ]] || fail "$preset: HEIC photo was not converted"
done <<'LIST'
editor mp4 h264 jpg
prores mov prores tif
dnxhr mov dnxhd png
LIST

echo "== app window"
code=0
timeout 15 xvfb-run -a flatpak run "$app" || code=$?
# timeout ends a healthy app with 124; anything else means it quit on its own
[[ $code == 124 ]] || fail "the app exited by itself (code $code)"
echo "OK"
