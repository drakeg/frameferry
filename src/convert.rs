//! Plan and run conversions, with a manifest so repeat runs only do new files.

use crate::presets::Preset;
use crate::probe::{probe, Rate, VideoInfo};
use crate::sources::{ext_of, media_kind, which, MediaKind};
use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

/// RAW and animations go through untouched.
const COPY_IMAGE_EXTS: &[&str] = &["dng", "gif"];
const TONEMAP: &str = "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                       tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv";
/// Fallback for ffmpeg builds without zscale (e.g. Homebrew ffmpeg 8+): swscale's own color management.
const TONEMAP_SWS: &str =
    "scale=out_transfer=bt709:out_primaries=bt709:out_color_matrix=bt709:out_range=tv";

/// The HDR->SDR filter chain this ffmpeg can run: zscale+tonemap when built in, else swscale.
pub fn tonemap_filter() -> &'static str {
    static FILTER: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    FILTER.get_or_init(|| {
        let says = |args: &[&str], needle: &str| {
            Command::new("ffmpeg")
                .args(args)
                .output()
                .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(needle))
        };
        if says(&["-hide_banner", "-filters"], " zscale ") {
            TONEMAP
        } else if says(&["-hide_banner", "-h", "filter=scale"], "out_transfer") {
            TONEMAP_SWS
        } else {
            TONEMAP
        }
    })
}

const MANIFEST: &str = ".frameferry/manifest.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Video,
    Image,
    Copy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Layout {
    /// Mirror the source folder structure
    Mirror,
    /// Everything in one folder
    Flat,
    /// YYYY/YYYY-MM-DD by file date
    Date,
}

/// What to do with high-frame-rate (slo-mo, above 60 fps) clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum SlowMo {
    /// Keep the high frame rate (120/240 fps) so the editor can slow it down
    #[default]
    Keep,
    /// Bake in slow motion: play every frame at 30 fps (audio is dropped)
    Slow,
    /// Normal speed, capped at 60 fps
    Realtime,
}

/// Anything above this is treated as slo-mo.
const HIGH_FPS: f64 = 61.0;

pub struct Options {
    pub preset: &'static Preset,
    pub out_dir: PathBuf,
    pub layout: Layout,
    pub keep_hdr: bool,
    pub jobs: usize,
    pub dry_run: bool,
    pub force: bool,
    pub slomo: SlowMo,
    /// Copy EXIF/GPS/dates onto converted files with exiftool when it is installed.
    pub metadata: bool,
}

impl Options {
    pub fn new(preset: &'static Preset, out_dir: PathBuf) -> Self {
        Self {
            preset,
            out_dir,
            layout: Layout::Mirror,
            keep_hdr: false,
            jobs: 2,
            dry_run: false,
            force: false,
            slomo: SlowMo::Keep,
            metadata: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub kind: Kind,
    pub key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Converted,
    Skipped,
    Failed,
    Planned,
}

/// One line of the per-file report.
#[derive(Debug, Clone)]
pub struct FileResult {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub kind: Kind,
    pub outcome: Outcome,
    pub error: Option<String>,
    pub warning: Option<String>,
    pub seconds: f64,
}

#[derive(Debug, Default)]
pub struct Report {
    pub done: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub files: Vec<FileResult>,
    pub warnings: Vec<String>,
    pub seconds: f64,
}

impl Report {
    /// Machine-readable report (`--json`).
    pub fn to_json(&self, opts: &Options) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| {
                serde_json::json!({
                    "src": f.src.to_string_lossy(),
                    "dst": f.dst.to_string_lossy(),
                    "kind": format!("{:?}", f.kind).to_lowercase(),
                    "status": format!("{:?}", f.outcome).to_lowercase(),
                    "error": f.error,
                    "warning": f.warning,
                    "seconds": (f.seconds * 1000.0).round() / 1000.0,
                })
            })
            .collect();
        serde_json::json!({
            "frameferry": env!("CARGO_PKG_VERSION"),
            "preset": opts.preset.name,
            "out": opts.out_dir.to_string_lossy(),
            "dry_run": opts.dry_run,
            "seconds": (self.seconds * 1000.0).round() / 1000.0,
            "summary": {
                "converted": self.done.len(),
                "skipped": self.skipped.len(),
                "failed": self.failed.len(),
                "planned": self.files.iter().filter(|f| f.outcome == Outcome::Planned).count(),
            },
            "warnings": self.warnings,
            "files": files,
        })
    }
}

