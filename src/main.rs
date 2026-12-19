//! FrameFerry: pull photos/videos from iPhone, iPad or Apple Photos and convert them for video editors.

use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use frameferry::convert::{self, Layout, Options};
use frameferry::{presets, sources};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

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
}

impl Common {
    fn staging(&self, explicit: &Option<PathBuf>) -> PathBuf {
        explicit
            .clone()
            .unwrap_or_else(|| self.out.join(".frameferry/staging"))
    }
}

fn convert_folder(root: &Path, c: &Common) -> Result<ExitCode> {
    let files = sources::filter_live_photos(sources::scan_folder(root), &c.live_photos);
    if files.is_empty() {
        println!("no photos or videos found in {}", root.display());
        return Ok(ExitCode::from(1));
    }
    let opts = Options {
        preset: presets::get(&c.preset)?,
        out_dir: c.out.clone(),
        layout: c.layout,
        keep_hdr: c.keep_hdr,
        jobs: c.jobs,
        dry_run: c.dry_run,
        force: c.force,
    };
    let rep = convert::run(
        convert::plan(&files, root, &opts)?,
        &opts,
        &convert::print_event,
    )?;
    println!(
        "done: {} converted, {} already done, {} failed",
        rep.done.len(),
        rep.skipped.len(),
        rep.failed.len()
    );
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
            "ffmpeg zscale (HDR tone-mapping)",
            z,
            "use an ffmpeg build with libzimg, or pass --keep-hdr",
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
        Cmd::Device { common, staging } => {
            let root = sources::pull_from_device(&common.staging(&staging), common.dry_run)?;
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
