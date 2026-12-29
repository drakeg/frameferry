//! Media sources: a folder or memory card, a phone or camera over USB, or the macOS Photos library.

use crate::disk::{free_space, Space};
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

pub const IMAGE_EXTS: &[&str] = &[
    "heic", "heif", "hif", "jpg", "jpeg", "png", "tif", "tiff", "gif", "webp",
];
/// Camera RAW: always copied unchanged, because photo editors develop these themselves.
pub const RAW_EXTS: &[&str] = &[
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "sr2", "srf", "raf", "rw2", "orf", "pef",
    "srw", "x3f", "gpr",
];
pub const VIDEO_EXTS: &[&str] = &[
    "mov", "mp4", "m4v", "3gp", "3g2", "avi", "mts", "m2ts", "mpg", "mpeg", "mkv", "webm", "mxf",
];

pub fn ext_of(p: &Path) -> String {
    p.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn is_raw(p: &Path) -> bool {
    RAW_EXTS.contains(&ext_of(p).as_str())
}

/// HEIC under any of its names; Canon, Sony and Fujifilm cameras write `.HIF`.
pub fn is_heic(p: &Path) -> bool {
    matches!(ext_of(p).as_str(), "heic" | "heif" | "hif")
}

pub fn is_image(p: &Path) -> bool {
    IMAGE_EXTS.contains(&ext_of(p).as_str()) || is_raw(p)
}

pub fn is_video(p: &Path) -> bool {
    VIDEO_EXTS.contains(&ext_of(p).as_str())
}

/// Camcorder streams (AVCHD, MPEG): ffmpeg can't jump to an exact time in these.
pub fn is_stream(p: &Path) -> bool {
    matches!(ext_of(p).as_str(), "mts" | "m2ts" | "mpg" | "mpeg")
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
        || b.starts_with(b"FUJIFILMCCD-RAW")
    {
        return Some(Photo);
    }
    if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(Video); // Matroska and WebM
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
            // "crx " is Canon's CR3
            b"heic" | b"heix" | b"heim" | b"heis" | b"mif1" | b"msf1" | b"avif" | b"crx " => Photo,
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

/// Sony cards keep previews and low-resolution copies of every clip beside the real ones.
fn is_camera_extra(e: &walkdir::DirEntry) -> bool {
    let above = e.path().parent().and_then(Path::file_name);
    e.file_type().is_dir()
        && above.is_some_and(|a| a == "M4ROOT")
        && (e.file_name() == "THMBNL" || e.file_name() == "SUB")
}

/// Every media file under `root`, sorted; skips hidden folders, `._` files, AAE sidecars and the
/// previews cameras store.
pub fn scan_folder(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = WalkDir::new(root)
        .into_iter()
        .filter_entry(|e| {
            let hidden = e.file_name().to_string_lossy().starts_with('.');
            e.depth() == 0 || !(hidden || is_camera_extra(e))
        })
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| is_image(p) || is_video(p))
        .collect();
    found.sort();
    found
}

/// Folders where phones and cameras put what they shoot.
const CAMERA_DIRS: &[&str] = &[
    "DCIM",
    "PRIVATE/AVCHD",
    "AVCHD",
    "PRIVATE/M4ROOT/CLIP",
    "M4ROOT/CLIP",
    "XDROOT/Clip",
    "MP_ROOT",
];

/// The camera folders of a memory card or a mounted phone; empty for any other folder.
pub fn camera_folders(root: &Path) -> Vec<PathBuf> {
    let here = |r: &Path| -> Vec<PathBuf> {
        let dirs = CAMERA_DIRS.iter().map(|d| r.join(d));
        dirs.filter(|d| d.is_dir()).collect()
    };
    let found = here(root);
    if !found.is_empty() {
        return found;
    }
    // a mounted Android phone shows its storages first ("Internal storage", "SD card")
    let mut storages: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("DCIM").is_dir() && p.join("Android").is_dir())
        .collect();
    storages.sort();
    storages.iter().flat_map(|s| here(s)).collect()
}

/// Media on a card or mounted phone: its camera folders, or all of `root` when it has none.
pub fn scan_card(root: &Path) -> Vec<PathBuf> {
    let folders = camera_folders(root);
    if folders.is_empty() {
        return scan_folder(root);
    }
    let mut found: Vec<PathBuf> = folders.iter().flat_map(|f| scan_folder(f)).collect();
    found.sort();
    found.dedup();
    found
}