/// Cheap, stable identity: size plus a hash of the first and last 64 KiB.
pub fn fingerprint(path: &Path) -> Result<String> {
    const CHUNK: u64 = 65536;
    let mut f = File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let size = f.metadata()?.len();
    let mut h = Sha256::new();
    h.update(size.to_string());
    let mut buf = Vec::with_capacity(CHUNK as usize);
    (&mut f).take(CHUNK).read_to_end(&mut buf)?;
    h.update(&buf);
    if size > CHUNK {
        buf.clear();
        f.seek(SeekFrom::Start((size - CHUNK).max(CHUNK)))?;
        f.read_to_end(&mut buf)?;
        h.update(&buf);
    }
    Ok(h.finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Output extension (with dot) and the kind of work for `src` under `preset`.
pub fn target(src: &Path, preset: &Preset) -> Result<(String, Kind)> {
    let ext = ext_of(src);
    let original = format!(
        ".{}",
        src.extension().and_then(|e| e.to_str()).unwrap_or("")
    );
    let kind = media_kind(src);
    if kind == Some(MediaKind::Video) {
        return Ok(if preset.copy_video {
            (original, Kind::Copy)
        } else {
            (preset.video_ext.into(), Kind::Video)
        });
    }
    if kind != Some(MediaKind::Photo) {
        bail!("unsupported file type: {}", src.display());
    }
    match preset.image_ext {
        None => Ok((original, Kind::Copy)),
        Some(_) if COPY_IMAGE_EXTS.contains(&ext.as_str()) => Ok((original, Kind::Copy)),
        Some(t) => {
            let same = match t {
                ".jpg" => matches!(ext.as_str(), "jpg" | "jpeg"),
                ".tif" => matches!(ext.as_str(), "tif" | "tiff"),
                _ => t[1..] == ext,
            };
            Ok(if same {
                (original, Kind::Copy)
            } else {
                (t.into(), Kind::Image)
            })
        }
    }
}

fn dest_dir(src: &Path, root: &Path, opts: &Options) -> Result<PathBuf> {
    Ok(match opts.layout {
        Layout::Flat => opts.out_dir.clone(),
        Layout::Date => {
            let t: chrono::DateTime<chrono::Local> = std::fs::metadata(src)?.modified()?.into();
            opts.out_dir
                .join(t.format("%Y").to_string())
                .join(t.format("%Y-%m-%d").to_string())
        }
        Layout::Mirror => opts.out_dir.join(
            src.parent()
                .unwrap_or(root)
                .strip_prefix(root)
                .unwrap_or(Path::new("")),
        ),
    })
}

pub fn plan(files: &[PathBuf], root: &Path, opts: &Options) -> Result<Vec<Job>> {
    let mut taken = HashSet::new();
    let mut jobs = Vec::with_capacity(files.len());
    for src in files {
        let (ext, kind) = target(src, opts.preset)?;
        let folder = dest_dir(src, root, opts)?;
        let stem = src.file_stem().unwrap_or_default().to_string_lossy();
        let mut dst = folder.join(format!("{stem}{ext}"));
        let mut n = 1;
        while !taken.insert(dst.clone()) {
            dst = folder.join(format!("{stem}_{n}{ext}"));
            n += 1;
        }
        let key = format!("{}:{}", opts.preset.name, fingerprint(src)?);
        jobs.push(Job {
            src: src.clone(),
            dst,
            kind,
            key,
        });
    }
    Ok(jobs)
}

/// Output frame rate and, for baked-in slow motion, the PTS stretch factor.
pub fn output_rate(info: &VideoInfo, slomo: SlowMo) -> (Rate, Option<f64>) {
    if info.fps.as_f64() <= HIGH_FPS {
        return (info.fps, None);
    }
    match slomo {
        SlowMo::Keep => (info.fps, None),
        SlowMo::Slow => (Rate(30, 1), Some(info.fps.as_f64() / 30.0)),
        SlowMo::Realtime => (Rate(60, 1), None),
    }
}

pub fn video_command(src: &Path, tmp: &Path, info: &VideoInfo, opts: &Options) -> Command {
    let p = opts.preset;
    let (fps, stretch) = output_rate(info, opts.slomo);
    let mut filters: Vec<String> = vec![];
    if info.hdr && !opts.keep_hdr {
        filters.push(tonemap_filter().into());
    }
    if let Some(f) = stretch {
        filters.push(format!("setpts={f:.6}*PTS"));
    }
    filters.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(src);
    cmd.args(["-map", &format!("0:{}", info.index)]);
    if stretch.is_none() {
        cmd.args(["-map", "0:a:0?"]);
    }
    cmd.args(["-vf", &filters.join(",")]);
    cmd.args(["-fps_mode", "cfr", "-r", &fps.to_string()])
        .args(p.video_args);
    if let Some(fmt) = p.pix_fmt {
        cmd.args(["-pix_fmt", fmt]);
    }
    if info.hdr && opts.keep_hdr {
        cmd.args(["-color_primaries", "bt2020", "-colorspace", "bt2020nc"]);
    }
    if stretch.is_none() {
        cmd.args(p.audio_args);
    }
    cmd.args(["-map_metadata", "0"]).args(p.container_args);
    cmd.args(["-f", if p.video_ext == ".mp4" { "mp4" } else { "mov" }])
        .arg(tmp);
    cmd
}

/// Why a Dolby Vision clip looks different after re-encoding: ffmpeg keeps the base layer only.
pub fn dolby_vision_note(info: &VideoInfo, keep_hdr: bool) -> String {
    let profile = info
        .dv_profile
        .map(|p| format!(" (profile {p})"))
        .unwrap_or_default();
    let base = if !info.hdr {
        "converted as-is"
    } else if keep_hdr {
        "kept as HDR"
    } else {
        "tone-mapped to SDR"
    };
    format!(
        "Dolby Vision{profile} metadata is not carried into re-encoded video; the base layer was {base} \
         (use -p original to keep Dolby Vision)"
    )
}

/// Pick the best still converter: `sips` on macOS, `heif-convert` for HEIC on Linux, else ffmpeg.
pub fn image_command(src: &Path, tmp: &Path, target_ext: &str) -> Command {
    let heic = matches!(ext_of(src).as_str(), "heic" | "heif");
    if cfg!(target_os = "macos") && which("sips") {
        let fmt = match target_ext {
            ".jpg" => "jpeg",
            ".tif" => "tiff",
            _ => "png",
        };
        let mut cmd = Command::new("sips");
        cmd.args(["-s", "format", fmt]);
        if fmt == "jpeg" {
            cmd.args(["-s", "formatOptions", "95"]);
        }
        cmd.arg(src).arg("--out").arg(tmp);
        return cmd;
    }
    if heic && target_ext != ".tif" && which("heif-convert") {
        let mut cmd = Command::new("heif-convert");
        cmd.args(["-q", "95"]).arg(src).arg(tmp);
        return cmd;
    }
    ffmpeg_image_command(src, tmp, target_ext)
}

/// ffmpeg still conversion: the fallback when sips cannot decode a file.
pub fn ffmpeg_image_command(src: &Path, tmp: &Path, target_ext: &str) -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(src);
    if target_ext == ".jpg" {
        cmd.args(["-q:v", "2"]);
    }
    cmd.args(["-frames:v", "1", "-update", "1"]).arg(tmp);
    cmd
}

fn run_tool(mut cmd: Command) -> Result<()> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd
        .output()
        .with_context(|| format!("{name} not found (run `frameferry doctor`)"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        // sips ends with a "Try 'sips --help'" hint; report the line before it
        let line = err
            .lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty() && !l.contains("--help"))
            .unwrap_or("failed");
        bail!("{name}: {line}");
    }
    Ok(())
}

