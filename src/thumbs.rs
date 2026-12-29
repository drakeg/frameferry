//! Small square previews for the desktop app, made with the same tools as the conversions.

use crate::convert::tonemap_filter;
use crate::probe::{probe, VideoInfo};
use crate::sources::{is_heic, is_raw, which, MediaKind};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

/// Width and height of a preview in pixels.
pub const SIDE: usize = 96;

/// Removes the intermediate JPEG however the function ends.
struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!("frameferry-thumb-{}-{n}.jpg", std::process::id())))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn quiet(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `SIDE` x `SIDE` RGBA pixels, cropped from the middle of the picture.
pub fn thumbnail(path: &Path, kind: MediaKind) -> Result<Vec<u8>> {
    if kind == MediaKind::Video {
        let info = probe(path)?;
        let at = info.duration.map_or(0.0, |d| (d / 2.0).min(1.0));
        let map = format!("0:{}", info.index);
        let pre = if info.hdr { tonemap_filter() } else { "" };
        // camcorder files can come out empty after a jump
        return grab(path, at, Some(&map), pre).or_else(|_| grab(path, 0.0, Some(&map), pre));
    }
    // HEIC and RAW need the system decoder
    let tmp = Temp::new();
    let decoded = if cfg!(target_os = "macos") && which("sips") {
        quiet(
            Command::new("sips")
                .args(["-Z", "384", "-s", "format", "jpeg"])
                .arg(path)
                .arg("--out")
                .arg(&tmp.0),
        )
    } else if is_heic(path) && which("heif-convert") {
        quiet(Command::new("heif-convert").arg(path).arg(&tmp.0))
    } else {
        false
    };
    if (decoded && tmp.0.exists()) || (is_raw(path) && embedded_jpeg(path, &tmp.0)) {
        if let Ok(px) = grab(&tmp.0, 0.0, None, "") {
            return Ok(px);
        }
    }
    grab(path, 0.0, None, "")
}

/// Write the finished JPEG that cameras store inside their RAW files to `to`.
fn embedded_jpeg(path: &Path, to: &Path) -> bool {
    if !which("exiftool") {
        return false;
    }
    let tags = ["-PreviewImage", "-JpgFromRaw", "-ThumbnailImage"];
    tags.iter().any(|tag| {
        let out = Command::new("exiftool")
            .args(["-b", tag])
            .arg(path)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        out.is_ok_and(|o| {
            o.stdout.starts_with(&[0xFF, 0xD8]) && std::fs::write(to, o.stdout).is_ok()
        })
    })
}

/// A preview from a small JPEG, such as the ones a phone keeps for its photos and videos.
pub fn small_jpeg(path: &Path) -> Result<Vec<u8>> {
    grab(path, 0.0, None, "")
}

/// Width and height of a trim preview in pixels.
pub const FRAME: usize = 320;

/// The whole picture at `at` seconds, centered on black: `FRAME` x `FRAME` RGBA pixels.
pub fn frame(path: &Path, info: &VideoInfo, at: f64) -> Result<Vec<u8>> {
    // the very end has no frame to show
    let last = info.duration.map_or(at, |d| (d - 0.1).max(0.0));
    let map = format!("0:{}", info.index);
    let pre = if info.hdr { tonemap_filter() } else { "" };
    let sep = if pre.is_empty() { "" } else { "," };
    let vf = format!(
        "{pre}{sep}scale={FRAME}:{FRAME}:force_original_aspect_ratio=decrease,\
         pad={FRAME}:{FRAME}:(ow-iw)/2:(oh-ih)/2"
    );
    pixels(path, at.min(last), Some(&map), &vf, FRAME)
}

fn grab(path: &Path, at: f64, map: Option<&str>, pre: &str) -> Result<Vec<u8>> {
    let sep = if pre.is_empty() { "" } else { "," };
    let vf = format!(
        "{pre}{sep}scale={SIDE}:{SIDE}:force_original_aspect_ratio=increase,crop={SIDE}:{SIDE}"
    );
    pixels(path, at, map, &vf, SIDE)
}

fn pixels(path: &Path, at: f64, map: Option<&str>, vf: &str, side: usize) -> Result<Vec<u8>> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
    if at > 0.0 {
        cmd.args(["-ss", &format!("{at:.3}")]);
    }
    cmd.arg("-i").arg(path);
    if let Some(m) = map {
        cmd.args(["-map", m]);
    }
    let out = cmd
        .args(["-vf", vf, "-frames:v", "1"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .context("ffmpeg not found")?;
    if out.stdout.len() != side * side * 4 {
        bail!("no preview for {}", path.display());
    }
    Ok(out.stdout)
}
