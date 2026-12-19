"""Command-line interface."""
from __future__ import annotations

import argparse
import importlib.util
import platform
import shutil
import subprocess
import sys
from pathlib import Path

from . import __version__
from .convert import Options, plan, run
from .presets import PRESETS, get_preset
from .sources import detect_devices, export_photos_library, filter_live_photos, pull_from_device, scan_folder


def _common(p: argparse.ArgumentParser) -> None:
    p.add_argument("-o", "--out", type=Path, required=True, help="output folder")
    p.add_argument("-p", "--preset", default="editor", choices=sorted(PRESETS))
    p.add_argument("--layout", default="mirror", choices=["mirror", "flat", "date"],
                   help="mirror source folders, put everything in one folder, or YYYY/YYYY-MM-DD")
    p.add_argument("--live-photos", default="both", choices=["both", "still", "video"],
                   help="keep both parts of a Live Photo, or only the still / motion clip")
    p.add_argument("--keep-hdr", action="store_true", help="keep HDR instead of tone-mapping to SDR")
    p.add_argument("-j", "--jobs", type=int, default=2, help="parallel conversions (default 2)")
    p.add_argument("-n", "--dry-run", action="store_true", help="show what would happen")
    p.add_argument("--force", action="store_true", help="redo files already converted")


def _staging(args) -> Path:
    return args.staging or args.out / ".frameferry" / "staging"


def _convert(root: Path, args) -> int:
    files = filter_live_photos(scan_folder(root), args.live_photos)
    if not files:
        print(f"no photos or videos found in {root}")
        return 1
    opts = Options(preset=get_preset(args.preset), out_dir=args.out, layout=args.layout,
                   keep_hdr=args.keep_hdr, jobs=args.jobs, dry_run=args.dry_run, force=args.force)
    rep = run(plan(files, root, opts), opts)
    print(f"done: {len(rep.done)} converted, {len(rep.skipped)} already done, {len(rep.failed)} failed")
    for src, err in rep.failed:
        print(f"  {src}: {err}", file=sys.stderr)
    return 1 if rep.failed else 0


def cmd_convert(args) -> int:
    if not args.source.is_dir():
        print(f"not a folder: {args.source}", file=sys.stderr)
        return 2
    return _convert(args.source, args)


def cmd_device(args) -> int:
    root = pull_from_device(_staging(args), dry_run=args.dry_run)
    return 0 if args.dry_run else _convert(root, args)


def cmd_photos(args) -> int:
    root = export_photos_library(_staging(args), albums=args.album, since=args.since,
                                 library=args.library, dry_run=args.dry_run)
    return 0 if args.dry_run else _convert(root, args)


def cmd_presets(_args) -> int:
    for p in PRESETS.values():
        print(f"{p.name:9} {p.summary}")
    return 0


def cmd_doctor(_args) -> int:
    ok = True

    def check(label: str, good: bool, hint: str = "", required: bool = True) -> None:
        nonlocal ok
        ok &= good or not required
        mark = "ok " if good else ("MISSING" if required else "optional")
        print(f"  [{mark}] {label}" + ("" if good else f"  -> {hint}"))

    brew = platform.system() == "Darwin"
    pkg = "brew install" if brew else "sudo apt install"
    print(f"frameferry {__version__} on {platform.system()}")
    check("ffmpeg", bool(shutil.which("ffmpeg")), f"{pkg} ffmpeg")
    check("ffprobe", bool(shutil.which("ffprobe")), f"{pkg} ffmpeg")
    if shutil.which("ffmpeg"):
        filters = subprocess.run(["ffmpeg", "-hide_banner", "-filters"], capture_output=True, text=True).stdout
        check("ffmpeg zscale (HDR tone-mapping)", " zscale " in filters,
              "use an ffmpeg build with libzimg, or pass --keep-hdr", required=False)
    check("HEIC support (pillow-heif)", importlib.util.find_spec("pillow_heif") is not None,
          "pip install pillow-heif")
    check("gphoto2 (iPhone/iPad over USB)", bool(shutil.which("gphoto2")), f"{pkg} gphoto2", required=False)
    if shutil.which("gphoto2"):
        devs = detect_devices()
        print(f"     devices: {', '.join(devs) if devs else 'none connected'}")
    if brew:
        check("osxphotos (Photos library)", bool(shutil.which("osxphotos")),
              "pip install 'frameferry[photos]'", required=False)
    return 0 if ok else 1


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(prog="frameferry", description=__doc__.strip() if __doc__ else None)
    ap.add_argument("--version", action="version", version=f"%(prog)s {__version__}")
    sub = ap.add_subparsers(dest="command", required=True)

    p = sub.add_parser("convert", help="convert a folder (AirDrop, Image Capture, mounted iPhone, backup)")
    p.add_argument("source", type=Path)
    _common(p)
    p.set_defaults(func=cmd_convert)

    p = sub.add_parser("device", help="pull from a USB-connected iPhone/iPad, then convert")
    _common(p)
    p.add_argument("--staging", type=Path, help="where originals are copied (default OUT/.frameferry/staging)")
    p.set_defaults(func=cmd_device)

    p = sub.add_parser("photos", help="export from the macOS Photos app (incl. iCloud), then convert")
    _common(p)
    p.add_argument("--staging", type=Path)
    p.add_argument("--album", action="append", help="only this album (repeatable)")
    p.add_argument("--since", help="only items on/after this date, YYYY-MM-DD")
    p.add_argument("--library", type=Path, help="path to a .photoslibrary (default: system library)")
    p.set_defaults(func=cmd_photos)

    sub.add_parser("presets", help="list output presets").set_defaults(func=cmd_presets)
    sub.add_parser("doctor", help="check required tools").set_defaults(func=cmd_doctor)
    return ap


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    try:
        return args.func(args)
    except (RuntimeError, ValueError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    except KeyboardInterrupt:
        return 130


if __name__ == "__main__":
    sys.exit(main())
