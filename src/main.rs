//! FrameFerry: pull photos/videos from phones, cameras or Apple Photos and convert them for video
//! editors. What scripts may rely on is written down in docs/cli.md.

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use frameferry::convert::{self, Event, Layout, Options, SlowMo};
use frameferry::edit::{Join, Template, Trim};
use frameferry::encoder::{self, Encoder};
use frameferry::{device, disk, presets, sources};
use serde_json::json;
use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

#[derive(Parser)]
#[command(name = "frameferry", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Convert a folder (AirDrop, a memory card, a mounted phone, a backup)
    Convert {
        source: PathBuf,
        #[command(flatten)]
        common: Common,
    },
    /// Pull from a phone, camera or memory card, then convert
    Device {
        #[command(flatten)]
        common: Common,
        /// Where originals are copied (default OUT/.frameferry/staging)
        #[arg(long)]
        staging: Option<PathBuf>,
        /// How to reach the device: gphoto2 (USB) or ifuse (iPhone/iPad as a folder)
        #[arg(long, value_enum, default_value = "auto")]
        via: sources::Via,
        /// Read a phone or card that is already mounted at this folder
        #[arg(long)]
        mount: Option<PathBuf>,
        /// Which device or card to use: part of its name, its port or its folder (see `devices`)
        #[arg(long, value_name = "NAME", conflicts_with = "mount")]
        camera: Option<String>,
        /// Only items on/after this date, YYYY-MM-DD
        #[arg(long, value_name = "DATE", value_parser = parse_day)]
        since: Option<i64>,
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
        #[arg(long, value_name = "DATE")]
        since: Option<String>,
        /// Path to a .photoslibrary (default: system library)
        #[arg(long)]
        library: Option<PathBuf>,
    },
    /// List connected phones, cameras and memory cards
    Devices {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// List output presets
    Presets {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Check required tools and connected devices
    Doctor {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

/// Start of a day here, as a Unix time.
fn parse_day(s: &str) -> Result<i64, String> {
    let day = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .map_err(|_| "expected a date like 2026-12-28".to_string())?;
    let start = day.and_time(chrono::NaiveTime::MIN);
    // midnight can be missing or doubled where the clocks change
    match start.and_local_timezone(chrono::Local).earliest() {
        Some(t) => Ok(t.timestamp()),
        None => Ok(start.and_utc().timestamp()),
    }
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

    fn json_to_stdout(&self) -> bool {
        self.json.as_deref() == Some(Path::new("-"))
    }

    fn options(&self, trims: HashMap<PathBuf, Trim>, joins: Vec<Join>) -> Result<Options> {
        Ok(Options {
            trims,
            joins,
            names: self.name.clone(),
            layout: self.layout,
            keep_hdr: self.keep_hdr,
            jobs: self.jobs,
            dry_run: self.dry_run,
            force: self.force,
            slomo: self.slomo,
            metadata: !self.no_metadata,
            proxies: self.proxies,
            encoder: self.encoder,
            verify: self.verify,
            ..Options::new(presets::get(&self.preset)?, self.out.clone())
        })
    }

    /// Print the one-line result, and write the report when one was asked for.
    fn finish(&self, summary: &str, rep: &convert::Report, opts: &Options) -> Result<()> {
        let Some(path) = &self.json else {
            println!("{summary}");
            return Ok(());
        };
        let text = serde_json::to_string_pretty(&rep.to_json(opts))?;
        if self.json_to_stdout() {
            println!("{text}");
            eprintln!("{summary}");
        } else {
            std::fs::write(path, text + "\n")
                .with_context(|| format!("writing {}", path.display()))?;
            println!("{summary} (report: {})", path.display());
        }
        Ok(())
    }

    /// Nothing was converted, because of `why`; scripts still get their report.
    fn finish_empty(&self, why: &str, mut warnings: Vec<String>) -> Result<()> {
        warnings.push(why.into());
        let rep = convert::Report {
            warnings,
            ..Default::default()
        };
        self.finish(why, &rep, &self.options(HashMap::new(), vec![])?)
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

/// `problems` are files the import step could not copy: reported, and the run counts as failed.
fn convert_folder(root: &Path, c: &Common, problems: Vec<String>) -> Result<ExitCode> {
    let files = convert::without_outputs(sources::scan_folder(root), &c.out);
    let files = sources::filter_live_photos(files, &c.live_photos);
    if files.is_empty() {
        let why = format!("no photos or videos found in {}", root.display());
        c.finish_empty(&why, problems)?;
        return Ok(ExitCode::from(1));
    }
    let (trims, joins) = edits(c, &files, root)?;
    let opts = c.options(trims, joins)?;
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
    if opts.dry_run && !c.json_to_stdout() {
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
    // printed before the run; the report should have them too
    rep.warnings.extend(low_space);
    let failed = !rep.failed.is_empty() || !problems.is_empty();
    rep.warnings.extend(problems);
    let mut summary = format!(
        "done: {} converted, {} already done, {} failed",
        rep.done.len(),
        rep.skipped.len(),
        rep.failed.len()
    );
    if opts.verify && !opts.dry_run {
        summary += &format!(", {} verified", rep.verified());
    }
    c.finish(&summary, &rep, &opts)?;
    Ok(ExitCode::from(u8::from(failed)))
}

/// Copy new items off a phone, camera or card into `staging`, then convert them.
fn import(
    dev: &device::Device,
    staging: &Path,
    since: Option<i64>,
    c: &Common,
) -> Result<ExitCode> {
    let go = AtomicBool::new(false);
    let plan = dev.plan(staging, since, &go)?;
    let what = format!(
        "{} new item(s) ({}) from {}",
        plan.todo.len(),
        disk::human(plan.bytes()),
        dev.name
    );
    if c.dry_run {
        let why = format!("would copy {what} to {}", staging.display());
        c.finish_empty(&why, vec![])?;
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!("copying {what}");
    let live = !c.no_progress && std::io::stderr().is_terminal();
    let total = plan.bytes();
    let pulled = dev.pull(&plan, staging, &go, &mut |n| {
        if live && total > 0 {
            let permille = (n.min(total) as f64 / total as f64 * 1000.0) as usize;
            eprint!(
                "\r\x1b[2K{} {} of {}",
                bar(permille, 1000, 30),
                disk::human(n),
                disk::human(total)
            );
        }
    })?;
    if live && total > 0 {
        eprintln!();
    }
    eprintln!(
        "staged {} new file(s) from {} ({} already staged)",
        pulled.copied, dev.name, pulled.staged
    );
    for f in &pulled.failed {
        eprintln!("warning: {f}");
    }
    convert_folder(staging, c, pulled.failed)
}

fn print_json(v: &serde_json::Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn list_devices(json: bool) -> Result<ExitCode> {
    let mut found = device::connected();
    found.extend(device::cards());
    let kind = |f: &device::Found| if f.path.is_some() { "folder" } else { "usb" };
    if json {
        let list: Vec<_> = found
            .iter()
            .map(|f| {
                json!({
                    "kind": kind(f),
                    "name": f.name,
                    "port": f.port,
                    "path": f.path.as_ref().map(|p| p.to_string_lossy()),
                })
            })
            .collect();
        print_json(&json!({"schema": convert::JSON_SCHEMA, "devices": list}))?;
    } else {
        for f in &found {
            let path = f.path.as_ref().map(|p| p.display().to_string());
            let at = path.or(f.port.clone()).unwrap_or_default();
            println!("{:7} {}  {at}", kind(f), f.name);
        }
        if found.is_empty() {
            println!("no phone, camera or memory card found");
            if !sources::which("gphoto2") {
                eprintln!("gphoto2 is not installed, so USB devices can't be seen (see `doctor`)");
            }
        }
    }
    Ok(ExitCode::from(u8::from(found.is_empty())))
}

fn list_presets(json: bool) -> Result<()> {
    if !json {
        for p in presets::PRESETS {
            println!("{:9} {}", p.name, p.summary);
        }
        return Ok(());
    }
    let list: Vec<_> = presets::PRESETS
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "summary": p.summary,
                "video": (!p.copy_video).then(|| p.video_ext.trim_start_matches('.')),
                "photo": p.image_ext.map(|e| e.trim_start_matches('.')),
            })
        })
        .collect();
    print_json(&json!({"schema": convert::JSON_SCHEMA, "presets": list}))
}

/// One tool that `doctor` looks for.
struct Check {
    /// Stable name for scripts.
    id: &'static str,
    label: &'static str,
    ok: bool,
    required: bool,
    hint: String,
    /// Printed below the check.
    notes: Vec<String>,
}

fn checks() -> Vec<Check> {
    let mac = cfg!(target_os = "macos");
    let install = |brew: &str, apt: &str| {
        if mac {
            format!("brew install {brew}")
        } else {
            format!("sudo apt install {apt}")
        }
    };
    let tool = |id, label, required, hint| Check {
        id,
        label,
        ok: sources::which(id),
        required,
        hint,
        notes: vec![],
    };
    let list = |v: Vec<String>| {
        if v.is_empty() {
            "none connected".into()
        } else {
            v.join(", ")
        }
    };
    let mut all = vec![
        tool("ffmpeg", "ffmpeg", true, install("ffmpeg", "ffmpeg")),
        tool("ffprobe", "ffprobe", true, install("ffmpeg", "ffmpeg")),
    ];
    if sources::which("ffmpeg") {
        let zscale = convert::tonemap_filter().starts_with("zscale");
        let engine = if zscale {
            "zscale + tonemap"
        } else {
            "swscale (no zscale in this ffmpeg)"
        };
        let hardware = match encoder::detect() {
            Encoder::Software => "none found, uses software",
            e => e.name(),
        };
        all.push(Check {
            id: "zscale",
            label: "ffmpeg zscale (best HDR tone-mapping; swscale is used without it)",
            ok: zscale,
            required: false,
            hint: "optional: an ffmpeg build with libzimg".into(),
            notes: vec![
                format!("HDR tone-mapping: {engine}"),
                format!("hardware H.264 (--encoder auto): {hardware}"),
            ],
        });
    }
    all.push(if mac {
        tool(
            "sips",
            "sips (HEIC stills)",
            true,
            "built into macOS".into(),
        )
    } else {
        let hint = install("", "libheif-examples");
        tool("heif-convert", "heif-convert (HEIC stills)", false, hint)
    });
    all.push(tool(
        "exiftool",
        "exiftool (GPS/camera metadata on converted files)",
        false,
        install("exiftool", "libimage-exiftool-perl"),
    ));
    let mut gphoto2 = tool(
        "gphoto2",
        "gphoto2 (phones and cameras over USB)",
        false,
        install("gphoto2", "gphoto2"),
    );
    if gphoto2.ok {
        let found = device::connected().into_iter().map(|f| f.name).collect();
        gphoto2.notes.push(format!("devices: {}", list(found)));
    }
    all.push(gphoto2);
    let mut ifuse = tool(
        "ifuse",
        "ifuse (iPhone/iPad as a mounted folder; alternative to gphoto2)",
        false,
        if mac {
            "install macFUSE, then brew install gromgit/fuse/ifuse-mac".into()
        } else {
            install("", "ifuse libimobiledevice-utils")
        },
    );
    if sources::which("idevice_id") {
        let ids = list(sources::detect_ifuse_devices());
        ifuse.notes.push(format!("libimobiledevice: {ids}"));
    }
    all.push(ifuse);
    if mac {
        all.push(tool(
            "osxphotos",
            "osxphotos (Photos library)",
            false,
            "pipx install osxphotos".into(),
        ));
    }
    all
}

fn doctor(json: bool) -> Result<ExitCode> {
    let all = checks();
    let ok = all.iter().all(|c| c.ok || !c.required);
    let (version, os) = (env!("CARGO_PKG_VERSION"), std::env::consts::OS);
    if json {
        let list: Vec<_> = all
            .iter()
            .map(|c| {
                json!({
                    "name": c.id,
                    "ok": c.ok,
                    "required": c.required,
                    "hint": (!c.ok).then_some(&c.hint),
                })
            })
            .collect();
        print_json(&json!({
            "schema": convert::JSON_SCHEMA,
            "frameferry": version,
            "os": os,
            "ok": ok,
            "checks": list,
        }))?;
    } else {
        println!("frameferry {version} on {os}");
        for c in &all {
            let (mark, hint) = match (c.ok, c.required) {
                (true, _) => ("ok", String::new()),
                (false, true) => ("MISSING", format!("  -> {}", c.hint)),
                (false, false) => ("optional", format!("  -> {}", c.hint)),
            };
            println!("  [{mark}] {}{hint}", c.label);
            for n in &c.notes {
                println!("     {n}");
            }
        }
    }
    Ok(ExitCode::from(u8::from(!ok)))
}

fn real_main() -> Result<ExitCode> {
    match Cli::parse().command {
        Cmd::Convert { source, common } => {
            if !source.is_dir() {
                eprintln!("not a folder: {}", source.display());
                return Ok(ExitCode::from(2));
            }
            convert_folder(&source, &common, vec![])
        }
        Cmd::Device {
            common,
            staging,
            via,
            mount,
            camera,
            since,
        } => {
            let staging = common.staging(&staging);
            let ifuse = mount.is_some()
                || (camera.is_none() && sources::resolve_via(via) == sources::Via::Ifuse);
            if !ifuse {
                let go = AtomicBool::new(false);
                let dev = device::Device::open_named(via, camera.as_deref(), &go)?;
                return import(&dev, &staging, since, &common);
            }
            match sources::pull_via_ifuse(&staging, mount.as_deref(), since, common.dry_run)? {
                Some(plan) => {
                    common.finish_empty(&plan, vec![])?;
                    Ok(ExitCode::SUCCESS)
                }
                None => convert_folder(&staging, &common, vec![]),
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
            let staging = common.staging(&staging);
            match sources::export_photos_library(&staging, &q, common.dry_run)? {
                Some(plan) => {
                    common.finish_empty(&plan, vec![])?;
                    Ok(ExitCode::SUCCESS)
                }
                None => convert_folder(&staging, &common, vec![]),
            }
        }
        Cmd::Devices { json } => list_devices(json),
        Cmd::Presets { json } => list_presets(json).map(|()| ExitCode::SUCCESS),
        Cmd::Doctor { json } => doctor(json),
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

    /// Every command and option, one per line, without the help texts.
    fn contract() -> String {
        use clap::CommandFactory;
        let mut s = String::new();
        for cmd in Cli::command().get_subcommands() {
            s += &format!("{}\n", cmd.get_name());
            for a in cmd.get_arguments() {
                let long = a.get_long().map(|l| format!("--{l}"));
                let short = a.get_short().map(|c| format!("-{c}"));
                let names: Vec<String> = long.into_iter().chain(short).collect();
                let value = a.get_value_names().unwrap_or_default().join(" ");
                let takes = a.get_action().takes_values();
                s += "  ";
                s += &match (names.is_empty(), takes) {
                    (true, _) => format!("<{value}>"),
                    (false, true) => format!("{} <{value}>", names.join(" ")),
                    (false, false) => names.join(" "),
                };
                if a.is_required_set() {
                    s += " required";
                }
                if matches!(a.get_action(), clap::ArgAction::Append) {
                    s += " repeatable";
                }
                if takes {
                    let of: Vec<String> = a
                        .get_possible_values()
                        .iter()
                        .map(|v| v.get_name().to_string())
                        .collect();
                    if !of.is_empty() {
                        s += &format!(" one of {}", of.join("|"));
                    }
                    for d in a.get_default_values() {
                        s += &format!(" default {}", d.to_string_lossy());
                    }
                }
                s.push('\n');
            }
        }
        s
    }

    /// Scripts depend on these. A line that disappears or changes breaks them (docs/cli.md);
    /// after adding something, run the test with UPDATE_CONTRACT=1.
    #[test]
    fn command_line_contract() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cli-contract.txt");
        let now = contract();
        if std::env::var_os("UPDATE_CONTRACT").is_some() {
            std::fs::write(&file, &now).unwrap();
        }
        let agreed = std::fs::read_to_string(&file).unwrap_or_default();
        assert_eq!(now, agreed, "the command line changed; see docs/cli.md");
    }

    #[test]
    fn days() {
        assert!(parse_day("28.12.2026").is_err());
        let day = parse_day("2026-12-28").unwrap();
        assert_eq!(parse_day("2026-12-29").unwrap() - day, 86400);
    }

    #[test]
    fn progress_bar() {
        assert_eq!(super::bar(0, 4, 4), "[----]");
        assert_eq!(super::bar(2, 4, 4), "[##--]");
        assert_eq!(super::bar(4, 4, 4), "[####]");
        assert_eq!(super::bar(0, 0, 4), "[####]");
    }
}