/// `Internal storage/DCIM/Camera` -> `Camera`; paths without a DCIM folder stay whole.
pub fn below_dcim(rel: &Path) -> PathBuf {
    let parts: Vec<_> = rel
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .collect();
    let after = parts
        .iter()
        .rposition(|c| c.as_os_str() == "DCIM")
        .map_or(0, |i| i + 1);
    parts[after..].iter().collect()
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

/// How `device` reaches a phone or camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Via {
    /// ifuse when it is installed and sees a device, else gphoto2
    #[default]
    Auto,
    /// Camera import over USB (PTP/MTP): iPhone, iPad, Android and cameras
    Gphoto2,
    /// Mount an iPhone/iPad as a folder with libimobiledevice's ifuse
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

/// Copy media from a mounted phone or a card into `staging`, keeping the `100APPLE/...` layout.
/// Files already staged at the same size are skipped, and so are files last changed before `since`
/// (a Unix time). Returns (copied, skipped). The mount is only read.
pub fn copy_dcim(mount: &Path, staging: &Path, since: Option<i64>) -> Result<(usize, usize)> {
    let (mut copied, mut skipped) = (0, 0);
    let mut todo = vec![];
    let mut needed = 0;
    let mut taken = HashSet::new();
    for src in scan_card(mount) {
        let rel = src.strip_prefix(mount)?;
        let meta = std::fs::metadata(&src)?;
        if since.is_some_and(|s| unix_time(&meta).is_some_and(|t| t < s)) {
            continue;
        }
        let mut dst = staging.join(below_dcim(rel));
        if !taken.insert(dst.clone()) {
            dst = staging.join(rel); // the same name on the phone and on its memory card
        }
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

/// When a file was last changed, as a Unix time.
pub fn unix_time(meta: &std::fs::Metadata) -> Option<i64> {
    let t = meta.modified().ok()?;
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(d.as_secs()).ok()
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
/// A dry run copies nothing and returns what would happen.
pub fn pull_via_ifuse(
    staging: &Path,
    mount: Option<&Path>,
    since: Option<i64>,
    dry_run: bool,
) -> Result<Option<String>> {
    let report = |(copied, skipped): (usize, usize)| {
        eprintln!("staged {copied} new file(s) from the device ({skipped} already staged)");
    };
    if let Some(m) = mount {
        if !m.is_dir() {
            bail!("mount point not found: {}", m.display());
        }
        if dry_run {
            return Ok(Some(format!(
                "would copy media from {} to {}",
                m.display(),
                staging.display()
            )));
        }
        std::fs::create_dir_all(staging)?;
        report(copy_dcim(m, staging, since)?);
        return Ok(None);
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
        return Ok(Some(format!(
            "would run: {}\nwould copy {}/DCIM to {} and unmount",
            show(&cmd),
            mnt.display(),
            staging.display()
        )));
    }
    std::fs::create_dir_all(&mnt)?;
    std::fs::create_dir_all(staging)?;
    if !cmd.status().context("running ifuse")?.success() {
        let _ = std::fs::remove_dir(&mnt);
        bail!(
            "ifuse could not mount the device; keep it unlocked and retry (or use --via gphoto2)"
        );
    }
    let copied = copy_dcim(&mnt, staging, since);
    unmount(&mnt);
    report(copied?);
    Ok(None)
}

pub struct PhotosQuery<'a> {
    pub albums: &'a [String],
    pub since: Option<&'a str>,
    pub library: Option<&'a Path>,
}

/// Export originals from Apple Photos with osxphotos, downloading iCloud originals on macOS.
/// A dry run exports nothing and returns what would happen.
pub fn export_photos_library(
    staging: &Path,
    q: &PhotosQuery,
    dry_run: bool,
) -> Result<Option<String>> {
    if !cfg!(target_os = "macos") && q.library.is_none() {
        bail!("Photos export needs macOS (or --library pointing at a copied .photoslibrary)");
    }
    if !which("osxphotos") {
        bail!("osxphotos not found; install it with: pipx install osxphotos (or brew install osxphotos)");
    }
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
        return Ok(Some(format!("would run: {}", show(&cmd))));
    }
    std::fs::create_dir_all(staging)?;
    // stdout belongs to FrameFerry's own output, which may be a JSON report
    cmd.stdout(std::io::stderr());
    if !cmd.status().context("running osxphotos")?.success() {
        bail!("osxphotos export failed");
    }
    Ok(None)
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
        assert_eq!(copy_dcim(&mnt, &staging, None).unwrap(), (3, 0));
        assert_eq!(
            std::fs::read_to_string(staging.join("101APPLE/IMG_0002.MOV")).unwrap(),
            "ccc"
        );
        assert!(!staging.join("100APPLE/IMG_0001.AAE").exists());
        assert_eq!(copy_dcim(&mnt, &staging, None).unwrap(), (0, 3));
        // a changed (here: grown) file is copied again
        std::fs::write(mnt.join("DCIM/100APPLE/IMG_0001.MOV"), "bbbb").unwrap();
        assert_eq!(copy_dcim(&mnt, &staging, None).unwrap(), (1, 2));
        assert_eq!(
            std::fs::read_dir(mnt.join("DCIM/100APPLE"))
                .unwrap()
                .count(),
            3
        );
        assert_eq!(resolve_via(Via::Gphoto2), Via::Gphoto2);
    }

    fn touch(root: &Path, files: &[&str]) {
        for f in files {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, f).unwrap();
        }
    }

    #[test]
    fn camera_formats() {
        use MediaKind::*;
        assert_eq!(sniff(b"\0\0\0\x18ftypcrx \0\0"), Some(Photo));
        assert_eq!(sniff(b"FUJIFILMCCD-RAW 0201"), Some(Photo));
        assert_eq!(sniff(&[0x1A, 0x45, 0xDF, 0xA3, 1]), Some(Video));
        for f in ["a.CR3", "a.nef", "a.ARW", "a.HIF"] {
            assert_eq!(media_kind(Path::new(f)), Some(Photo), "{f}");
        }
        for f in ["a.MTS", "a.m2ts", "a.webm", "a.MXF"] {
            assert_eq!(media_kind(Path::new(f)), Some(Video), "{f}");
        }
        for f in ["GX010001.THM", "GL010001.LRV", "a.txt"] {
            assert_eq!(media_kind(Path::new(f)), None, "{f}");
        }
    }

    #[test]
    fn card_layouts() {
        let d = tempfile::tempdir().unwrap();
        let sony = d.path().join("sony");
        touch(
            &sony,
            &[
                "DCIM/100MSDCF/DSC00001.ARW",
                "PRIVATE/M4ROOT/CLIP/C0001.MP4",
                "PRIVATE/M4ROOT/SUB/C0001S03.MP4",
                "PRIVATE/M4ROOT/THMBNL/C0001T01.JPG",
                "PRIVATE/AVCHD/BDMV/STREAM/00000.MTS",
                "backup/other.jpg",
            ],
        );
        let found = scan_card(&sony);
        assert_eq!(names(&found), ["DSC00001.ARW", "00000.MTS", "C0001.MP4"]);
        // the whole card as an ordinary folder: still without previews and small copies
        assert_eq!(scan_folder(&sony).len(), 4);

        let android = d.path().join("mtp");
        touch(
            &android,
            &[
                "Internal storage/DCIM/Camera/PXL_1.mp4",
                "Internal storage/DCIM/.thumbnails/1.jpg",
                "Internal storage/Android/media/cover.jpg",
                "SD card/DCIM/Camera/PXL_1.mp4",
                "SD card/Android/x",
            ],
        );
        assert_eq!(scan_card(&android).len(), 2);
        let staging = d.path().join("staging");
        assert_eq!(copy_dcim(&android, &staging, None).unwrap(), (2, 0));
        assert!(staging.join("Camera/PXL_1.mp4").exists());
        assert!(staging.join("SD card/DCIM/Camera/PXL_1.mp4").exists());
        assert_eq!(copy_dcim(&android, &staging, None).unwrap(), (0, 2));
        let later = i64::MAX;
        assert_eq!(copy_dcim(&android, &staging, Some(later)).unwrap(), (0, 0));

        // a folder that merely holds a phone backup is read in full
        let mixed = d.path().join("mixed");
        touch(&mixed, &["phone/DCIM/a.jpg", "b.jpg"]);
        assert!(camera_folders(&mixed).is_empty());
        assert_eq!(scan_card(&mixed).len(), 2);
    }
}
