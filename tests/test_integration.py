"""End-to-end conversions with real ffmpeg and Pillow."""
import json
import shutil
import subprocess

import pytest
from PIL import Image

from frameferry.cli import main

needs_ffmpeg = pytest.mark.skipif(not (shutil.which("ffmpeg") and shutil.which("ffprobe")),
                                  reason="ffmpeg not installed")


def make_clip(path, hdr=False):
    """2 s HEVC-in-MOV clip with audio, a stand-in for iPhone footage."""
    color = ["-color_trc", "arib-std-b67", "-color_primaries", "bt2020", "-colorspace", "bt2020nc"] if hdr else []
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=322x240:r=30:d=2",
                    "-f", "lavfi", "-i", "sine=f=440:d=2", "-c:v", "libx264", "-pix_fmt",
                    "yuv420p10le" if hdr else "yuv420p", *color, "-c:a", "aac", "-shortest", str(path)],
                   check=True)


def streams(path):
    out = subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_streams", str(path)],
                         capture_output=True, text=True, check=True).stdout
    return json.loads(out)["streams"]


@pytest.mark.integration
@needs_ffmpeg
@pytest.mark.parametrize("preset,ext,codec,audio", [
    ("editor", ".mp4", "h264", "aac"),
    ("prores", ".mov", "prores", "pcm_s16le"),
    ("dnxhr", ".mov", "dnxhd", "pcm_s16le"),
])
def test_video_presets(tmp_path, preset, ext, codec, audio):
    src = tmp_path / "in"
    src.mkdir()
    make_clip(src / "IMG_0001.MOV", hdr=(preset == "editor"))
    out = tmp_path / "out"
    assert main(["convert", str(src), "-o", str(out), "-p", preset]) == 0
    dst = out / f"IMG_0001{ext}"
    s = {x["codec_type"]: x for x in streams(dst)}
    assert s["video"]["codec_name"] == codec and s["audio"]["codec_name"] == audio
    assert int(s["video"]["width"]) % 2 == 0
    assert not list(out.glob(".*.part*"))


@pytest.mark.integration
def test_heic_to_jpeg_and_incremental(tmp_path, capsys):
    pillow_heif = pytest.importorskip("pillow_heif")
    pillow_heif.register_heif_opener()
    src = tmp_path / "in"
    src.mkdir()
    img = Image.new("RGB", (64, 32), "red")
    exif = img.getexif()
    exif[0x0112] = 6  # rotated 90° like a portrait iPhone shot
    img.save(src / "IMG_0002.HEIC", exif=exif.tobytes())
    out = tmp_path / "out"
    assert main(["convert", str(src), "-o", str(out)]) == 0
    with Image.open(out / "IMG_0002.jpg") as im:
        assert im.size == (32, 64)  # pixels rotated upright
        assert im.getexif().get(0x0112) == 1
    capsys.readouterr()
    assert main(["convert", str(src), "-o", str(out)]) == 0
    assert "0 converted, 1 already done" in capsys.readouterr().out
