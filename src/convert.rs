//! Plan and run conversions, with a manifest so repeat runs only do new files.

use crate::disk::{free_space, Space};
use crate::edit::{Join, Template, Trim, Values};
use crate::encoder::Encoder;
use crate::presets::{Frame, Preset};
use crate::probe::{probe, Rate, VideoInfo};
use crate::sources::{ext_of, is_heic, is_raw, is_stream, media_kind, which, MediaKind};
use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    /// Also write a small H.264 proxy of every video into a `Proxy` folder next to it.
    pub proxies: bool,
    /// Encoder for the H.264 presets.
    pub encoder: Encoder,
    /// Compare SHA-256 checksums of plain copies with their originals, including earlier copies.
    pub verify: bool,
    /// Parts of videos to keep, by source path.
    pub trims: HashMap<PathBuf, Trim>,
    /// Videos to write as one file each; their clips are not converted separately.
    pub joins: Vec<Join>,
    /// Output names; `None` keeps the original names.
    pub names: Option<Template>,
    /// Set to stop: the running conversions are killed and nothing new starts.
    pub cancel: Option<Arc<AtomicBool>>,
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
            proxies: false,
            encoder: Encoder::Software,
            verify: false,
            trims: HashMap::new(),
            joins: vec![],
            names: None,
            cancel: None,
        }
    }

    fn trim(&self, src: &Path) -> Trim {
        self.trims.get(src).copied().unwrap_or_default()
    }

    fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    /// For joined clips, the first one.
    pub src: PathBuf,
    /// All clips of a joined video in order; empty otherwise.
    pub parts: Vec<PathBuf>,
    pub dst: PathBuf,
    pub kind: Kind,
    pub key: String,
}

impl Job {
    /// Every file this job reads.
    pub fn sources(&self) -> &[PathBuf] {
        if self.parts.is_empty() {
            std::slice::from_ref(&self.src)
        } else {
            &self.parts
        }
    }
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
    /// The clips of a joined video.
    pub parts: Vec<PathBuf>,
    pub dst: PathBuf,
    pub kind: Kind,
    pub outcome: Outcome,
    pub error: Option<String>,
    pub warning: Option<String>,
    pub proxy: Option<PathBuf>,
    /// Checksum shared by the original and its copy (`verify` only).
    pub sha256: Option<String>,
    pub seconds: f64,
}

/// Version of every JSON document FrameFerry prints. Goes up only when a field is removed, renamed
/// or changes its meaning (docs/cli.md); new fields don't change it.
pub const JSON_SCHEMA: u32 = 1;

#[derive(Debug, Default)]
pub struct Report {
    pub done: Vec<PathBuf>,
    pub skipped: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub files: Vec<FileResult>,
    pub warnings: Vec<String>,
    pub cancelled: bool,
    pub seconds: f64,
}

impl Report {
    /// Copies proven identical to their originals.
    pub fn verified(&self) -> usize {
        self.files.iter().filter(|f| f.sha256.is_some()).count()
    }

