//! FrameFerry: pull photos/videos from iPhone, iPad or Apple Photos and convert them for video editors.

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use frameferry::convert::{self, Event, Layout, Options, SlowMo};
use frameferry::edit::{Join, Template, Trim};
use frameferry::encoder::{self, Encoder};
use frameferry::{presets, sources};
use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;

#[derive(Parser)]
#[command(name = "frameferry", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Convert a folder (AirDrop, Image Capture, a mounted iPhone, a backup)
    Convert {
        source: PathBuf,
        #[command(flatten)]
        common: Common,
    },
    /// Pull from a USB-connected iPhone/iPad, then convert
    Device {
        #[command(flatten)]
        common: Common,
        /// Where originals are copied (default OUT/.frameferry/staging)
        #[arg(long)]
        staging: Option<PathBuf>,
        /// How to reach the device: gphoto2 (PTP) or ifuse (mounted folder)
        #[arg(long, value_enum, default_value = "auto")]
        via: sources::Via,
        /// Read an iPhone/iPad that is already mounted (e.g. by ifuse) at this folder
        #[arg(long)]
        mount: Option<PathBuf>,
    },
    /// Export from the macOS Photos app (incl. iCloud originals), then convert
    Photos {
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        staging: Option<PathBuf>,
        /// Only this album (repeatable)
        #[arg(long)]
        album: Vec<String>,
        /// Only items on/after this date, YYYY-MM-DD
        #[arg(long)]
        since: Option<String>,
        /// Path to a .photoslibrary (default: system library)
        #[arg(long)]
        library: Option<PathBuf>,
    },
    /// List output presets
    Presets,
    /// Check required tools and connected devices
    Doctor,
}

#[derive(Args)]
struct Common {
    /// Output folder
    #[arg(short, long)]
    out: PathBuf,
    /// Output preset (see `frameferry presets`)
    #[arg(short, long, default_value = "editor", value_parser = presets::names())]
    preset: String,
    #[arg(long, value_enum, default_value = "mirror")]
    layout: Layout,
    /// Keep both parts of a Live Photo, or only the still / the motion clip
    #[arg(long, default_value = "both", value_parser = ["both", "still", "video"])]
    live_photos: String,
    /// Keep HDR instead of tone-mapping to SDR
    #[arg(long)]
    keep_hdr: bool,
    /// Parallel conversions
    #[arg(short, long, default_value_t = 2)]
    jobs: usize,
    /// Show what would happen without doing it
    #[arg(short = 'n', long)]
    dry_run: bool,
    /// Redo files already converted
    #[arg(long)]
    force: bool,
    /// Slo-mo clips (above 60 fps): keep the high rate, bake in slow motion, or play at normal speed
    #[arg(long, value_enum, default_value = "keep")]
    slomo: SlowMo,
    /// Don't copy EXIF/GPS/camera metadata with exiftool
    #[arg(long)]
    no_metadata: bool,
    /// Also write a small H.264 proxy of every video into a Proxy folder next to it
    #[arg(long)]
    proxies: bool,
    /// H.264 encoder for the editor, compat and shorts presets
    #[arg(long, value_enum, default_value = "software")]
    encoder: Encoder,
    /// Check every plain copy against its original with SHA-256, including copies from earlier runs
    #[arg(long)]
    verify: bool,
    /// Output names without extension, e.g. "{date}_{name}" or "Florida {n}".
    /// Fills in {name}, {date}, {time}, {n} (counter, {n:4} for four digits) and {preset}
    #[arg(long, value_name = "TEMPLATE", value_parser = |s: &str| Template::parse(s).map_err(|e| e.to_string()))]
    name: Option<Template>,
    /// Keep only part of a video, e.g. IMG_0001.MOV=0:05-1:20 (either end can be left out; repeatable)
    #[arg(long, value_name = "FILE=START-END")]
    trim: Vec<String>,
    /// Join videos into one file, e.g. "Day 1=IMG_0001.MOV,IMG_0002.MOV" (repeatable)
    #[arg(long, value_name = "NAME=FILE,FILE,...")]
    join: Vec<String>,
    /// Write a JSON report of every file to PATH (`-` for stdout)
    #[arg(long, value_name = "PATH")]
    json: Option<PathBuf>,
    /// Plain one-line-per-file output instead of a progress bar
    #[arg(long)]
    no_progress: bool,
}

impl Common {
    fn staging(&self, explicit: &Option<PathBuf>) -> PathBuf {
        explicit
            .clone()
            .unwrap_or_else(|| self.out.join(".frameferry/staging"))
    }
}

