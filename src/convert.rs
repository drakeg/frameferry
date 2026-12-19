//! Plan and run conversions, with a manifest so repeat runs only do new files.

use crate::presets::Preset;
use crate::probe::{probe, VideoInfo};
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

/// RAW and animations go through untouched.
const COPY_IMAGE_EXTS: &[&str] = &["dng", "gif"];
const TONEMAP: &str = "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,\
                       tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv";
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

pub struct Options {
    pub preset: &'static Preset,
    pub out_dir: PathBuf,
    pub layout: Layout,
    pub keep_hdr: bool,
    pub jobs: usize,
    pub dry_run: bool,
    pub force: bool,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub kind: Kind,
    pub key: String,
}

#[derive(Debug, Default)]
pub struct Report {
    pub done: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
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

pub fn video_command(src: &Path, tmp: &Path, info: &VideoInfo, opts: &Options) -> Command {
    let p = opts.preset;
    let mut filters = vec![];
    if info.hdr && !opts.keep_hdr {
        filters.push(TONEMAP);
    }
    filters.push("scale=trunc(iw/2)*2:trunc(ih/2)*2");
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(src);
    cmd.args(["-map", "0:v:0", "-map", "0:a:0?", "-vf", &filters.join(",")]);
    cmd.args(["-fps_mode", "cfr", "-r", &info.fps.to_string()])
        .args(p.video_args);
    if let Some(fmt) = p.pix_fmt {
        cmd.args(["-pix_fmt", fmt]);
    }
    if info.hdr && opts.keep_hdr {
        cmd.args(["-color_primaries", "bt2020", "-colorspace", "bt2020nc"]);
    }
    cmd.args(p.audio_args)
        .args(["-map_metadata", "0"])
        .args(p.container_args);
    cmd.args(["-f", if p.video_ext == ".mp4" { "mp4" } else { "mov" }])
        .arg(tmp);
    cmd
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
        bail!("{name}: {}", err.lines().last().unwrap_or("failed"));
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

fn run_job(job: &Job, opts: &Options) -> Result<()> {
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
        match job.kind {
            Kind::Copy => {
                std::fs::copy(&job.src, &tmp)?;
            }
            Kind::Image => run_tool(image_command(&job.src, &tmp, &ext))?,
            Kind::Video => run_tool(video_command(&job.src, &tmp, &probe(&job.src)?, opts))?,
        }
        copy_times(&job.src, &tmp)?;
        std::fs::rename(&tmp, &job.dst)?;
        Ok(())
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

/// Print progress to the terminal (used by the CLI).
pub fn print_event(e: Event) {
    match e {
        Event::Done {
            dst,
            finished,
            total,
            ..
        } => {
            println!(
                "[{finished}/{total}] {}",
                dst.file_name().unwrap_or_default().to_string_lossy()
            )
        }
        Event::Failed { src, error, .. } => eprintln!("FAILED {}: {error}", src.display()),
    }
}

pub fn run(jobs: Vec<Job>, opts: &Options, on_event: &(dyn Fn(Event) + Sync)) -> Result<Report> {
    let mut report = Report::default();
    let manifest = load_manifest(&opts.out_dir);
    let mut todo = vec![];
    for job in jobs {
        let done = manifest
            .get(&job.key)
            .and_then(Value::as_str)
            .is_some_and(|p| opts.out_dir.join(p).exists());
        if done && !opts.force {
            report.skipped.push(job.src);
        } else {
            todo.push(job);
        }
    }
    if opts.dry_run {
        for j in &todo {
            println!("[{:?}] {} -> {}", j.kind, j.src.display(), j.dst.display());
        }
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
                let res = run_job(&job, opts);
                let mut guard = state.lock().unwrap();
                let (report, manifest) = &mut *guard;
                match res {
                    Ok(()) => {
                        let rel = job.dst.strip_prefix(&opts.out_dir).unwrap_or(&job.dst);
                        manifest.insert(job.key.clone(), Value::from(rel.to_string_lossy()));
                        report.done.push(job.dst.clone());
                        if let Err(e) = save_manifest(&opts.out_dir, manifest) {
                            eprintln!("warning: could not save manifest: {e}");
                        }
                        let finished = report.done.len() + report.failed.len();
                        on_event(Event::Done {
                            src: job.src.clone(),
                            dst: job.dst.clone(),
                            finished,
                            total,
                        });
                    }
                    Err(e) => {
                        let error = format!("{e:#}");
                        report.failed.push((job.src.clone(), error.clone()));
                        let finished = report.done.len() + report.failed.len();
                        on_event(Event::Failed {
                            src: job.src.clone(),
                            error,
                            finished,
                            total,
                        });
                    }
                }
            });
        }
    });
    Ok(state.into_inner().unwrap().0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presets::get;
    use crate::probe::Rate;

    fn opts(preset: &str, out: &Path, layout: Layout) -> Options {
        Options {
            preset: get(preset).unwrap(),
            out_dir: out.into(),
            layout,
            keep_hdr: false,
            jobs: 1,
            dry_run: false,
            force: false,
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
            vf.contains("tonemap") && a.contains(&"cfr".into()) && a.contains(&"+faststart".into())
        );
        o.keep_hdr = true;
        let a = args(video_command(
            Path::new("in.mov"),
            Path::new("o.mp4"),
            &info,
            &o,
        ));
        assert!(!a.iter().any(|x| x.contains("tonemap")) && a.contains(&"bt2020".into()));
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
}
