"""Plan and run conversions, with a manifest so repeat runs only do new files."""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import threading
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path

from . import IMAGE_EXTS, VIDEO_EXTS
from .presets import Preset
from .probe import VideoInfo, probe

COPY_IMAGE_EXTS = {".dng", ".gif"}  # RAW and animations go through untouched
TONEMAP = ("zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,"
           "tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv")
MANIFEST = Path(".frameferry") / "manifest.json"


@dataclass
class Options:
    preset: Preset
    out_dir: Path
    layout: str = "mirror"  # mirror | flat | date
    keep_hdr: bool = False
    jobs: int = 2
    dry_run: bool = False
    force: bool = False


@dataclass
class Job:
    src: Path
    dst: Path
    kind: str  # video | image | copy
    key: str


@dataclass
class Report:
    done: list[Path] = field(default_factory=list)
    skipped: list[Path] = field(default_factory=list)
    failed: list[tuple[Path, str]] = field(default_factory=list)


def fingerprint(path: Path) -> str:
    """Cheap, stable identity: size + hash of the first and last 64 KiB."""
    size = path.stat().st_size
    h = hashlib.sha256(str(size).encode())
    with path.open("rb") as fh:
        h.update(fh.read(65536))
        if size > 65536:
            fh.seek(max(size - 65536, 65536))
            h.update(fh.read())
    return h.hexdigest()[:32]


def target_ext(src: Path, preset: Preset) -> tuple[str, str]:
    ext = src.suffix.lower()
    if ext in VIDEO_EXTS:
        if preset.copy_video:
            return src.suffix, "copy"
        return preset.video_ext, "video"
    if ext in IMAGE_EXTS:
        if preset.image_ext is None or ext in COPY_IMAGE_EXTS:
            return src.suffix, "copy"
        same = {".jpg": {".jpg", ".jpeg"}, ".tif": {".tif", ".tiff"}}.get(preset.image_ext, {preset.image_ext})
        return (src.suffix, "copy") if ext in same else (preset.image_ext, "image")
    raise ValueError(f"unsupported file type: {src}")


def _dest_dir(src: Path, root: Path, opts: Options) -> Path:
    if opts.layout == "flat":
        return opts.out_dir
    if opts.layout == "date":
        d = datetime.fromtimestamp(src.stat().st_mtime)
        return opts.out_dir / f"{d:%Y}" / f"{d:%Y-%m-%d}"
    return opts.out_dir / src.parent.relative_to(root)


def plan(files: list[Path], root: Path, opts: Options) -> list[Job]:
    jobs, taken = [], set()
    for src in files:
        ext, kind = target_ext(src, opts.preset)
        folder = _dest_dir(src, root, opts)
        dst, n = folder / f"{src.stem}{ext}", 1
        while dst in taken:
            dst, n = folder / f"{src.stem}_{n}{ext}", n + 1
        taken.add(dst)
        jobs.append(Job(src, dst, kind, f"{opts.preset.name}:{fingerprint(src)}"))
    return jobs


def video_command(src: Path, tmp: Path, info: VideoInfo, opts: Options) -> list[str]:
    p = opts.preset
    filters = []
    if info.hdr and not opts.keep_hdr:
        filters.append(TONEMAP)
    filters.append("scale=trunc(iw/2)*2:trunc(ih/2)*2")
    fmt = "mp4" if p.video_ext == ".mp4" else "mov"
    cmd = ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i", str(src),
           "-map", "0:v:0", "-map", "0:a:0?", "-vf", ",".join(filters),
           "-fps_mode", "cfr", "-r", str(info.fps), *p.video_args]
    if p.pix_fmt:
        cmd += ["-pix_fmt", p.pix_fmt]
    if info.hdr and opts.keep_hdr:
        cmd += ["-color_primaries", "bt2020", "-colorspace", "bt2020nc"]
    cmd += [*p.audio_args, "-map_metadata", "0", *p.container_args, "-f", fmt, str(tmp)]
    return cmd


def convert_image(src: Path, tmp: Path, preset: Preset) -> None:
    from PIL import Image, ImageOps

    try:
        from pillow_heif import register_heif_opener
        register_heif_opener()
    except ImportError:  # pragma: no cover - dependency is required, guard for odd installs
        pass
    with Image.open(src) as im:
        icc = im.info.get("icc_profile")
        exif = im.getexif()
        im = ImageOps.exif_transpose(im)
        exif[0x0112] = 1  # pixels are now upright
        if preset.image_ext == ".jpg" and im.mode not in ("RGB", "L"):
            im = im.convert("RGB")
        kwargs = dict(preset.image_opts)
        if icc:
            kwargs["icc_profile"] = icc
        fmt = {".jpg": "JPEG", ".tif": "TIFF", ".png": "PNG"}[preset.image_ext]
        im.save(tmp, format=fmt, exif=exif.tobytes(), **kwargs)


def _run_job(job: Job, opts: Options) -> None:
    job.dst.parent.mkdir(parents=True, exist_ok=True)
    tmp = job.dst.with_name(f".{job.dst.stem}.part{job.dst.suffix}")
    try:
        if job.kind == "copy":
            shutil.copy2(job.src, tmp)
        elif job.kind == "image":
            convert_image(job.src, tmp, opts.preset)
            shutil.copystat(job.src, tmp)
        else:
            res = subprocess.run(video_command(job.src, tmp, probe(job.src), opts),
                                 capture_output=True, text=True)
            if res.returncode != 0:
                raise RuntimeError(res.stderr.strip().splitlines()[-1] if res.stderr.strip() else "ffmpeg failed")
            shutil.copystat(job.src, tmp)
        os.replace(tmp, job.dst)
    finally:
        tmp.unlink(missing_ok=True)


def load_manifest(out_dir: Path) -> dict:
    path = out_dir / MANIFEST
    return json.loads(path.read_text()) if path.exists() else {}


def save_manifest(out_dir: Path, data: dict) -> None:
    path = out_dir / MANIFEST
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, indent=1, sort_keys=True))


def run(jobs: list[Job], opts: Options, progress=print) -> Report:
    report = Report()
    manifest = load_manifest(opts.out_dir)
    todo = []
    for job in jobs:
        prev = manifest.get(job.key)
        if not opts.force and prev and (opts.out_dir / prev).exists():
            report.skipped.append(job.src)
        else:
            todo.append(job)
    if opts.dry_run:
        for job in todo:
            progress(f"[{job.kind}] {job.src} -> {job.dst}")
        return report
    lock = threading.Lock()

    def work(job: Job) -> None:
        try:
            _run_job(job, opts)
        except Exception as exc:  # report and keep going
            with lock:
                report.failed.append((job.src, str(exc)))
                progress(f"FAILED {job.src.name}: {exc}")
            return
        with lock:
            manifest[job.key] = str(job.dst.relative_to(opts.out_dir))
            report.done.append(job.dst)
            progress(f"[{len(report.done) + len(report.failed)}/{len(todo)}] {job.dst.name}")
            save_manifest(opts.out_dir, manifest)

    with ThreadPoolExecutor(max_workers=max(1, opts.jobs)) as pool:
        list(pool.map(work, todo))
    return report