fn copy_times(src: &Path, dst: &Path) -> Result<()> {
    let modified = std::fs::metadata(src)?.modified()?;
    File::options()
        .write(true)
        .open(dst)?
        .set_modified(modified)?;
    Ok(())
}

/// exiftool arguments that copy EXIF/GPS/XMP/QuickTime tags from `src` onto `dst`.
/// Orientation/rotation are left to the converter, which already applied them.
pub fn exiftool_command(src: &Path, dst: &Path) -> Command {
    let mut cmd = Command::new("exiftool");
    cmd.args([
        "-q",
        "-q",
        "-m",
        "-P",
        "-overwrite_original",
        "-api",
        "LargeFileSupport=1",
        "-tagsFromFile",
    ])
    .arg(src)
    .args([
        "-all:all",
        "--Orientation",
        "--Rotation",
        "--ThumbnailImage",
    ])
    .arg(dst);
    cmd
}

/// Best-effort metadata copy; returns a warning instead of failing the file.
fn copy_metadata(src: &Path, dst: &Path) -> Option<String> {
    run_tool(exiftool_command(src, dst))
        .err()
        .map(|e| format!("metadata not copied: {e:#}"))
}

fn run_job(job: &Job, opts: &Options, exiftool: bool) -> Result<Option<String>> {
    let parent = job.dst.parent().context("bad destination")?;
    std::fs::create_dir_all(parent)?;
    let stem = job.dst.file_stem().unwrap_or_default().to_string_lossy();
    let ext = job
        .dst
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let tmp = parent.join(format!(".{stem}.part{ext}"));
    let result = (|| {
        let mut notes: Vec<String> = vec![];
        match job.kind {
            Kind::Copy => {
                std::fs::copy(&job.src, &tmp)?;
            }
            Kind::Image => {
                let cmd = image_command(&job.src, &tmp, &ext);
                let via_sips = cmd.get_program() == "sips";
                if let Err(e) = run_tool(cmd) {
                    // sips cannot read every TIFF/PNG variant (e.g. YCbCr TIFFs); ffmpeg can
                    if !via_sips {
                        return Err(e);
                    }
                    run_tool(ffmpeg_image_command(&job.src, &tmp, &ext))
                        .map_err(|f| anyhow::anyhow!("{e:#}; ffmpeg fallback: {f:#}"))?;
                }
            }
            Kind::Video => {
                let info = probe(&job.src)?;
                if info.dolby_vision {
                    notes.push(dolby_vision_note(&info, opts.keep_hdr));
                }
                run_tool(video_command(&job.src, &tmp, &info, opts))?
            }
        }
        if job.kind != Kind::Copy && opts.metadata && exiftool {
            notes.extend(copy_metadata(&job.src, &tmp));
        }
        copy_times(&job.src, &tmp)?;
        std::fs::rename(&tmp, &job.dst)?;
        Ok((!notes.is_empty()).then(|| notes.join("; ")))
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

pub fn load_manifest(out_dir: &Path) -> Map<String, Value> {
    std::fs::read(out_dir.join(MANIFEST))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_manifest(out_dir: &Path, m: &Map<String, Value>) -> Result<()> {
    let path = out_dir.join(MANIFEST);
    std::fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(m)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Progress events emitted while converting.
#[derive(Debug, Clone)]
pub enum Event {
    Done {
        src: PathBuf,
        dst: PathBuf,
        warning: Option<String>,
        finished: usize,
        total: usize,
    },
    Failed {
        src: PathBuf,
        error: String,
        finished: usize,
        total: usize,
    },
}

/// Print one line per file (used by the CLI when stderr is not a terminal).
pub fn print_event(e: Event) {
    match e {
        Event::Done {
            dst,
            warning,
            finished,
            total,
            ..
        } => {
            eprintln!(
                "[{finished}/{total}] {}",
                dst.file_name().unwrap_or_default().to_string_lossy()
            );
            if let Some(w) = warning {
                eprintln!("  warning: {w}");
            }
        }
        Event::Failed { src, error, .. } => eprintln!("FAILED {}: {error}", src.display()),
    }
}

pub fn run(jobs: Vec<Job>, opts: &Options, on_event: &(dyn Fn(Event) + Sync)) -> Result<Report> {
    let started = Instant::now();
    let mut report = Report::default();
    let manifest = load_manifest(&opts.out_dir);
    let mut todo = vec![];
    for job in jobs {
        let done = manifest
            .get(&job.key)
            .and_then(Value::as_str)
            .is_some_and(|p| opts.out_dir.join(p).exists());
        if done && !opts.force {
            report.files.push(FileResult {
                src: job.src.clone(),
                dst: job.dst,
                kind: job.kind,
                outcome: Outcome::Skipped,
                error: None,
                warning: None,
                seconds: 0.0,
            });
            report.skipped.push(job.src);
        } else {
            todo.push(job);
        }
    }
    let exiftool = opts.metadata && which("exiftool");
    if opts.metadata && !exiftool && todo.iter().any(|j| j.kind != Kind::Copy) {
        report.warnings.push(
            "exiftool not found: GPS/camera metadata may be incomplete on converted files \
             (install exiftool; see `frameferry doctor`)"
                .into(),
        );
    }
    if opts.dry_run {
        for j in todo {
            report.files.push(FileResult {
                src: j.src,
                dst: j.dst,
                kind: j.kind,
                outcome: Outcome::Planned,
                error: None,
                warning: None,
                seconds: 0.0,
            });
        }
        report.seconds = started.elapsed().as_secs_f64();
        return Ok(report);
    }
    let total = todo.len();
    let queue = Mutex::new(todo.into_iter());
    let state = Mutex::new((report, manifest));
    std::thread::scope(|s| {
        for _ in 0..opts.jobs.clamp(1, 64) {
            s.spawn(|| loop {
                let Some(job) = queue.lock().unwrap().next() else {
                    break;
                };
                let t = Instant::now();
                let res = run_job(&job, opts, exiftool);
                let seconds = t.elapsed().as_secs_f64();
                let mut guard = state.lock().unwrap();
                let (report, manifest) = &mut *guard;
                let mut entry = FileResult {
                    src: job.src.clone(),
                    dst: job.dst.clone(),
                    kind: job.kind,
                    outcome: Outcome::Converted,
                    error: None,
                    warning: None,
                    seconds,
                };
                let event = match res {
                    Ok(warning) => {
                        let rel = job.dst.strip_prefix(&opts.out_dir).unwrap_or(&job.dst);
                        manifest.insert(job.key.clone(), Value::from(rel.to_string_lossy()));
                        report.done.push(job.dst.clone());
                        if let Err(e) = save_manifest(&opts.out_dir, manifest) {
                            eprintln!("warning: could not save manifest: {e}");
                        }
                        entry.warning.clone_from(&warning);
                        Event::Done {
                            src: job.src,
                            dst: job.dst,
                            warning,
                            finished: report.done.len() + report.failed.len(),
                            total,
                        }
                    }
                    Err(e) => {
                        let error = format!("{e:#}");
                        report.failed.push((job.src.clone(), error.clone()));
                        entry.outcome = Outcome::Failed;
                        entry.error = Some(error.clone());
                        Event::Failed {
                            src: job.src,
                            error,
                            finished: report.done.len() + report.failed.len(),
                            total,
                        }
                    }
                };
                report.files.push(entry);
                drop(guard);
                on_event(event);
            });
        }
    });
    let mut report = state.into_inner().unwrap().0;
    report.seconds = started.elapsed().as_secs_f64();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presets::get;

    fn opts(preset: &str, out: &Path, layout: Layout) -> Options {
        Options {
            layout,
            jobs: 1,
            ..Options::new(get(preset).unwrap(), out.into())
        }
    }

    #[test]
    fn targets() {
        let cases = [
            ("editor", "a.HEIC", ".jpg", Kind::Image),
            ("editor", "a.jpeg", ".jpeg", Kind::Copy),
            ("editor", "a.DNG", ".DNG", Kind::Copy),
            ("editor", "a.MOV", ".mp4", Kind::Video),
            ("prores", "a.heic", ".tif", Kind::Image),
            ("dnxhr", "a.mp4", ".mov", Kind::Video),
            ("dnxhr", "a.png", ".png", Kind::Copy),
            ("original", "a.MOV", ".MOV", Kind::Copy),
            ("original", "a.HEIC", ".HEIC", Kind::Copy),
        ];
        for (preset, src, ext, kind) in cases {
            assert_eq!(
                target(Path::new(src), get(preset).unwrap()).unwrap(),
                (ext.to_string(), kind),
                "{preset} {src}"
            );
        }
        assert!(target(Path::new("a.txt"), get("editor").unwrap()).is_err());
    }

    #[test]
    fn video_command_tonemaps() {
        let out = Path::new("/o");
        let mut o = opts("editor", out, Layout::Flat);
        let info = VideoInfo {
            hdr: true,
            fps: Rate(30, 1),
            ..Default::default()
        };
        let args = |c: Command| {
            c.get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let a = args(video_command(
            Path::new("in.mov"),
            Path::new("o.mp4"),
            &info,
            &o,
        ));
        let vf = &a[a.iter().position(|x| x == "-vf").unwrap() + 1];
        assert!(
            vf.starts_with(tonemap_filter())
                && a.contains(&"cfr".into())
                && a.iter().any(|x| x.contains("faststart"))
        );
        o.keep_hdr = true;
        let a = args(video_command(
            Path::new("in.mov"),
            Path::new("o.mp4"),
            &info,
            &o,
        ));
        assert!(!a.iter().any(|x| x.contains(tonemap_filter())) && a.contains(&"bt2020".into()));
    }

    #[test]
    fn plan_layouts_and_collisions() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        let a = src.join("a/IMG_1.HEIC");
        let b = src.join("b/IMG_1.HEIC");
        for (p, data) in [(&a, "1"), (&b, "2")] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, data).unwrap();
        }
        let out = d.path().join("out");
        let files = vec![a, b];
        let jobs = plan(&files, &src, &opts("editor", &out, Layout::Flat)).unwrap();
        assert_eq!(jobs[0].dst, out.join("IMG_1.jpg"));
        assert_eq!(jobs[1].dst, out.join("IMG_1_1.jpg"));
        assert_ne!(jobs[0].key, jobs[1].key);
        let jobs = plan(&files, &src, &opts("editor", &out, Layout::Mirror)).unwrap();
        assert_eq!(jobs[1].dst, out.join("b/IMG_1.jpg"));
    }

    #[test]
    fn slomo_rates() {
        let hi = VideoInfo {
            fps: Rate(240, 1),
            ..Default::default()
        };
        let lo = VideoInfo::default();
        assert_eq!(output_rate(&hi, SlowMo::Keep), (Rate(240, 1), None));
        assert_eq!(output_rate(&hi, SlowMo::Slow), (Rate(30, 1), Some(8.0)));
        assert_eq!(output_rate(&hi, SlowMo::Realtime), (Rate(60, 1), None));
        assert_eq!(output_rate(&lo, SlowMo::Slow), (Rate(30, 1), None));
        let mut o = opts("editor", Path::new("/o"), Layout::Flat);
        o.slomo = SlowMo::Slow;
        let a: Vec<String> = video_command(Path::new("i.mov"), Path::new("o.mp4"), &hi, &o)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(a.iter().any(|x| x.contains("setpts=8.000000*PTS")));
        assert!(!a.iter().any(|x| x == "0:a:0?" || x == "aac"));
    }

    #[test]
    fn exiftool_keeps_orientation_from_converter() {
        let a: Vec<String> = exiftool_command(Path::new("s.HEIC"), Path::new("d.jpg"))
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(a.contains(&"-tagsFromFile".into()) && a.contains(&"--Orientation".into()));
        assert_eq!(a.last().unwrap(), "d.jpg");
    }
}