    /// Machine-readable report (`--json`).
    pub fn to_json(&self, opts: &Options) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|f| {
                let trim = opts.trims.get(&f.src).filter(|_| f.parts.is_empty());
                let joined: Vec<_> = f.parts.iter().map(|p| p.to_string_lossy()).collect();
                serde_json::json!({
                    "src": f.src.to_string_lossy(),
                    "joined": joined,
                    "trim": trim.map(|t| serde_json::json!({"start": t.start, "end": t.end})),
                    "dst": f.dst.to_string_lossy(),
                    "kind": format!("{:?}", f.kind).to_lowercase(),
                    "status": format!("{:?}", f.outcome).to_lowercase(),
                    "error": f.error,
                    "warning": f.warning,
                    "proxy": f.proxy.as_ref().map(|p| p.to_string_lossy()),
                    "verified": f.sha256.is_some(),
                    "sha256": f.sha256,
                    "seconds": (f.seconds * 1000.0).round() / 1000.0,
                })
            })
            .collect();
        serde_json::json!({
            "schema": JSON_SCHEMA,
            "frameferry": env!("CARGO_PKG_VERSION"),
            "preset": opts.preset.name,
            "out": opts.out_dir.to_string_lossy(),
            "dry_run": opts.dry_run,
            "seconds": (self.seconds * 1000.0).round() / 1000.0,
            "summary": {
                "converted": self.done.len(),
                "skipped": self.skipped.len(),
                "failed": self.failed.len(),
                "verified": self.verified(),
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
        // RAW and animations go through untouched
        Some(_) if is_raw(src) || ext == "gif" => Ok((original, Kind::Copy)),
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

/// Manifest entry that records which source produced an output file.
fn owner_key(rel: &Path) -> String {
    format!("out:{}", rel.to_string_lossy())
}

fn owns(manifest: &Map<String, Value>, out_dir: &Path, dst: &Path, key: &str) -> bool {
    let rel = dst.strip_prefix(out_dir).unwrap_or(dst);
    match manifest.get(&owner_key(rel)).and_then(Value::as_str) {
        Some(k) => k == key,
        // manifests written before 0.3 only map source -> output
        None => manifest.get(key).and_then(Value::as_str) == Some(&*rel.to_string_lossy()),
    }
}

/// Leave out files FrameFerry itself wrote to `out_dir`, so converting into (or below) the source
/// folder doesn't convert the results again on the next run.
pub fn without_outputs(files: Vec<PathBuf>, out_dir: &Path) -> Vec<PathBuf> {
    let made: HashSet<PathBuf> = load_manifest(out_dir)
        .iter()
        .filter_map(|(k, v)| match k.strip_prefix("out:") {
            Some(rel) => Some(rel),
            None => v.as_str(),
        })
        .filter_map(|rel| out_dir.join(rel).canonicalize().ok())
        .collect();
    if made.is_empty() {
        return files;
    }
    files
        .into_iter()
        .filter(|f| !f.canonicalize().is_ok_and(|c| made.contains(&c)))
        .collect()
}

/// Manifest identity of one clip with its trim. Untrimmed files keep the key of earlier versions.
fn clip_key(src: &Path, opts: &Options) -> Result<String> {
    let trim = opts.trim(src);
    let print = fingerprint(src)?;
    Ok(if trim.is_empty() {
        print
    } else {
        format!("{print}#{}", trim.key())
    })
}

/// Extension, kind of work, base name and manifest key for a joined video.
fn plan_join(join: &Join, opts: &Options) -> Result<(String, Kind, String, String)> {
    let p = opts.preset;
    if p.copy_video {
        bail!(
            "the {} preset copies files unchanged, so it can't join clips; pick another preset",
            p.name
        );
    }
    let mut h = Sha256::new();
    for clip in &join.clips {
        if media_kind(clip) != Some(MediaKind::Video) {
            bail!("only videos can be joined: {}", clip.display());
        }
        h.update(clip_key(clip, opts)?);
        h.update("\n");
    }
    let id: String = h
        .finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((
        p.video_ext.into(),
        Kind::Video,
        crate::edit::clean_name(&join.name),
        format!("{}:join:{id}", p.name),
    ))
}

/// Decide every output path. Never picks a source file or a file FrameFerry didn't make from the
/// same source: those get a `_1`, `_2`, ... name instead (or the next number of a `{n}` template).
pub fn plan(files: &[PathBuf], root: &Path, opts: &Options) -> Result<Vec<Job>> {
    let manifest = load_manifest(&opts.out_dir);
    let sources: HashSet<PathBuf> = files.iter().filter_map(|f| f.canonicalize().ok()).collect();
    let joined: HashMap<&PathBuf, (&Join, usize)> = opts
        .joins
        .iter()
        .flat_map(|j| j.clips.iter().enumerate().map(move |(i, c)| (c, (j, i))))
        .collect();
    // lower-cased: macOS file systems usually ignore case
    let mut taken: HashSet<String> = HashSet::new();
    let mut jobs = Vec::with_capacity(files.len());
    let mut counter = 1;
    for src in files {
        let join = joined.get(src);
        if join.is_some_and(|(_, i)| *i > 0) {
            continue; // part of the video planned at its first clip
        }
        let (ext, kind, stem, key) = match join {
            Some((j, _)) => plan_join(j, opts)?,
            None => {
                let (ext, mut kind) = target(src, opts.preset)?;
                if !opts.trim(src).is_empty() {
                    if media_kind(src) != Some(MediaKind::Video) {
                        bail!("only videos can be trimmed: {}", src.display());
                    }
                    kind = Kind::Video;
                }
                let stem = src.file_stem().unwrap_or_default().to_string_lossy();
                let key = format!("{}:{}", opts.preset.name, clip_key(src, opts)?);
                (ext, kind, stem.into_owned(), key)
            }
        };
        let parts = join.map(|(j, _)| j.clips.clone()).unwrap_or_default();
        let counts = opts.names.as_ref().is_some_and(Template::has_counter);
        if counts && !opts.force {
            // keep the number a file got in an earlier run
            let made = manifest.get(&key).and_then(Value::as_str);
            if let Some(dst) = made.map(|p| opts.out_dir.join(p)).filter(|p| p.exists()) {
                taken.insert(dst.to_string_lossy().to_lowercase());
                jobs.push(Job {
                    src: src.clone(),
                    parts,
                    dst,
                    kind,
                    key,
                });
                continue;
            }
        }
        let folder = dest_dir(src, root, opts)?;
        let modified: chrono::DateTime<chrono::Local> = std::fs::metadata(src)?.modified()?.into();
        let values = Values {
            name: &stem,
            taken: modified.naive_local(),
            preset: opts.preset.name,
        };
        let here = src.canonicalize().ok();
        let mut n = 0;
        let dst = loop {
            let name = match &opts.names {
                Some(t) => t.render(&values, counter),
                None => stem.clone(),
            };
            counter += 1;
            let dst = folder.join(if n == 0 || counts {
                format!("{name}{ext}")
            } else {
                format!("{name}_{n}{ext}")
            });
            n += 1;
            let low = dst.to_string_lossy().to_lowercase();
            if taken.contains(&low) {
                continue;
            }
            if dst.symlink_metadata().is_ok() {
                let real = dst.canonicalize().ok();
                // a plain copy onto itself is already where it belongs (run() skips it)
                let in_place = kind == Kind::Copy && real.is_some() && real == here;
                let is_source = real.is_some_and(|r| sources.contains(&r));
                if !in_place && (is_source || !owns(&manifest, &opts.out_dir, &dst, &key)) {
                    continue;
                }
            }
            taken.insert(low);
            break dst;
        };
        jobs.push(Job {
            src: src.clone(),
            parts,
            dst,
            kind,
            key,
        });
    }
    Ok(jobs)
}

/// Output frame rate and, for baked-in slow motion, the PTS stretch factor.
pub fn output_rate(info: &VideoInfo, slomo: SlowMo, max_fps: Option<u32>) -> (Rate, Option<f64>) {
    if info.fps.as_f64() <= HIGH_FPS {
        return (info.fps, None);
    }
    match slomo {
        SlowMo::Keep => match max_fps {
            Some(m) if info.fps.as_f64() > f64::from(m) => (Rate(m, 1), None),
            _ => (info.fps, None),
        },
        SlowMo::Slow => (Rate(30, 1), Some(info.fps.as_f64() / 30.0)),
        SlowMo::Realtime => (Rate(60, 1), None),
    }
}

/// Probe a clip, with the length that is left after trimming it.
fn probe_clip(src: &Path, opts: &Options) -> Result<VideoInfo> {
    let mut info = probe(src)?;
    info.duration = opts.trim(src).apply(info.duration)?;
    Ok(info)
}

/// Input options that read only the wanted part, then the input itself.
fn add_input(cmd: &mut Command, src: &Path, opts: &Options) {
    let trim = opts.trim(src);
    if trim.start > 0.0 {
        cmd.args(["-ss", &format!("{:.3}", trim.start)]);
    }
    if let Some(end) = trim.end {
        cmd.args(["-t", &format!("{:.3}", end - trim.start)]);
    }
    cmd.arg("-i").arg(src);
}

/// Filters that trim after decoding, for files that can't be trimmed exactly while reading:
/// one for the picture, one for the sound.
fn late_trim(src: &Path, opts: &Options) -> Option<[String; 2]> {
    let trim = opts.trim(src);
    if trim.is_empty() || !is_stream(src) {
        return None;
    }
    let end = trim
        .end
        .map_or_else(String::new, |e| format!(":end={e:.3}"));
    let range = format!("start={:.3}{end}", trim.start);
    Some([
        format!("trim={range},setpts=PTS-STARTPTS"),
        format!("atrim={range},asetpts=PTS-STARTPTS"),
    ])
}

/// Like `add_input`, for files that are decoded: leaves the trimming to `late_trim` if needed.
fn add_decoded(cmd: &mut Command, src: &Path, opts: &Options) {
    if late_trim(src, opts).is_some() {
        cmd.arg("-i").arg(src);
    } else {
        add_input(cmd, src, opts);
    }
}

fn ffmpeg_tracked() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
        .args(["-nostats", "-progress", "pipe:1"]);
    cmd
}

/// The encoder to use for this preset: 10-bit HDR can't go through the 8-bit hardware path.
fn usable(encoder: Encoder, p: &Preset, hdr_out: bool) -> Encoder {
    if uses_x264(p) && !hdr_out {
        encoder
    } else {
        Encoder::Software
    }
}

/// Everything after the inputs and filters: rate, codecs, colors, container and output file.
fn add_output(
    cmd: &mut Command,
    tmp: &Path,
    p: &Preset,
    fps: Rate,
    hw: Encoder,
    hdr: bool,
    audio: bool,
) {
    cmd.args(["-fps_mode", "cfr", "-r", &fps.to_string()])
        .args(hw.video_args().unwrap_or(p.video_args));
    if let Some(fmt) = p.pix_fmt.filter(|_| hw.filter().is_none()) {
        cmd.args(["-pix_fmt", fmt]);
    }
    if hdr {
        cmd.args(["-color_primaries", "bt2020", "-colorspace", "bt2020nc"]);
    }
    if audio {
        cmd.args(p.audio_args);
    }
    cmd.args(["-map_metadata", "0"]).args(p.container_args);
    cmd.args(["-f", if p.video_ext == ".mp4" { "mp4" } else { "mov" }])
        .arg(tmp);
}

/// `encoder` must be a resolved one; it only applies to presets that use libx264.
pub fn video_command(
    src: &Path,
    tmp: &Path,
    info: &VideoInfo,
    opts: &Options,
    encoder: Encoder,
) -> Command {
    let p = opts.preset;
    let hdr = info.hdr && opts.keep_hdr;
    let hw = usable(encoder, p, hdr);
    let (fps, stretch) = output_rate(info, opts.slomo, p.max_fps);
    let mut filters = info.cleanup();
    let late = late_trim(src, opts);
    if let Some([picture, _]) = &late {
        filters.insert(0, picture.clone());
    }
    if info.hdr && !opts.keep_hdr {
        filters.push(tonemap_filter().into());
    }
    if let Some(f) = stretch {
        filters.push(format!("setpts={f:.6}*PTS"));
    }
    filters.push(p.frame.filter());
    if let Some(f) = hw.filter() {
        filters.push(f.into());
    }
    let mut cmd = ffmpeg_tracked();
    cmd.args(hw.input_args());
    add_decoded(&mut cmd, src, opts);
    cmd.args(["-map", &format!("0:{}", info.index)]);
    if stretch.is_none() {
        cmd.args(["-map", "0:a:0?"]);
        if let Some([_, sound]) = late.filter(|_| info.has_audio) {
            cmd.args(["-af", &sound]);
        }
    }
    cmd.args(["-vf", &filters.join(",")]);
    add_output(&mut cmd, tmp, p, fps, hw, hdr, stretch.is_none());
    cmd
}

/// Cut a clip without re-encoding (`original` preset): the picture and sound stay identical.
fn cut_command(src: &Path, tmp: &Path, opts: &Options) -> Command {
    let mut cmd = ffmpeg_tracked();
    add_input(&mut cmd, src, opts);
    cmd.args(["-map", "0:v", "-map", "0:a?", "-c", "copy"])
        .args(["-map_metadata", "0", "-strict", "unofficial"]); // keeps the Dolby Vision record
                                                                // only these containers know the option; ffmpeg refuses it for camcorder and WebM files
    if matches!(ext_of(tmp).as_str(), "mov" | "mp4" | "m4v" | "3gp" | "3g2") {
        cmd.args(["-movflags", "use_metadata_tags"]);
    }
    cmd.arg(tmp);
    cmd
}

/// Highest frame rate of a joined video: one slo-mo clip shouldn't make the rest 240 fps.
const JOIN_FPS: f64 = 60.0;

/// One video out of several clips. The first clip sets the frame size; clips of another shape are
/// shown whole over a blurred copy of themselves. Clips without sound get silence.
pub fn join_command(
    clips: &[(PathBuf, VideoInfo)],
    tmp: &Path,
    opts: &Options,
    encoder: Encoder,
) -> Command {
    let p = opts.preset;
    // a mix of HDR and SDR has to become SDR
    let hdr = opts.keep_hdr && clips.iter().all(|(_, i)| i.hdr);
    let hw = usable(encoder, p, hdr);
    let rate = |i: &VideoInfo| output_rate(i, opts.slomo, p.max_fps);
    let mut fps = Rate(24000, 1001);
    for (_, i) in clips {
        let r = rate(i).0;
        let r = if r.as_f64() > JOIN_FPS {
            Rate(60, 1)
        } else {
            r
        };
        if r.as_f64() > fps.as_f64() {
            fps = r;
        }
    }
    let first = clips.first().map_or((0, 0), |(_, i)| i.display_size());
    let (w, h) = p.frame.size(first.0, first.1);
    let (w, h) = ((w & !1).max(2), (h & !1).max(2));
    let has_sound = |i: &VideoInfo| i.has_audio && rate(i).1.is_none();
    let audio = clips.iter().any(|(_, i)| has_sound(i));

    let mut cmd = ffmpeg_tracked();
    cmd.args(hw.input_args());
    let (mut graph, mut order) = (String::new(), String::new());
    for (n, (src, info)) in clips.iter().enumerate() {
        add_decoded(&mut cmd, src, opts);
        let late = late_trim(src, opts).map(|f| f.map(|f| f + ","));
        let [cut, cut_sound] = late.unwrap_or_default();
        let stretch = rate(info).1.unwrap_or(1.0);
        let (cw, ch) = info.display_size();
        // the same shape, give or take a rounded pixel
        let same_shape =
            (f64::from(cw) * f64::from(h) / (f64::from(ch) * f64::from(w)).max(1.0) - 1.0).abs()
                < 0.01;
        let fit = if same_shape {
            format!("scale={w}:{h},setsar=1")
        } else {
            Frame::Fill(w, h).filter()
        };
        let tonemap = if info.hdr && !hdr {
            format!("{},", tonemap_filter())
        } else {
            String::new()
        };
        let fmt = p.pix_fmt.unwrap_or("yuv420p");
        let clean: String = info.cleanup().iter().map(|f| format!("{f},")).collect();
        graph += &format!(
            "[{n}:{}]{cut}{clean}setpts={stretch:.6}*PTS,fps={fps},{tonemap}{fit},format={fmt}[v{n}];",
            info.index
        );
        order += &format!("[v{n}]");
        if audio {
            let sound = "aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo";
            graph += &if has_sound(info) {
                format!("[{n}:a:0]{cut_sound}aresample=48000,{sound}[a{n}];")
            } else {
                let seconds = info.duration.unwrap_or(0.1) * stretch;
                format!("anullsrc=r=48000:cl=stereo,atrim=duration={seconds:.3},{sound}[a{n}];")
            };
            order += &format!("[a{n}]");
        }
    }
    let sound = if audio { "[a]" } else { "" };
    let last = hw.filter().map_or("null", |f| f);
    graph += &format!(
        "{order}concat=n={}:v=1:a={}[j]{sound};[j]{last}[v]",
        clips.len(),
        u8::from(audio)
    );
    cmd.args(["-filter_complex", &graph, "-map", "[v]"]);
    if audio {
        cmd.args(["-map", "[a]"]);
    }
    add_output(&mut cmd, tmp, p, fps, hw, hdr, audio);
    cmd
}

pub fn uses_x264(p: &Preset) -> bool {
    p.video_args.contains(&"libx264")
}

/// Longest side of an edit proxy.
const PROXY_SIDE: u32 = 960;

/// `Proxy/<same name>.mp4` next to the full-size file.
pub fn proxy_path(master: &Path) -> PathBuf {
    let name = master.file_stem().unwrap_or_default().to_string_lossy();
    master
        .parent()
        .unwrap_or(Path::new(""))
        .join("Proxy")
        .join(format!("{name}.mp4"))
}

/// Small H.264 file with the same timing as `master`, with frequent keyframes for smooth scrubbing.
pub fn proxy_command(master: &Path, tmp: &Path, info: &VideoInfo) -> Command {
    let mut filters = info.cleanup();
    if info.hdr {
        filters.push(tonemap_filter().to_string());
    }
    filters.push(Frame::MaxSide(PROXY_SIDE).filter());
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
        .args(["-nostats", "-progress", "pipe:1", "-i"])
        .arg(master)
        .args(["-map", &format!("0:{}", info.index), "-map", "0:a:0?"])
        .args(["-vf", &filters.join(",")])
        .args(["-fps_mode", "cfr", "-r", &info.fps.to_string()])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "25"])
        .args(["-g", "15", "-pix_fmt", "yuv420p"])
        .args(["-c:a", "aac", "-b:a", "128k", "-ar", "48000"])
        .args(["-map_metadata", "0", "-movflags", "+faststart", "-f", "mp4"])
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
    let heic = is_heic(src);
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

/// Called with how much of a file is done, from 0 to 1.
type OnPart<'a> = &'a (dyn Fn(f32) + Sync);

/// Follow an ffmpeg command started with `-progress pipe:1` whose output lasts `seconds`.
struct Track<'a> {
    seconds: f64,
    on: OnPart<'a>,
}

