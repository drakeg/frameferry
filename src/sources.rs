//! Media sources: a folder, an iPhone/iPad over USB (gphoto2), or the macOS Photos library (osxphotos).

use crate::disk::{free_space, Space};
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

pub const IMAGE_EXTS: &[&str] = &[
    "heic", "heif", "jpg", "jpeg", "png", "dng", "tif", "tiff", "gif", "webp",
];
pub const VIDEO_EXTS: &[&str] = &["mov", "mp4", "m4v", "3gp", "avi"];

pub fn ext_of(p: &Path) -> String {
    p.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn is_image(p: &Path) -> bool {
    IMAGE_EXTS.contains(&ext_of(p).as_str())
}

pub fn is_video(p: &Path) -> bool {
    VIDEO_EXTS.contains(&ext_of(p).as_str())
}

/// True for files inside a Photos library bundle (previews/derivatives, never a drag's real source).
pub fn inside_photos_library(p: &Path) -> bool {
    p.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.to_ascii_lowercase().ends_with(".photoslibrary"))
    })
}

/// Photo or video. File contents win; the extension is the fallback, because Photos/AirDrop
/// exports and renamed files can carry a wrong (or no) extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
}

pub fn media_kind(p: &Path) -> Option<MediaKind> {
    let mut head = [0u8; 16];
    let n = std::fs::File::open(p)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
        .unwrap_or(0);
    if let Some(kind) = sniff(&head[..n]) {
        return Some(kind);
    }
    if is_image(p) {
        Some(MediaKind::Photo)
    } else if is_video(p) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// Identify common Apple/camera formats from their first bytes.
pub fn sniff(b: &[u8]) -> Option<MediaKind> {
    use MediaKind::{Photo, Video};
    if b.starts_with(&[0xFF, 0xD8, 0xFF])
        || b.starts_with(b"\x89PNG")
        || b.starts_with(b"GIF8")
        || b.starts_with(b"II*\0")
        || b.starts_with(b"MM\0*")
    {
        return Some(Photo);
    }
    if b.len() >= 12 && &b[..4] == b"RIFF" {
        return match &b[8..12] {
            b"WEBP" => Some(Photo),
            b"AVI " => Some(Video),
            _ => None,
        };
    }
    // older QuickTime files open with a movie atom instead of ftyp
    if b.len() >= 8
        && matches!(
            &b[4..8],
            b"moov" | b"mdat" | b"wide" | b"free" | b"skip" | b"pnot"
        )
    {
        return Some(Video);
    }
    if b.len() >= 12 && &b[4..8] == b"ftyp" {
        return Some(match &b[8..12] {
            b"heic" | b"heix" | b"heim" | b"heis" | b"mif1" | b"msf1" | b"avif" => Photo,
            _ => Video,
        });
    }
    None
}

/// Apps opened from Finder don't get the shell's PATH, so Homebrew's and MacPorts' tools would be
/// missing. Call once at startup, before other threads exist.
pub fn add_tool_folders() {
    let old = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&old).collect();
    for d in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"] {
        let d = PathBuf::from(d);
        if d.is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    if let Ok(new) = std::env::join_paths(dirs) {
        std::env::set_var("PATH", new);
    }
}

pub fn which(tool: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|d| d.join(tool).is_file()))
        .unwrap_or(false)
}

/// Every media file under `root`, sorted; skips hidden folders, `._` files and AAE sidecars.
pub fn scan_folder(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| is_image(p) || is_video(p))
        .collect();
    found.sort();
    found
}

/// Live Photos are a still plus a short .MOV with the same stem in the same folder.
/// `mode`: "both" keeps both, "still" drops the clip, "video" drops the still.
pub fn filter_live_photos(files: Vec<PathBuf>, mode: &str) -> Vec<PathBuf> {
    if mode == "both" {
        return files;
    }
    let mut groups: HashMap<(PathBuf, String), Vec<&PathBuf>> = HashMap::new();
    for f in &files {
        let stem = f
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        groups
            .entry((f.parent().unwrap_or(Path::new("")).to_path_buf(), stem))
            .or_default()
            .push(f);
    }
    let mut drop: HashSet<PathBuf> = HashSet::new();
    for members in groups.values() {
        let has_still = members.iter().any(|m| is_image(m));
        let has_clip = members.iter().any(|m| is_video(m));
        if has_still && has_clip {
            let drop_video = mode == "still";
            drop.extend(
                members
                    .iter()
                    .filter(|m| is_video(m) == drop_video)
                    .map(|m| (*m).clone()),
            );
        }
    }
    files.into_iter().filter(|f| !drop.contains(f)).collect()
}

