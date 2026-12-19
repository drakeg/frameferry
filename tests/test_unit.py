from fractions import Fraction
from pathlib import Path

import pytest

from frameferry.cli import main
from frameferry.convert import Options, plan, target_ext, video_command
from frameferry.presets import PRESETS, get_preset
from frameferry.probe import VideoInfo, parse, standard_fps
from frameferry.sources import filter_live_photos, scan_folder


def touch(p: Path, data: bytes = b"x") -> Path:
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(data)
    return p


def test_unknown_preset():
    with pytest.raises(ValueError):
        get_preset("nope")


@pytest.mark.parametrize("name,src,ext,kind", [
    ("editor", "a.HEIC", ".jpg", "image"),
    ("editor", "a.jpeg", ".jpeg", "copy"),
    ("editor", "a.DNG", ".DNG", "copy"),
    ("editor", "a.MOV", ".mp4", "video"),
    ("prores", "a.heic", ".tif", "image"),
    ("dnxhr", "a.mp4", ".mov", "video"),
    ("original", "a.MOV", ".MOV", "copy"),
    ("original", "a.HEIC", ".HEIC", "copy"),
])
def test_target_ext(name, src, ext, kind):
    assert target_ext(Path(src), PRESETS[name]) == (ext, kind)


def test_probe_parse_hdr_vfr():
    data = {"streams": [
        {"codec_type": "video", "width": 1920, "height": 1080, "avg_frame_rate": "2997/100",
         "r_frame_rate": "60/1", "color_transfer": "arib-std-b67",
         "side_data_list": [{"rotation": -90}]},
        {"codec_type": "audio"},
    ]}
    info = parse(data)
    assert (info.width, info.hdr, info.vfr, info.has_audio, info.rotation) == (1920, True, True, True, -90)
    assert info.fps == Fraction(30000, 1001)


def test_standard_fps():
    assert standard_fps(Fraction(5994, 100)) == Fraction(60000, 1001)
    assert standard_fps(Fraction(24)) == Fraction(24)


def test_video_command_tonemaps_hdr(tmp_path):
    opts = Options(preset=PRESETS["editor"], out_dir=tmp_path)
    cmd = video_command(Path("in.mov"), Path("o.mp4"), VideoInfo(hdr=True, fps=Fraction(30)), opts)
    vf = cmd[cmd.index("-vf") + 1]
    assert "tonemap" in vf and "cfr" in cmd and "+faststart" in cmd
    opts.keep_hdr = True
    cmd = video_command(Path("in.mov"), Path("o.mp4"), VideoInfo(hdr=True), opts)
    assert "tonemap" not in cmd[cmd.index("-vf") + 1] and "bt2020" in cmd


def test_scan_and_live_photos(tmp_path):
    touch(tmp_path / "DCIM/IMG_1.HEIC")
    touch(tmp_path / "DCIM/IMG_1.MOV")
    touch(tmp_path / "DCIM/IMG_2.MOV")
    touch(tmp_path / "DCIM/IMG_1.AAE")
    touch(tmp_path / ".hidden/x.jpg")
    files = scan_folder(tmp_path)
    assert [f.name for f in files] == ["IMG_1.HEIC", "IMG_1.MOV", "IMG_2.MOV"]
    assert [f.name for f in filter_live_photos(files, "still")] == ["IMG_1.HEIC", "IMG_2.MOV"]
    assert [f.name for f in filter_live_photos(files, "video")] == ["IMG_1.MOV", "IMG_2.MOV"]


def test_plan_layouts_and_collisions(tmp_path):
    src = tmp_path / "src"
    a = touch(src / "a/IMG_1.HEIC", b"1")
    b = touch(src / "b/IMG_1.HEIC", b"2")
    out = tmp_path / "out"
    jobs = plan([a, b], src, Options(preset=PRESETS["editor"], out_dir=out, layout="flat"))
    assert [j.dst.name for j in jobs] == ["IMG_1.jpg", "IMG_1_1.jpg"]
    jobs = plan([a, b], src, Options(preset=PRESETS["editor"], out_dir=out))
    assert jobs[1].dst == out / "b/IMG_1.jpg"
    assert jobs[0].key != jobs[1].key


def test_cli_presets_and_dry_run(tmp_path, capsys):
    assert main(["presets"]) == 0
    touch(tmp_path / "in/x.png")
    assert main(["convert", str(tmp_path / "in"), "-o", str(tmp_path / "out"), "--dry-run"]) == 0
    assert "[image]" in capsys.readouterr().out
    assert not (tmp_path / "out/x.jpg").exists()


def test_cli_empty_and_missing(tmp_path):
    (tmp_path / "e").mkdir()
    assert main(["convert", str(tmp_path / "e"), "-o", str(tmp_path / "o")]) == 1
    assert main(["convert", str(tmp_path / "nope"), "-o", str(tmp_path / "o")]) == 2