impl<'a> Track<'a> {
    fn new(seconds: Option<f64>, on: OnPart<'a>) -> Option<Self> {
        seconds.map(|seconds| Self { seconds, on })
    }
}

/// Fraction done from one line of ffmpeg's `-progress` output.
fn parse_progress(line: &str, seconds: f64) -> Option<f32> {
    let us: f64 = line.trim().strip_prefix("out_time_us=")?.parse().ok()?;
    Some((us / 1e6 / seconds).clamp(0.0, 1.0) as f32)
}

fn run_tool(cmd: Command, opts: &Options) -> Result<()> {
    run_tracked(cmd, opts, None)
}

fn run_tracked(mut cmd: Command, opts: &Options, track: Option<Track>) -> Result<()> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(if track.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("{name} not found (run `frameferry doctor`)"))?;
    // read stderr on its own thread so a chatty tool can't fill the pipe and hang
    let mut pipe = child.stderr.take().context("no stderr")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        buf
    });
    let status = std::thread::scope(|s| {
        if let (Some(t), Some(out)) = (track, child.stdout.take()) {
            s.spawn(move || {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some(f) = parse_progress(&line, t.seconds) {
                        (t.on)(f);
                    }
                }
            });
        }
        if opts.cancel.is_none() {
            return Ok(child.wait()?);
        }
        loop {
            if let Some(s) = child.try_wait()? {
                return Ok(s);
            }
            if opts.cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                bail!("cancelled");
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    })?;
    let stderr = reader.join().unwrap_or_default();
    if !status.success() {
        let err = String::from_utf8_lossy(&stderr);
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
    // opened for reading: a copy of a read-only original is read-only too
    File::open(dst)?.set_modified(modified)?;
    Ok(())
}