/// Lines from `gphoto2 --auto-detect` naming attached cameras/phones.
pub fn detect_devices() -> Vec<String> {
    if !which("gphoto2") {
        return vec![];
    }
    let out = Command::new("gphoto2").arg("--auto-detect").output();
    out.map(|o| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .skip(2)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    })
    .unwrap_or_default()
}

fn show(cmd: &Command) -> String {
    let mut s = cmd.get_program().to_string_lossy().into_owned();
    for a in cmd.get_args() {
        s.push(' ');
        s.push_str(&a.to_string_lossy());
    }
    s
}

/// Copy every photo/video off an unlocked, trusted iPhone/iPad via PTP. Repeat runs are incremental.
pub fn pull_from_device(staging: &Path, dry_run: bool) -> Result<PathBuf> {
    if !which("gphoto2") {
        bail!("gphoto2 not found; install it (brew install gphoto2 / sudo apt install gphoto2)");
    }
    if detect_devices().is_empty() {
        bail!("no iPhone/iPad detected: connect by USB, unlock it and tap 'Trust'");
    }
    std::fs::create_dir_all(staging)?;
    let mut cmd = Command::new("gphoto2");
    cmd.args(["--get-all-files", "--skip-existing", "--filename"])
        .arg(staging.join("%f.%C"));
    if dry_run {
        println!("would run: {}", show(&cmd));
        return Ok(staging.into());
    }
    if cfg!(target_os = "macos") {
        // macOS's ptpcamerad holds the device; it restarts on its own later.
        let _ = Command::new("killall").arg("ptpcamerad").output();
    }
    if !cmd.status().context("running gphoto2")?.success() {
        bail!("gphoto2 import failed; keep the device unlocked and retry");
    }
    Ok(staging.into())
}

/// How `device` reaches an iPhone/iPad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Via {
    /// ifuse when it is installed and sees a device, else gphoto2
    #[default]
    Auto,
    /// PTP camera import (photos and videos in the camera roll)
    Gphoto2,
    /// Mount the device as a folder with libimobiledevice's ifuse
    Ifuse,
}