/// Terminal progress bar on stderr; falls back to one line per file.
struct Progress {
    bar: bool,
    state: Mutex<BarState>,
}

#[derive(Default)]
struct BarState {
    finished: usize,
    total: usize,
    name: String,
    /// How far along each running file is.
    active: HashMap<PathBuf, f32>,
}

impl BarState {
    /// Update from an event; returns a line to print above the bar.
    fn apply(&mut self, e: Event) -> Option<String> {
        let name = |p: &Path| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        match e {
            Event::Progress {
                src,
                fraction,
                total,
            } => {
                self.total = total;
                self.name = name(&src);
                self.active.insert(src, fraction);
                None
            }
            Event::Done {
                src,
                dst,
                warning,
                finished,
                total,
            } => {
                (self.finished, self.total, self.name) = (finished, total, name(&dst));
                self.active.remove(&src);
                warning.map(|w| format!("  warning: {}: {w}", dst.display()))
            }
            Event::Failed {
                src,
                error,
                finished,
                total,
            } => {
                (self.finished, self.total, self.name) = (finished, total, name(&src));
                self.active.remove(&src);
                Some(format!("FAILED {}: {error}", src.display()))
            }
        }
    }

    fn permille(&self) -> usize {
        let running: f32 = self.active.values().sum();
        let done = self.finished as f32 + running;
        (done / self.total.max(1) as f32 * 1000.0).min(1000.0) as usize
    }

    fn line(&self) -> String {
        let p = self.permille();
        format!(
            "{} {}% {}/{} {}",
            bar(p, 1000, 30),
            p / 10,
            self.finished,
            self.total,
            self.name
        )
    }
}

impl Progress {
    fn new(c: &Common) -> Self {
        Self {
            bar: !c.no_progress && std::io::stderr().is_terminal(),
            state: Mutex::default(),
        }
    }

    fn event(&self, e: Event) {
        if !self.bar {
            return convert::print_event(e);
        }
        let mut state = self.state.lock().unwrap();
        let mut err = std::io::stderr().lock();
        if let Some(l) = state.apply(e) {
            let _ = writeln!(err, "\r\x1b[2K{l}");
        }
        let _ = write!(err, "\r\x1b[2K{}", state.line());
        let _ = err.flush();
    }

    fn finish(&self) {
        if self.bar && self.state.lock().unwrap().total > 0 {
            eprintln!();
        }
    }
}

fn bar(done: usize, total: usize, width: usize) -> String {
    let filled = (done * width)
        .checked_div(total)
        .unwrap_or(width)
        .min(width);
    format!("[{}{}]", "#".repeat(filled), "-".repeat(width - filled))
}

/// The one file in `files` that `name` means: a file name, or a path relative to `root`.
fn find_file(name: &str, files: &[PathBuf], root: &Path) -> Result<PathBuf> {
    let name = name.trim();
    let mut hits = files.iter().filter(|f| {
        f.strip_prefix(root).is_ok_and(|r| r == Path::new(name))
            || f.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name))
    });
    let Some(hit) = hits.next() else {
        bail!("{name:?} is not in {}", root.display());
    };
    if hits.next().is_some() {
        // the exact path wins over the same name in another folder
        let exact = root.join(name);
        if files.contains(&exact) {
            return Ok(exact);
        }
        bail!("there are several files called {name:?}; give the folder too, like 100APPLE/{name}");
    }
    Ok(hit.clone())
}

/// `--trim` and `--join`, checked against the files that are there.
fn edits(
    c: &Common,
    files: &[PathBuf],
    root: &Path,
) -> Result<(HashMap<PathBuf, Trim>, Vec<Join>)> {
    let is_video = |p: &Path| sources::media_kind(p) == Some(sources::MediaKind::Video);
    let mut trims = HashMap::new();
    for t in &c.trim {
        let (file, range) = t
            .rsplit_once('=')
            .with_context(|| format!("--trim {t:?} should look like FILE=START-END"))?;
        let path = find_file(file, files, root)?;
        if !is_video(&path) {
            bail!("only videos can be trimmed: {file}");
        }
        trims.insert(path, Trim::parse(range)?);
    }
    let mut joins: Vec<Join> = vec![];
    for j in &c.join {
        let (name, list) = j
            .split_once('=')
            .filter(|(n, _)| !n.trim().is_empty())
            .with_context(|| format!("--join {j:?} should look like NAME=FILE,FILE"))?;
        let clips = list
            .split(',')
            .map(|f| find_file(f, files, root))
            .collect::<Result<Vec<_>>>()?;
        if clips.len() < 2 {
            bail!("--join {name:?} needs at least two videos");
        }
        for (i, clip) in clips.iter().enumerate() {
            if !is_video(clip) {
                bail!("only videos can be joined: {}", clip.display());
            }
            if clips[..i].contains(clip) || joins.iter().any(|j| j.clips.contains(clip)) {
                bail!("{} can only be joined once", clip.display());
            }
        }
        joins.push(Join {
            name: name.trim().into(),
            clips,
        });
    }
    Ok((trims, joins))
}

