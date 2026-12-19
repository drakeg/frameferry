"""Output presets tuned for common editors.

Each preset decides the video container/codec and the still-image format.
Video always becomes constant frame rate (iPhone footage is variable frame rate,
which causes audio drift and stutter in most editors).
"""
from __future__ import annotations

from dataclasses import dataclass, field


@dataclass(frozen=True)
class Preset:
    name: str
    summary: str
    video_ext: str
    video_args: tuple[str, ...]
    audio_args: tuple[str, ...]
    pix_fmt: str | None
    image_ext: str | None  # None = copy stills unchanged
    container_args: tuple[str, ...] = ()
    copy_video: bool = False
    image_opts: dict = field(default_factory=dict)


PRESETS: dict[str, Preset] = {
    "editor": Preset(
        name="editor",
        summary=("H.264 MP4 + AAC, CFR, SDR; JPEG stills. Works in Filmora, CapCut, iMovie, "
                 "Premiere, Final Cut, Shotcut, Kdenlive."),
        video_ext=".mp4",
        video_args=("-c:v", "libx264", "-preset", "medium", "-crf", "18", "-profile:v", "high"),
        audio_args=("-c:a", "aac", "-b:a", "256k", "-ar", "48000"),
        pix_fmt="yuv420p",
        image_ext=".jpg",
        container_args=("-movflags", "+faststart"),
        image_opts={"quality": 95},
    ),
    "prores": Preset(
        name="prores",
        summary="ProRes 422 HQ MOV + PCM; TIFF stills. Best for Final Cut / Premiere / Resolve on macOS.",
        video_ext=".mov",
        video_args=("-c:v", "prores_ks", "-profile:v", "3", "-vendor", "apl0"),
        audio_args=("-c:a", "pcm_s16le", "-ar", "48000"),
        pix_fmt="yuv422p10le",
        image_ext=".tif",
        image_opts={"compression": "tiff_lzw"},
    ),
    "dnxhr": Preset(
        name="dnxhr",
        summary="DNxHR HQ MOV + PCM; PNG stills. Needed for DaVinci Resolve (free) on Linux.",
        video_ext=".mov",
        video_args=("-c:v", "dnxhd", "-profile:v", "dnxhr_hq"),
        audio_args=("-c:a", "pcm_s16le", "-ar", "48000"),
        pix_fmt="yuv422p",
        image_ext=".png",
    ),
    "original": Preset(
        name="original",
        summary="Copy originals untouched (HEIC/HEVC). Useful as a plain import/backup.",
        video_ext="",
        video_args=(),
        audio_args=(),
        pix_fmt=None,
        image_ext=None,
        copy_video=True,
    ),
}


def get_preset(name: str) -> Preset:
    try:
        return PRESETS[name]
    except KeyError as exc:
        raise ValueError(f"unknown preset {name!r}; choose from {', '.join(PRESETS)}") from exc