/// UDIDs of iPhones/iPads visible to libimobiledevice (`idevice_id -l`).
pub fn detect_ifuse_devices() -> Vec<String> {
    if !which("idevice_id") {
        return vec![];
    }
    Command::new("idevice_id")
        .arg("-l")
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

pub fn resolve_via(via: Via) -> Via {
    match via {
        Via::Auto if which("ifuse") && !detect_ifuse_devices().is_empty() => Via::Ifuse,
        Via::Auto => Via::Gphoto2,
        v => v,
    }
}

/// Copy media from a mounted iPhone/iPad (its DCIM folder, or `mount` itself when there is none)
/// into `staging`, keeping the `100APPLE/...` layout. Files already staged at the same size are
/// skipped. Returns (copied, skipped). The mount is only read.
pub fn copy_dcim(mount: &Path, staging: &Path) -> Result<(usize, usize)> {
    let dcim = mount.join("DCIM");
    let root = if dcim.is_dir() {
        dcim
    } else {
        mount.to_path_buf()
    };
    let (mut copied, mut skipped) = (0, 0);
    let mut todo = vec![];
    let mut needed = 0;
    for src in scan_folder(&root) {
        let dst = staging.join(src.strip_prefix(&root)?);
        let meta = std::fs::metadata(&src)?;
        if std::fs::metadata(&dst).is_ok_and(|d| d.len() == meta.len()) {
            skipped += 1;
            continue;
        }
        needed += meta.len();
        todo.push((src, dst, meta));
    }
    let space = free_space(staging).map(|free| Space { needed, free });
    if let Some(s) = space.filter(|s| s.is_short()) {
        eprintln!("warning: the import may not fit on this disk: {s}");
    }
    for (src, dst, meta) in todo {
        std::fs::create_dir_all(dst.parent().context("bad staging path")?)?;
        let name = dst.file_name().unwrap_or_default().to_string_lossy();
        let tmp = dst.with_file_name(format!(".{name}.part"));
        std::fs::copy(&src, &tmp).with_context(|| format!("copying {}", src.display()))?;
        if let Ok(m) = meta.modified() {
            // opened for reading: a copy of a read-only file is read-only too
            let _ = std::fs::File::open(&tmp).and_then(|f| f.set_modified(m));
        }
        std::fs::rename(&tmp, &dst)?;
        copied += 1;
    }
    Ok((copied, skipped))
}

pub(crate) fn unmount(mnt: &Path) {
    let status = if cfg!(target_os = "linux") && which("fusermount") {
        Command::new("fusermount").arg("-u").arg(mnt).status()
    } else {
        Command::new("umount").arg(mnt).status()
    };
    if status.is_ok_and(|s| s.success()) {
        let _ = std::fs::remove_dir(mnt);
    } else {
        eprintln!(
            "warning: could not unmount {0}; run: umount {0}",
            mnt.display()
        );
    }
}

/// Copy the camera roll off an unlocked, trusted iPhone/iPad mounted with ifuse, then unmount.
/// With `mount`, read an already-mounted folder and leave it mounted.
pub fn pull_via_ifuse(staging: &Path, mount: Option<&Path>, dry_run: bool) -> Result<PathBuf> {
    let report = |(copied, skipped): (usize, usize)| {
        eprintln!("staged {copied} new file(s) from the device ({skipped} already staged)");
    };
    if let Some(m) = mount {
        if !m.is_dir() {
            bail!("mount point not found: {}", m.display());
        }
        if dry_run {
            println!(
                "would copy media from {} to {}",
                m.display(),
                staging.display()
            );
            return Ok(staging.into());
        }
        std::fs::create_dir_all(staging)?;
        report(copy_dcim(m, staging)?);
        return Ok(staging.into());
    }
    if !which("ifuse") {
        bail!(
            "ifuse not found; install it (Linux: sudo apt install ifuse libimobiledevice-utils; \
             macOS: install macFUSE, then brew install gromgit/fuse/ifuse-mac) or use --via gphoto2"
        );
    }
    if detect_ifuse_devices().is_empty() {
        bail!("no iPhone/iPad seen by libimobiledevice: connect by USB, unlock it and tap 'Trust' (or use --via gphoto2)");
    }
    let mnt = staging.parent().unwrap_or(staging).join("ifuse-mount");
    let mut cmd = Command::new("ifuse");
    cmd.arg(&mnt);
    if dry_run {
        println!("would run: {}", show(&cmd));
        println!(
            "would copy {}/DCIM to {} and unmount",
            mnt.display(),
            staging.display()
        );
        return Ok(staging.into());
    }
    std::fs::create_dir_all(&mnt)?;
    std::fs::create_dir_all(staging)?;
    if !cmd.status().context("running ifuse")?.success() {
        let _ = std::fs::remove_dir(&mnt);
        bail!(
            "ifuse could not mount the device; keep it unlocked and retry (or use --via gphoto2)"
        );
    }
    let copied = copy_dcim(&mnt, staging);
    unmount(&mnt);
    report(copied?);
    Ok(staging.into())
}

pub struct PhotosQuery<'a> {
    pub albums: &'a [String],
    pub since: Option<&'a str>,
    pub library: Option<&'a Path>,
}