fn convert_folder(root: &Path, c: &Common) -> Result<ExitCode> {
    let files = convert::without_outputs(sources::scan_folder(root), &c.out);
    let files = sources::filter_live_photos(files, &c.live_photos);
    if files.is_empty() {
        println!("no photos or videos found in {}", root.display());
        return Ok(ExitCode::from(1));
    }
    let (trims, joins) = edits(c, &files, root)?;
    let opts = Options {
        trims,
        joins,
        names: c.name.clone(),
        layout: c.layout,
        keep_hdr: c.keep_hdr,
        jobs: c.jobs,
        dry_run: c.dry_run,
        force: c.force,
        slomo: c.slomo,
        metadata: !c.no_metadata,
        proxies: c.proxies,
        encoder: c.encoder,
        verify: c.verify,
        ..Options::new(presets::get(&c.preset)?, c.out.clone())
    };
    let jobs = convert::plan(&files, root, &opts)?;
    let low_space = convert::check_space(&jobs, &opts)
        .filter(|s| s.is_short())
        .map(|s| format!("this may not fit on the output disk: {s}"));
    if let Some(w) = &low_space {
        eprintln!("warning: {w}");
    }
    let progress = Progress::new(c);
    let mut rep = convert::run(jobs, &opts, &|e| progress.event(e))?;
    progress.finish();
    let json_stdout = c.json.as_deref() == Some(Path::new("-"));
    if opts.dry_run && !json_stdout {
        for f in &rep.files {
            if f.outcome == convert::Outcome::Planned {
                let more = match f.parts.len() {
                    0 => String::new(),
                    n => format!(" + {} more", n - 1),
                };
                println!(
                    "[{:?}] {}{more} -> {}",
                    f.kind,
                    f.src.display(),
                    f.dst.display()
                );
            }
        }
    }
    for w in &rep.warnings {
        eprintln!("warning: {w}");
    }
    rep.warnings.extend(low_space); // printed before the run; the report should have it too
    let mut summary = format!(
        "done: {} converted, {} already done, {} failed",
        rep.done.len(),
        rep.skipped.len(),
        rep.failed.len()
    );
    if opts.verify && !opts.dry_run {
        summary += &format!(", {} verified", rep.verified());
    }
    match &c.json {
        Some(p) => {
            let text = serde_json::to_string_pretty(&rep.to_json(&opts))?;
            if json_stdout {
                println!("{text}");
                eprintln!("{summary}");
            } else {
                std::fs::write(p, text + "\n")?;
                println!("{summary} (report: {})", p.display());
            }
        }
        None => println!("{summary}"),
    }
    Ok(ExitCode::from(u8::from(!rep.failed.is_empty())))
}

