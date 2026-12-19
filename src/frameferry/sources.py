"""Media sources: a folder, an iPhone/iPad over USB, or the macOS Photos library."""
from __future__ import annotations

import os
import platform
import shutil
import subprocess
from collections import defaultdict
from pathlib import Path

from . import IMAGE_EXTS, MEDIA_EXTS, VIDEO_EXTS

SKIP_DIRS = {".frameferry", ".Trashes", ".Spotlight-V100", "__MACOSX"}


def scan_folder(root: Path) -> list[Path]:
    """Every media file under root, sorted, skipping hidden/system folders and AAE sidecars."""
    found = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS and not d.startswith(".")]
        for name in filenames:
            p = Path(dirpath) / name
            if p.suffix.lower() in MEDIA_EXTS and not name.startswith("._"):
                found.append(p)
    return sorted(found)


def filter_live_photos(files: list[Path], mode: str) -> list[Path]:
    """Live Photos are a still + short .MOV with the same stem in the same folder.

    mode: "both" keeps both, "still" drops the motion clip, "video" drops the still.
    """
    if mode == "both":
        return files
    groups: dict[tuple[Path, str], list[Path]] = defaultdict(list)
    for f in files:
        groups[(f.parent, f.stem.lower())].append(f)
    drop: set[Path] = set()
    for members in groups.values():
        stills = [m for m in members if m.suffix.lower() in IMAGE_EXTS]
        clips = [m for m in members if m.suffix.lower() in VIDEO_EXTS]
        if stills and clips:
            drop.update(clips if mode == "still" else stills)
    return [f for f in files if f not in drop]


def _run(cmd: list[str], **kw) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, text=True, **kw)


def detect_devices() -> list[str]:
    """Lines from `gphoto2 --auto-detect` naming attached Apple devices."""
    if not shutil.which("gphoto2"):
        return []
    out = _run(["gphoto2", "--auto-detect"], capture_output=True).stdout
    return [ln.strip() for ln in out.splitlines()[2:] if ln.strip()]


def pull_from_device(staging: Path, dry_run: bool = False) -> Path:
    """Copy every photo/video off an unlocked, trusted iPhone/iPad via PTP (gphoto2).

    Files already in staging are skipped, so repeat imports are incremental.
    """
    if not shutil.which("gphoto2"):
        raise RuntimeError("gphoto2 not found; install it (brew install gphoto2 / apt install gphoto2)")
    if not detect_devices():
        raise RuntimeError("no iPhone/iPad detected: connect by USB, unlock it and tap 'Trust'")
    staging.mkdir(parents=True, exist_ok=True)
    if platform.system() == "Darwin":
        # macOS's ptpcamerad grabs the device; it restarts on its own later.
        _run(["killall", "ptpcamerad"], capture_output=True)
    cmd = ["gphoto2", "--get-all-files", "--skip-existing", "--filename", str(staging / "%f.%C")]
    if dry_run:
        print("would run:", " ".join(cmd))
        return staging
    res = _run(cmd)
    if res.returncode != 0:
        raise RuntimeError("gphoto2 import failed; keep the device unlocked and retry")
    return staging


def export_photos_library(staging: Path, albums: list[str] | None = None, since: str | None = None,
                          library: Path | None = None, dry_run: bool = False) -> Path:
    """Export originals from Apple Photos (macOS) with osxphotos, downloading iCloud originals."""
    if platform.system() != "Darwin" and library is None:
        raise RuntimeError("Photos library export needs macOS (or --library pointing at a copied .photoslibrary)")
    if not shutil.which("osxphotos"):
        raise RuntimeError("osxphotos not found; run: pip install 'frameferry[photos]'")
    staging.mkdir(parents=True, exist_ok=True)
    cmd = ["osxphotos", "export", str(staging), "--update", "--skip-edited", "--touch-file"]
    if platform.system() == "Darwin":
        cmd.append("--download-missing")
    if library:
        cmd += ["--library", str(library)]
    for album in albums or []:
        cmd += ["--album", album]
    if since:
        cmd += ["--from-date", since]
    if dry_run:
        print("would run:", " ".join(cmd))
        return staging
    if _run(cmd).returncode != 0:
        raise RuntimeError("osxphotos export failed")
    return staging