/// Export originals from Apple Photos with osxphotos, downloading iCloud originals on macOS.
pub fn export_photos_library(staging: &Path, q: &PhotosQuery, dry_run: bool) -> Result<PathBuf> {
    if !cfg!(target_os = "macos") && q.library.is_none() {
        bail!("Photos export needs macOS (or --library pointing at a copied .photoslibrary)");
    }
    if !which("osxphotos") {
        bail!("osxphotos not found; install it with: pipx install osxphotos (or brew install osxphotos)");
    }
    std::fs::create_dir_all(staging)?;
    let mut cmd = Command::new("osxphotos");
    cmd.arg("export")
        .arg(staging)
        .args(["--update", "--skip-edited", "--touch-file"]);
    if cfg!(target_os = "macos") {
        cmd.arg("--download-missing");
    }
    if let Some(lib) = q.library {
        cmd.arg("--library").arg(lib);
    }
    for album in q.albums {
        cmd.args(["--album", album]);
    }
    if let Some(since) = q.since {
        cmd.args(["--from-date", since]);
    }
    if dry_run {
        println!("would run: {}", show(&cmd));
        return Ok(staging.into());
    }
    if !cmd.status().context("running osxphotos")?.success() {
        bail!("osxphotos export failed");
    }
    Ok(staging.into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn photos_library_paths_are_detected() {
        use std::path::Path;
        assert!(super::inside_photos_library(Path::new(
            "/Users/g/Pictures/Photos Library.photoslibrary/resources/derivatives/A/abc_1_105_c.jpeg"
        )));
        assert!(!super::inside_photos_library(Path::new(
            "/Users/g/Desktop/IMG_0001.MOV"
        )));
    }

    use super::*;

    fn names(v: &[PathBuf]) -> Vec<String> {
        v.iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn sniffing() {
        use MediaKind::*;
        assert_eq!(sniff(b"\0\0\0\x18ftypheic\0\0"), Some(Photo));
        assert_eq!(sniff(b"\0\0\0\x14ftypqt  \0\0"), Some(Video));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE1]), Some(Photo));
        assert_eq!(sniff(b"hello world"), None);
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("export_noext");
        std::fs::write(&f, b"\0\0\0\x18ftypmp42\0\0").unwrap();
        assert_eq!(media_kind(&f), Some(Video));
        // contents beat a wrong extension, both ways
        let clip = d.path().join("IMG_0007.JPG");
        std::fs::write(&clip, b"\0\0\0\x14ftypqt  \0\0").unwrap();
        assert_eq!(media_kind(&clip), Some(Video));
        let still = d.path().join("IMG_0008.MOV");
        std::fs::write(&still, [0xFF, 0xD8, 0xFF, 0xE1]).unwrap();
        assert_eq!(media_kind(&still), Some(Photo));
        let old_qt = d.path().join("clip");
        std::fs::write(&old_qt, b"\0\0\0\x08wide\0\0").unwrap();
        assert_eq!(media_kind(&old_qt), Some(Video));
        // unreadable/missing file: extension decides
        assert_eq!(media_kind(Path::new("/no/such/IMG.HEIC")), Some(Photo));
    }

    #[test]
    fn scan_and_live_photos() {
        let d = tempfile::tempdir().unwrap();
        for f in [
            "DCIM/IMG_1.HEIC",
            "DCIM/IMG_1.MOV",
            "DCIM/IMG_2.MOV",
            "DCIM/IMG_1.AAE",
            ".hidden/x.jpg",
        ] {
            let p = d.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        let files = scan_folder(d.path());
        assert_eq!(names(&files), ["IMG_1.HEIC", "IMG_1.MOV", "IMG_2.MOV"]);
        assert_eq!(
            names(&filter_live_photos(files.clone(), "still")),
            ["IMG_1.HEIC", "IMG_2.MOV"]
        );
        assert_eq!(
            names(&filter_live_photos(files, "video")),
            ["IMG_1.MOV", "IMG_2.MOV"]
        );
    }

    #[test]
    fn copy_dcim_is_incremental_and_read_only() {
        let d = tempfile::tempdir().unwrap();
        let (mnt, staging) = (d.path().join("iphone"), d.path().join("staging"));
        for (f, body) in [
            ("DCIM/100APPLE/IMG_0001.HEIC", "a"),
            ("DCIM/100APPLE/IMG_0001.MOV", "bb"),
            ("DCIM/101APPLE/IMG_0002.MOV", "ccc"),
            ("DCIM/100APPLE/IMG_0001.AAE", "x"),
            ("iTunes_Control/iTunes/db", "x"),
        ] {
            let p = mnt.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        assert_eq!(copy_dcim(&mnt, &staging).unwrap(), (3, 0));
        assert_eq!(
            std::fs::read_to_string(staging.join("101APPLE/IMG_0002.MOV")).unwrap(),
            "ccc"
        );
        assert!(!staging.join("100APPLE/IMG_0001.AAE").exists());
        assert_eq!(copy_dcim(&mnt, &staging).unwrap(), (0, 3));
        // a changed (here: grown) file is copied again
        std::fs::write(mnt.join("DCIM/100APPLE/IMG_0001.MOV"), "bbbb").unwrap();
        assert_eq!(copy_dcim(&mnt, &staging).unwrap(), (1, 2));
        assert_eq!(
            std::fs::read_dir(mnt.join("DCIM/100APPLE"))
                .unwrap()
                .count(),
            3
        );
        assert_eq!(resolve_via(Via::Gphoto2), Via::Gphoto2);
    }
}
