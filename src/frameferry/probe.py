"""ffprobe wrapper: frame rate, HDR and VFR detection."""
from __future__ import annotations

import json
import shutil
import subprocess
from dataclasses import dataclass
from fractions import Fraction
from pathlib import Path

HDR_TRANSFERS = {"smpte2084", "arib-std-b67"}


@dataclass
class VideoInfo:
    width: int = 0
    height: int = 0
    fps: Fraction = Fraction(30)
    hdr: bool = False
    vfr: bool = False
    has_audio: bool = False
    rotation: int = 0


def _frac(value: str | None) -> Fraction | None:
    try:
        f = Fraction(value)  # e.g. "30000/1001"
        return f if f > 0 else None
    except (TypeError, ValueError, ZeroDivisionError):
        return None


def standard_fps(fps: Fraction) -> Fraction:
    """Snap measured fps to the nearest standard editor rate."""
    standards = [Fraction(24000, 1001), Fraction(24), Fraction(25), Fraction(30000, 1001), Fraction(30),
                 Fraction(50), Fraction(60000, 1001), Fraction(60), Fraction(120), Fraction(240)]
    return min(standards, key=lambda s: abs(s - fps))


def parse(data: dict) -> VideoInfo:
    info = VideoInfo()
    for s in data.get("streams", []):
        if s.get("codec_type") == "audio":
            info.has_audio = True
        if s.get("codec_type") != "video" or info.width:
            continue
        if s.get("disposition", {}).get("attached_pic"):
            continue
        info.width, info.height = int(s.get("width", 0)), int(s.get("height", 0))
        avg, raw = _frac(s.get("avg_frame_rate")), _frac(s.get("r_frame_rate"))
        measured = avg or raw or Fraction(30)
        info.fps = standard_fps(measured)
        info.vfr = bool(avg and raw and abs(avg - raw) / raw > Fraction(1, 100))
        info.hdr = s.get("color_transfer") in HDR_TRANSFERS
        for sd in s.get("side_data_list", []) or []:
            if "rotation" in sd:
                info.rotation = int(sd["rotation"])
    return info


def probe(path: Path) -> VideoInfo:
    if not shutil.which("ffprobe"):
        raise RuntimeError("ffprobe not found; install ffmpeg (run `frameferry doctor`)")
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-print_format", "json", "-show_streams", str(path)],
        capture_output=True, text=True, check=True,
    ).stdout
    return parse(json.loads(out))