fn doctor() -> ExitCode {
    let mut ok = true;
    let mut check = |label: &str, good: bool, hint: &str, required: bool| {
        ok &= good || !required;
        let mark = if good {
            "ok"
        } else if required {
            "MISSING"
        } else {
            "optional"
        };
        println!(
            "  [{mark}] {label}{}",
            if good {
                String::new()
            } else {
                format!("  -> {hint}")
            }
        );
    };
    let mac = cfg!(target_os = "macos");
    let pkg = if mac {
        "brew install"
    } else {
        "sudo apt install"
    };
    println!(
        "frameferry {} on {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    );
    check(
        "ffmpeg",
        sources::which("ffmpeg"),
        &format!("{pkg} ffmpeg"),
        true,
    );
    check(
        "ffprobe",
        sources::which("ffprobe"),
        &format!("{pkg} ffmpeg"),
        true,
    );
    if sources::which("ffmpeg") {
        let filters = Command::new("ffmpeg")
            .args(["-hide_banner", "-filters"])
            .output();
        let z = filters.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(" zscale "));
        check(
            "ffmpeg zscale (best HDR tone-mapping; swscale is used without it)",
            z,
            "optional: an ffmpeg build with libzimg",
            false,
        );
    }
    if mac {
        check(
            "sips (HEIC stills)",
            sources::which("sips"),
            "built into macOS",
            true,
        );
    } else {
        check(
            "heif-convert (HEIC stills)",
            sources::which("heif-convert"),
            "sudo apt install libheif-examples",
            false,
        );
    }
    check(
        "exiftool (GPS/camera metadata on converted files)",
        sources::which("exiftool"),
        if mac {
            "brew install exiftool"
        } else {
            "sudo apt install libimage-exiftool-perl"
        },
        false,
    );
    check(
        "gphoto2 (iPhone/iPad over USB)",
        sources::which("gphoto2"),
        &format!("{pkg} gphoto2"),
        false,
    );
    if sources::which("gphoto2") {
        let devs = sources::detect_devices();
        println!(
            "     devices: {}",
            if devs.is_empty() {
                "none connected".into()
            } else {
                devs.join(", ")
            }
        );
    }
    if sources::which("ffmpeg") {
        let engine = if frameferry::convert::tonemap_filter().starts_with("zscale") {
            "zscale + tonemap"
        } else {
            "swscale (no zscale in this ffmpeg)"
        };
        println!("     HDR tone-mapping: {engine}");
        println!(
            "     hardware H.264 (--encoder auto): {}",
            match encoder::detect() {
                Encoder::Software => "none found, uses software",
                e => e.name(),
            }
        );
    }
    check(
        "ifuse (iPhone/iPad as a mounted folder; alternative to gphoto2)",
        sources::which("ifuse"),
        if mac {
            "install macFUSE, then brew install gromgit/fuse/ifuse-mac"
        } else {
            "sudo apt install ifuse libimobiledevice-utils"
        },
        false,
    );
    if sources::which("idevice_id") {
        let ids = sources::detect_ifuse_devices();
        println!(
            "     libimobiledevice: {}",
            if ids.is_empty() {
                "none connected".into()
            } else {
                ids.join(", ")
            }
        );
    }
    if mac {
        check(
            "osxphotos (Photos library)",
            sources::which("osxphotos"),
            "pipx install osxphotos",
            false,
        );
    }
    ExitCode::from(u8::from(!ok))
}

fn real_main() -> Result<ExitCode> {
    match Cli::parse().command {
        Cmd::Convert { source, common } => {
            if !source.is_dir() {
                eprintln!("not a folder: {}", source.display());
                return Ok(ExitCode::from(2));
            }
            convert_folder(&source, &common)
        }
        Cmd::Device {
            common,
            staging,
            via,
            mount,
        } => {
            let staging = common.staging(&staging);
            let via = if mount.is_some() {
                sources::Via::Ifuse
            } else {
                sources::resolve_via(via)
            };
            let root = match via {
                sources::Via::Ifuse => {
                    sources::pull_via_ifuse(&staging, mount.as_deref(), common.dry_run)?
                }
                _ => sources::pull_from_device(&staging, common.dry_run)?,
            };
            if common.dry_run {
                Ok(ExitCode::SUCCESS)
            } else {
                convert_folder(&root, &common)
            }
        }
        Cmd::Photos {
            common,
            staging,
            album,
            since,
            library,
        } => {
            let q = sources::PhotosQuery {
                albums: &album,
                since: since.as_deref(),
                library: library.as_deref(),
            };
            let root =
                sources::export_photos_library(&common.staging(&staging), &q, common.dry_run)?;
            if common.dry_run {
                Ok(ExitCode::SUCCESS)
            } else {
                convert_folder(&root, &common)
            }
        }
        Cmd::Presets => {
            for p in presets::PRESETS {
                println!("{:9} {}", p.name, p.summary);
            }
            Ok(ExitCode::SUCCESS)
        }
        Cmd::Doctor => Ok(doctor()),
    }
}

fn main() -> ExitCode {
    real_main().unwrap_or_else(|e| {
        eprintln!("error: {e:#}");
        ExitCode::from(2)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_counts_running_files() {
        let mut s = BarState::default();
        let at = |f| Event::Progress {
            src: "a.MOV".into(),
            fraction: f,
            total: 2,
        };
        s.apply(at(0.5));
        assert_eq!(s.permille(), 250);
        let done = Event::Done {
            src: "a.MOV".into(),
            dst: "out/a.mp4".into(),
            warning: Some("w".into()),
            finished: 1,
            total: 2,
        };
        assert!(s.apply(done).unwrap().contains("warning"));
        assert_eq!(s.permille(), 500);
        assert!(s.line().ends_with("50% 1/2 a.mp4"), "{}", s.line());
    }

    #[test]
    fn progress_bar() {
        assert_eq!(super::bar(0, 4, 4), "[----]");
        assert_eq!(super::bar(2, 4, 4), "[##--]");
        assert_eq!(super::bar(4, 4, 4), "[####]");
        assert_eq!(super::bar(0, 0, 4), "[####]");
    }
}