/// Copies at least this big report progress while they run.
const BIG_COPY: u64 = 64 << 20;

/// `std::fs::copy` (instant clones where the disk supports them), reporting progress for big files.
fn copy_file(src: &Path, dst: &Path, on: OnPart) -> Result<()> {
    let size = std::fs::metadata(src)?.len();
    if size < BIG_COPY {
        std::fs::copy(src, dst)?;
        return Ok(());
    }
    std::thread::scope(|s| {
        let copy = s.spawn(|| std::fs::copy(src, dst));
        while !copy.is_finished() {
            std::thread::sleep(Duration::from_millis(50));
            if let Ok(m) = std::fs::metadata(dst) {
                on((m.len() as f64 / size as f64).min(1.0) as f32);
            }
        }
        copy.join()
            .unwrap_or_else(|_| Err(std::io::Error::other("copying stopped unexpectedly")))
    })?;
    Ok(())
}

/// SHA-256 of a whole file; stops early when the run is cancelled.
fn sha256_file(path: &Path, opts: &Options, on: OnPart) -> Result<String> {
    let mut f = File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let size = f.metadata()?.len().max(1);
    let mut h = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    let (mut read, mut told) = (0u64, 0);
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        read += n as u64;
        let percent = read * 100 / size;
        if percent > told {
            told = percent;
            on(percent.min(100) as f32 / 100.0);
        }
        if opts.cancelled() {
            bail!("cancelled");
        }
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The checksum both files share, or an error when their contents differ.
fn verify_copy(src: &Path, copy: &Path, opts: &Options, on: OnPart) -> Result<String> {
    let a = sha256_file(src, opts, &|f| on(f * 0.5))?;
    let b = sha256_file(copy, opts, &|f| on(0.5 + f * 0.5))?;
    if a != b {
        bail!(
            "checksums differ (original {}, copy {})",
            &a[..12],
            &b[..12]
        );
    }
    Ok(a)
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
fn copy_metadata(src: &Path, dst: &Path, opts: &Options) -> Option<String> {
    run_tool(exiftool_command(src, dst), opts)
        .err()
        .map(|e| format!("metadata not copied: {e:#}"))
}

/// What a finished file came with.
#[derive(Default)]
struct Made {
    note: Option<String>,
    sha256: Option<String>,
}

/// Convert, cut or join the clips of a video job into `tmp`.
fn make_video(
    job: &Job,
    tmp: &Path,
    opts: &Options,
    encoder: Encoder,
    on: OnPart,
    notes: &mut Vec<String>,
) -> Result<()> {
    let clips = job
        .sources()
        .iter()
        .map(|src| {
            let info = probe_clip(src, opts).with_context(|| {
                src.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
            Ok((src.clone(), info?))
        })
        .collect::<Result<Vec<_>>>()?;
    let (src, info) = clips.first().context("nothing to convert")?;
    if opts.preset.copy_video {
        notes.push(
            "cut without re-encoding: some editors show up to a few seconds before the chosen start"
                .into(),
        );
        return run_tracked(
            cut_command(src, tmp, opts),
            opts,
            Track::new(info.duration, on),
        );
    }
    let keep = opts.keep_hdr && clips.iter().all(|(_, i)| i.hdr);
    if let Some((_, dv)) = clips.iter().find(|(_, i)| i.dolby_vision) {
        notes.push(dolby_vision_note(dv, keep));
    }
    if opts.keep_hdr && !keep && clips.iter().any(|(_, i)| i.hdr) {
        notes.push("the clips mix HDR and SDR, so the joined video is SDR".into());
    }
    let seconds = clips.iter().try_fold(0.0, |sum, (_, i)| {
        let stretch = output_rate(i, opts.slomo, opts.preset.max_fps).1;
        i.duration.map(|d| sum + d * stretch.unwrap_or(1.0))
    });
    let command = |e: Encoder| {
        if job.parts.is_empty() {
            video_command(src, tmp, info, opts, e)
        } else {
            join_command(&clips, tmp, opts, e)
        }
    };
    if encoder != Encoder::Software && uses_x264(opts.preset) {
        match run_tracked(command(encoder), opts, Track::new(seconds, on)) {
            Ok(()) => return Ok(()),
            Err(e) if opts.cancelled() => return Err(e),
            Err(e) => notes.push(format!(
                "{} encoding failed ({e:#}); used software",
                encoder.name()
            )),
        }
    }
    run_tracked(command(Encoder::Software), opts, Track::new(seconds, on))
}

fn run_job(
    job: &Job,
    opts: &Options,
    exiftool: bool,
    encoder: Encoder,
    on: OnPart,
) -> Result<Made> {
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
        let mut sha256 = None;
        match job.kind {
            Kind::Copy => {
                let share = if opts.verify { 0.5 } else { 1.0 };
                copy_file(&job.src, &tmp, &|f| on(f * share))?;
                if opts.verify {
                    // written out first, so a disk that can't store the data fails here
                    File::open(&tmp)?.sync_all()?;
                    let sum = verify_copy(&job.src, &tmp, opts, &|f| on(0.5 + f * 0.5));
                    sha256 = Some(sum.context("the copy could not be verified")?);
                }
            }
            Kind::Image => {
                let cmd = image_command(&job.src, &tmp, &ext);
                let via_sips = cmd.get_program() == "sips";
                if let Err(e) = run_tool(cmd, opts) {
                    // sips cannot read every TIFF/PNG variant (e.g. YCbCr TIFFs); ffmpeg can
                    if !via_sips {
                        return Err(e);
                    }
                    run_tool(ffmpeg_image_command(&job.src, &tmp, &ext), opts)
                        .map_err(|f| anyhow::anyhow!("{e:#}; ffmpeg fallback: {f:#}"))?;
                }
            }
            Kind::Video => make_video(job, &tmp, opts, encoder, on, &mut notes)?,
        }
        if job.kind != Kind::Copy && opts.metadata && exiftool {
            notes.extend(copy_metadata(&job.src, &tmp, opts));
        }
        copy_times(&job.src, &tmp)?;
        std::fs::rename(&tmp, &job.dst)?;
        Ok(Made {
            note: (!notes.is_empty()).then(|| notes.join("; ")),
            sha256,
        })
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// Write the edit proxy for a finished video (atomically, like every other output).
fn make_proxy(master: &Path, proxy: &Path, opts: &Options, on: OnPart) -> Result<()> {
    let dir = proxy.parent().context("bad proxy path")?;
    std::fs::create_dir_all(dir)?;
    let stem = proxy.file_stem().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{stem}.part.mp4"));
    let result = (|| {
        let info = probe(master)?;
        let track = Track::new(info.duration, on);
        run_tracked(proxy_command(master, &tmp, &info), opts, track)?;
        copy_times(master, &tmp)?;
        std::fs::rename(&tmp, proxy)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// Full-size files that need a proxy, each paired with where it goes.
fn wanted_proxy(master: &Path, src: &Path, opts: &Options) -> Option<PathBuf> {
    (opts.proxies && media_kind(src) == Some(MediaKind::Video)).then(|| proxy_path(master))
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
    /// `src` is being worked on; `fraction` (0 to 1) stays 0 when it can't be measured.
    Progress {
        src: PathBuf,
        fraction: f32,
        total: usize,
    },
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
        Event::Progress { .. } => {}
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

/// Work left for one file.
struct Task {
    job: Job,
    /// False when the full-size file is already there.
    convert: bool,
    /// Check an earlier copy against its original.
    verify: bool,
    /// Proxy to make.
    proxy: Option<PathBuf>,
}

/// Sort the planned jobs into work left to do and files that are already finished.
fn split(
    jobs: Vec<Job>,
    opts: &Options,
    manifest: &Map<String, Value>,
) -> (Vec<Task>, Vec<FileResult>) {
    let (mut todo, mut finished) = (vec![], vec![]);
    for mut job in jobs {
        let made = manifest
            .get(&job.key)
            .and_then(Value::as_str)
            .map(|p| opts.out_dir.join(p))
            .filter(|p| p.exists());
        let in_place = job.src == job.dst || same_path(&job.src, &job.dst);
        let done = in_place || (made.is_some() && !opts.force);
        if done && !in_place {
            job.dst = made.unwrap_or(job.dst);
        }
        let proxy = wanted_proxy(&job.dst, &job.src, opts);
        let proxy_missing = proxy.as_ref().is_some_and(|p| !p.exists());
        let verify = done && !in_place && opts.verify && !opts.dry_run && job.kind == Kind::Copy;
        if done && !proxy_missing && !verify {
            finished.push(FileResult {
                src: job.src,
                parts: job.parts,
                dst: job.dst,
                kind: job.kind,
                outcome: Outcome::Skipped,
                error: None,
                warning: None,
                proxy,
                sha256: None,
                seconds: 0.0,
            });
        } else {
            todo.push(Task {
                job,
                convert: !done,
                verify,
                proxy: proxy.filter(|_| !done || proxy_missing),
            });
        }
    }
    (todo, finished)
}

/// Typical bits per pixel of a preset's video.
fn bits_per_pixel(p: &Preset) -> f64 {
    if uses_x264(p) {
        0.2
    } else {
        3.6 // ProRes 422 HQ and DNxHR HQ: about 220 Mbit/s for 1080p30
    }
}

/// Rough output size of one video, in bytes.
fn estimate_video(info: &VideoInfo, opts: &Options) -> u64 {
    let p = opts.preset;
    let (fps, stretch) = output_rate(info, opts.slomo, p.max_fps);
    let seconds = info.duration.unwrap_or(0.0) * stretch.unwrap_or(1.0);
    let (w, h) = p.frame.size(info.width, info.height);
    let audio = if uses_x264(p) { 256e3 } else { 1536e3 };
    let bits = f64::from(w) * f64::from(h) * fps.as_f64() * bits_per_pixel(p) + audio;
    (bits * seconds / 8.0) as u64
}

fn estimate_proxy(info: &VideoInfo) -> u64 {
    let (w, h) = Frame::MaxSide(PROXY_SIDE).size(info.width, info.height);
    let bits = f64::from(w) * f64::from(h) * info.fps.as_f64() * 0.12 + 128e3;
    (bits * info.duration.unwrap_or(0.0) / 8.0) as u64
}

/// How much bigger a converted still gets: HEIC and JPEG are far smaller than PNG or TIFF.
fn still_growth(src: &Path, target_ext: &str) -> u64 {
    let compressed = !matches!(ext_of(src).as_str(), "png" | "tif" | "tiff");
    match target_ext {
        "tif" | "tiff" if compressed => 20,
        "png" if compressed => 12,
        "jpg" if compressed => 3,
        "jpg" => 1,
        _ => 3,
    }
}

/// Space the jobs are likely to need and what the output disk has left; `None` if the disk can't
/// be queried. The needed amount is an estimate, and an upper bound when there is plenty of room.
pub fn check_space(jobs: &[Job], opts: &Options) -> Option<Space> {
    let free = free_space(&opts.out_dir)?;
    let (tasks, _) = split(jobs.to_vec(), opts, &load_manifest(&opts.out_dir));
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    let encodes = |t: &Task| t.convert && t.job.kind == Kind::Video && !opts.preset.copy_video;
    let mut fixed = 0u64;
    let mut videos = vec![];
    let mut most = 0u64;
    for t in &tasks {
        let src: u64 = t.job.sources().iter().map(|p| size(p)).sum();
        let ext = ext_of(&t.job.dst);
        match t.job.kind {
            _ if !t.convert => {}
            Kind::Copy => fixed = fixed.saturating_add(src),
            // a cut is never bigger than the clip
            Kind::Video if opts.preset.copy_video => fixed = fixed.saturating_add(src),
            Kind::Image => {
                fixed = fixed.saturating_add(src.saturating_mul(still_growth(&t.job.src, &ext)));
            }
            Kind::Video => {}
        }
        if encodes(t) || t.proxy.is_some() {
            videos.push(t);
            // far more than real footage grows by
            let times = if uses_x264(opts.preset) { 20 } else { 200 };
            most = most.saturating_add(src.saturating_mul(times));
        }
    }
    let bound = fixed.saturating_add(most);
    if videos.is_empty() || bound <= free {
        return Some(Space {
            needed: bound,
            free,
        });
    }
    // it might not fit: read every video's length and size for a better estimate
    let next = Mutex::new(videos.into_iter());
    let total = Mutex::new(fixed);
    std::thread::scope(|s| {
        for _ in 0..opts.jobs.clamp(1, 8) {
            s.spawn(|| loop {
                let Some(t) = next.lock().unwrap().next() else {
                    break;
                };
                if opts.cancelled() {
                    break;
                }
                let mut bytes = 0;
                for src in t.job.sources() {
                    let Ok(info) = probe_clip(src, opts) else {
                        continue; // reported when it fails to convert
                    };
                    if encodes(t) {
                        bytes += estimate_video(&info, opts);
                    }
                    if t.proxy.is_some() {
                        bytes += estimate_proxy(&info);
                    }
                }
                let mut total = total.lock().unwrap();
                *total = total.saturating_add(bytes);
            });
        }
    });
    Some(Space {
        needed: total.into_inner().unwrap(),
        free,
    })
}

/// Shared by the workers.
struct State {
    report: Report,
    manifest: Map<String, Value>,
    finished: usize,
}

pub fn run(jobs: Vec<Job>, opts: &Options, on_event: &(dyn Fn(Event) + Sync)) -> Result<Report> {
    let started = Instant::now();
    let mut report = Report::default();
    let manifest = load_manifest(&opts.out_dir);
    let (todo, finished) = split(jobs, opts, &manifest);
    report.skipped = finished.iter().map(|f| f.src.clone()).collect();
    report.files = finished;
    let exiftool = opts.metadata && which("exiftool");
    if opts.metadata && !exiftool && todo.iter().any(|t| t.convert && t.job.kind != Kind::Copy) {
        report.warnings.push(
            "exiftool not found: GPS/camera metadata may be incomplete on converted files \
             (install exiftool; see `frameferry doctor`)"
                .into(),
        );
    }
    if opts.dry_run {
        for t in todo {
            report.files.push(FileResult {
                src: t.job.src,
                parts: t.job.parts,
                dst: t.job.dst,
                kind: t.job.kind,
                outcome: Outcome::Planned,
                error: None,
                warning: None,
                proxy: t.proxy,
                sha256: None,
                seconds: 0.0,
            });
        }
        report.seconds = started.elapsed().as_secs_f64();
        return Ok(report);
    }
    let encodes = uses_x264(opts.preset) && todo.iter().any(|t| t.job.kind == Kind::Video);
    let (encoder, note) = if encodes {
        opts.encoder.resolve()
    } else {
        (Encoder::Software, None)
    };
    report.warnings.extend(note);
    let total = todo.len();
    let queue = Mutex::new(todo.into_iter());
    let state = Mutex::new(State {
        report,
        manifest,
        finished: 0,
    });
    std::thread::scope(|s| {
        for _ in 0..opts.jobs.clamp(1, 64) {
            s.spawn(|| loop {
                if opts.cancelled() {
                    break;
                }
                let Some(task) = queue.lock().unwrap().next() else {
                    break;
                };
                let Task {
                    job,
                    convert,
                    verify,
                    proxy,
                } = task;
                let t = Instant::now();
                let tell = |fraction: f32| {
                    on_event(Event::Progress {
                        src: job.src.clone(),
                        fraction,
                        total,
                    });
                };
                tell(0.0);
                // the proxy is the smaller half of the work
                let share = match (convert || verify, proxy.is_some()) {
                    (true, true) => 0.8,
                    (true, false) => 1.0,
                    _ => 0.0,
                };
                let main = |f: f32| tell(f * share);
                let mut res = if convert {
                    run_job(&job, opts, exiftool, encoder, &main)
                } else if verify {
                    verify_copy(&job.src, &job.dst, opts, &main)
                        .map(|sum| Made {
                            sha256: Some(sum),
                            ..Default::default()
                        })
                        .context("the earlier copy no longer matches (--force copies it again)")
                } else {
                    Ok(Made::default())
                };
                if res.is_err() && opts.cancelled() {
                    break; // not a failure: the user stopped it
                }
                let rel = |p: &Path| p.strip_prefix(&opts.out_dir).unwrap_or(p).to_path_buf();
                if res.is_ok() && convert {
                    // record the full-size file now: the proxy can take a while or be cancelled
                    let manifest = &mut state.lock().unwrap().manifest;
                    let r = rel(&job.dst);
                    manifest.insert(job.key.clone(), Value::from(r.to_string_lossy()));
                    manifest.insert(owner_key(&r), Value::from(job.key.clone()));
                    if let Err(e) = save_manifest(&opts.out_dir, manifest) {
                        eprintln!("warning: could not save manifest: {e}");
                    }
                }
                let mut made_proxy = None;
                if let (Ok(made), Some(p)) = (&mut res, &proxy) {
                    let key = format!("{}:proxy", job.key);
                    let foreign = p.exists()
                        && !owns(&state.lock().unwrap().manifest, &opts.out_dir, p, &key);
                    let r = if foreign {
                        Err(anyhow::anyhow!("{} already exists", p.display()))
                    } else {
                        make_proxy(&job.dst, p, opts, &|f| tell(share + f * (1.0 - share)))
                    };
                    match r {
                        Ok(()) => {
                            let manifest = &mut state.lock().unwrap().manifest;
                            manifest.insert(owner_key(&rel(p)), Value::from(key));
                            if let Err(e) = save_manifest(&opts.out_dir, manifest) {
                                eprintln!("warning: could not save manifest: {e}");
                            }
                            made_proxy = Some(p.clone());
                        }
                        Err(e) => {
                            let e = format!("proxy not written: {e:#}");
                            made.note = Some(match made.note.take() {
                                Some(n) => format!("{n}; {e}"),
                                None => e,
                            });
                        }
                    }
                }
                let seconds = t.elapsed().as_secs_f64();
                let mut guard = state.lock().unwrap();
                guard.finished += 1;
                let finished = guard.finished;
                let report = &mut guard.report;
                let mut entry = FileResult {
                    src: job.src.clone(),
                    parts: job.parts.clone(),
                    dst: job.dst.clone(),
                    kind: job.kind,
                    outcome: Outcome::Converted,
                    error: None,
                    warning: None,
                    proxy: made_proxy,
                    sha256: None,
                    seconds,
                };
                let event = match res {
                    Ok(made) => {
                        if convert || proxy.is_some() {
                            report.done.push(job.dst.clone());
                        } else {
                            // only checked, nothing written
                            report.skipped.push(job.src.clone());
                            entry.outcome = Outcome::Skipped;
                        }
                        entry.warning.clone_from(&made.note);
                        entry.sha256 = made.sha256;
                        Event::Done {
                            src: job.src,
                            dst: job.dst,
                            warning: made.note,
                            finished,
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
                            finished,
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
    let mut report = state.into_inner().unwrap().report;
    report.cancelled = opts.cancelled();
    report.seconds = started.elapsed().as_secs_f64();
    Ok(report)
}

fn same_path(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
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
            Encoder::Software,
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
            Encoder::Software,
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
        assert_eq!(output_rate(&hi, SlowMo::Keep, None), (Rate(240, 1), None));
        assert_eq!(
            output_rate(&hi, SlowMo::Slow, None),
            (Rate(30, 1), Some(8.0))
        );
        assert_eq!(
            output_rate(&hi, SlowMo::Realtime, None),
            (Rate(60, 1), None)
        );
        assert_eq!(output_rate(&lo, SlowMo::Slow, None), (Rate(30, 1), None));
        assert_eq!(
            output_rate(&hi, SlowMo::Keep, Some(60)),
            (Rate(60, 1), None)
        );
        let mut o = opts("editor", Path::new("/o"), Layout::Flat);
        o.slomo = SlowMo::Slow;
        let a: Vec<String> = video_command(
            Path::new("i.mov"),
            Path::new("o.mp4"),
            &hi,
            &o,
            Encoder::Software,
        )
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

    #[test]
    fn hardware_encoder_args() {
        let mut o = opts("editor", Path::new("/o"), Layout::Flat);
        let mut info = VideoInfo::default();
        let args = |o: &Options, i: &VideoInfo| {
            video_command(Path::new("i"), Path::new("t"), i, o, Encoder::Vaapi)
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let a = args(&o, &info);
        let at = |x: &str| a.iter().position(|y| y == x);
        assert!(at("-vaapi_device") < at("-i") && at("h264_vaapi").is_some());
        assert!(at("-pix_fmt").is_none() && a.iter().any(|x| x.ends_with("hwupload")));
        info.hdr = true;
        o.keep_hdr = true;
        assert!(args(&o, &info).contains(&"libx264".into()));
        let p = opts("prores", Path::new("/o"), Layout::Flat);
        assert!(args(&p, &VideoInfo::default()).contains(&"prores_ks".into()));
    }

    #[test]
    fn plan_never_targets_sources_or_foreign_files() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let clip = dir.join("clip.mp4");
        let photo = dir.join("p.png");
        // enough of an MP4 header to be sniffed as video
        std::fs::write(&clip, b"\0\0\0\x18ftypisom\0\0\0\0isommp42").unwrap();
        std::fs::write(&photo, b"\x89PNG\r\n\x1a\nxxxx").unwrap();
        std::fs::write(dir.join("p.jpg"), b"someone else's file").unwrap();
        let files = vec![clip.clone(), photo.clone()];
        let jobs = plan(&files, dir, &opts("editor", dir, Layout::Flat)).unwrap();
        assert_eq!(jobs[0].dst, dir.join("clip_1.mp4"));
        assert_eq!(jobs[1].dst, dir.join("p_1.jpg"));
        // plain copies into their own folder stay put and are skipped
        let o = opts("original", dir, Layout::Flat);
        let jobs = plan(&files, dir, &o).unwrap();
        assert_eq!(jobs[0].dst, clip);
        let r = run(jobs, &o, &|_| {}).unwrap();
        assert_eq!((r.skipped.len(), r.done.len()), (2, 0));
    }

    #[test]
    fn progress_lines() {
        assert_eq!(parse_progress("out_time_us=500000", 2.0), Some(0.25));
        assert_eq!(parse_progress("out_time_us=9000000", 2.0), Some(1.0));
        assert_eq!(parse_progress("out_time_us=N/A", 2.0), None);
        assert_eq!(parse_progress("frame=12", 2.0), None);
    }

    #[test]
    fn video_estimates() {
        let info = VideoInfo {
            width: 1920,
            height: 1080,
            duration: Some(60.0),
            ..Default::default()
        };
        let mb = |preset| {
            estimate_video(&info, &opts(preset, Path::new("/o"), Layout::Flat)) / 1_000_000
        };
        // a minute of 1080p30: ProRes HQ is about 1.65 GB
        assert!((1500..1900).contains(&mb("prores")), "{}", mb("prores"));
        assert!((50..200).contains(&mb("editor")), "{}", mb("editor"));
        assert!(estimate_proxy(&info) < 50_000_000);
        // baked-in slow motion lasts longer
        let hi = VideoInfo {
            fps: Rate(240, 1),
            ..info
        };
        let mut o = opts("prores", Path::new("/o"), Layout::Flat);
        let keep = estimate_video(&hi, &o);
        o.slomo = SlowMo::Slow;
        assert!(estimate_video(&hi, &o).abs_diff(keep) < keep / 10);
    }

    #[test]
    fn verify_finds_a_changed_copy() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::write(&a, vec![7; 3 << 20]).unwrap();
        std::fs::copy(&a, &b).unwrap();
        let o = opts("original", d.path(), Layout::Flat);
        let seen = Mutex::new(vec![]);
        let on = |f| seen.lock().unwrap().push(f);
        assert_eq!(verify_copy(&a, &b, &o, &on).unwrap().len(), 64);
        let seen = seen.into_inner().unwrap();
        assert!(seen.is_sorted() && seen.last() == Some(&1.0), "{seen:?}");
        let mut data = std::fs::read(&b).unwrap();
        data[1 << 20] ^= 1; // same size, one bit
        std::fs::write(&b, data).unwrap();
        assert!(verify_copy(&a, &b, &o, &|_| {}).is_err());
    }

    #[test]
    fn read_only_originals_copy_with_their_dates() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("a.jpg");
        std::fs::write(&src, b"\xff\xd8\xff\xe0 jpeg").unwrap();
        let mut perm = std::fs::metadata(&src).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(&src, perm).unwrap();
        let o = opts("editor", &d.path().join("out"), Layout::Flat);
        let r = run(plan(&[src], d.path(), &o).unwrap(), &o, &|_| {}).unwrap();
        assert!(r.failed.is_empty(), "{:?}", r.failed);
    }

    #[test]
    fn cancel_stops_before_the_next_file() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("a.jpg");
        std::fs::write(&src, b"\xff\xd8\xff\xe0 jpeg").unwrap();
        let out = d.path().join("out");
        let mut o = opts("editor", &out, Layout::Flat);
        o.cancel = Some(Arc::new(AtomicBool::new(true)));
        let r = run(plan(&[src], d.path(), &o).unwrap(), &o, &|_| {}).unwrap();
        assert!(r.cancelled && r.done.is_empty() && r.failed.is_empty());
        assert!(!out.join("a.jpg").exists());
    }

    #[test]
    fn cancel_kills_a_running_tool() {
        let flag = Arc::new(AtomicBool::new(false));
        let mut o = opts("editor", Path::new("/o"), Layout::Flat);
        o.cancel = Some(flag.clone());
        let t = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            flag.store(true, Ordering::Relaxed);
        });
        let mut cmd = Command::new("sleep");
        cmd.arg("20");
        assert!(run_tool(cmd, &o).is_err());
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
