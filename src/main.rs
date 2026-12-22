//! FrameFerry: pull photos/videos from iPhone, iPad or Apple Photos and convert them for video editors.

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use frameferry::convert::{self, Event, Layout, Options, SlowMo};
use frameferry::encoder::{self, Encoder};
use frameferry::{presets, sources};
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
    last: Mutex<usize>,
}

impl Progress {
    fn new(c: &Common) -> Self {
        Self {
            bar: !c.no_progress && std::io::stderr().is_terminal(),
            last: Mutex::new(0),
        }
    }

    fn event(&self, e: Event) {
        if !self.bar {
            return convert::print_event(e);
        }
        let mut err = std::io::stderr().lock();
        let (finished, total, name) = match &e {
            Event::Done {
                dst,
                warning,
                finished,
                total,
                ..
            } => {
                if let Some(w) = warning {
                    let _ = writeln!(err, "\r\x1b[2K  warning: {}: {w}", dst.display());
                }
                (*finished, *total, dst.file_name().unwrap_or_default())
            }
            Event::Failed {
                src,
                error,
                finished,
                total,
            } => {
                let _ = writeln!(err, "\r\x1b[2KFAILED {}: {error}", src.display());
                (*finished, *total, src.file_name().unwrap_or_default())
            }
        };
        *self.last.lock().unwrap() = total;
        let _ = write!(
            err,
            "\r\x1b[2K{} {finished}/{total} {}",
            bar(finished, total, 30),
            name.to_string_lossy()
        );
        let _ = err.flush();
    }

    fn finish(&self) {
        if self.bar && *self.last.lock().unwrap() > 0 {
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

fn convert_folder(root: &Path, c: &Common) -> Result<ExitCode> {
    let files = convert::without_outputs(sources::scan_folder(root), &c.out);
    let files = sources::filter_live_photos(files, &c.live_photos);
    if files.is_empty() {
        println!("no photos or videos found in {}", root.display());
        return Ok(ExitCode::from(1));
    }
    let opts = Options {
        layout: c.layout,
        keep_hdr: c.keep_hdr,
        jobs: c.jobs,
        dry_run: c.dry_run,
        force: c.force,
        slomo: c.slomo,
        metadata: !c.no_metadata,
        proxies: c.proxies,
        encoder: c.encoder,
        ..Options::new(presets::get(&c.preset)?, c.out.clone())
    };
    let progress = Progress::new(c);
    let rep = convert::run(convert::plan(&files, root, &opts)?, &opts, &|e| {
        progress.event(e)
    })?;
    progress.finish();
    let json_stdout = c.json.as_deref() == Some(Path::new("-"));
    if opts.dry_run && !json_stdout {
        for f in &rep.files {
            if f.outcome == convert::Outcome::Planned {
                println!("[{:?}] {} -> {}", f.kind, f.src.display(), f.dst.display());
            }
        }
    }
    for w in &rep.warnings {
        eprintln!("warning: {w}");
    }
    let summary = format!(
        "done: {} converted, {} already done, {} failed",
        rep.done.len(),
        rep.skipped.len(),
        rep.failed.len()
    );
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
    #[test]
    fn progress_bar() {
        assert_eq!(super::bar(0, 4, 4), "[----]");
        assert_eq!(super::bar(2, 4, 4), "[##--]");
        assert_eq!(super::bar(4, 4, 4), "[####]");
        assert_eq!(super::bar(0, 0, 4), "[####]");
    }
}
