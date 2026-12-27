//! Look at what is on a connected iPhone/iPad (or a mounted one, or a card) and copy chosen items.
//! The device is only ever read.

use crate::disk::{free_space, human};
use crate::sources::{self, is_image, is_video, which, MediaKind, Via};
use crate::thumbs;
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

/// One photo or video on the device.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceItem {
    /// Folder as the device names it: a gphoto2 folder, or a path below the opened folder.
    pub folder: String,
    pub name: String,
    pub kind: MediaKind,
    /// gphoto2 only reports whole kilobytes, rounded up.
    pub bytes: Option<u64>,
    /// Date taken, as a Unix time.
    pub taken: Option<i64>,
}

impl DeviceItem {
    /// Recognizes an item that was imported before, however the device was reached.
    pub fn key(&self) -> String {
        match self.bytes {
            Some(b) => format!("{}:{}", self.name, b.div_ceil(1024)),
            None => format!("{}/{}", self.folder, self.name),
        }
    }

    /// `100APPLE`: the part below DCIM, safe to use as a relative path.
    fn local_folder(&self) -> PathBuf {
        let parts: Vec<&str> = self
            .folder
            .split('/')
            .filter(|p| !matches!(*p, "" | "." | ".."))
            .collect();
        let after = parts
            .iter()
            .rposition(|p| *p == "DCIM")
            .map_or(0, |i| i + 1);
        parts[after..].iter().collect()
    }
}

fn kind_of(name: &str) -> Option<MediaKind> {
    let p = Path::new(name);
    if is_image(p) {
        Some(MediaKind::Photo)
    } else if is_video(p) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// Indexes of the short clips that belong to Live Photos (same folder and name as a still).
pub fn live_clips(items: &[DeviceItem]) -> HashSet<usize> {
    let id = |i: &DeviceItem| (i.folder.clone(), stem(&i.name).to_lowercase());
    let stills: HashSet<_> = items
        .iter()
        .filter(|i| i.kind == MediaKind::Photo)
        .map(id)
        .collect();
    items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.kind == MediaKind::Video && stills.contains(&id(i)))
        .map(|(n, _)| n)
        .collect()
}

enum Access {
    /// gphoto2, with the port when several devices are connected.
    Ptp(Option<String>),
    /// A folder; `true` when it is an ifuse mount made here, to be unmounted at the end.
    Folder(PathBuf, bool),
}

pub struct Device {
    pub name: String,
    access: Access,
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Access::Folder(root, true) = &self.access {
            sources::unmount(root);
        }
    }
}

/// What came out of a copy.
#[derive(Debug, Default)]
pub struct Fetched {
    /// Index into the requested items, and the local copy.
    pub files: Vec<(usize, PathBuf)>,
    pub failed: Vec<(usize, String)>,
}

/// Items handed to one gphoto2 call; each call has to connect to the phone again.
const BATCH: usize = 16;

impl Device {
    /// The connected iPhone/iPad.
    pub fn open(via: Via, cancel: &AtomicBool) -> Result<Self> {
        if sources::resolve_via(via) == Via::Ifuse {
            match Self::mount(cancel) {
                Err(_) if via == Via::Auto && which("gphoto2") => {}
                r => return r,
            }
        }
        if !which("gphoto2") {
            let how = if cfg!(target_os = "macos") {
                "brew install gphoto2"
            } else {
                "sudo apt install gphoto2"
            };
            bail!("Reading an iPhone or iPad needs gphoto2. Install it with: {how}");
        }
        let found = sources::detect_devices();
        // cards and disks are listed as well
        let usb: Vec<&String> = found.iter().filter(|l| l.contains("usb:")).collect();
        let Some(line) = usb.first().copied().or(found.first()) else {
            bail!("No iPhone or iPad found. Connect it by USB, unlock it and tap Trust.");
        };
        let (name, port) = split_detected(line);
        Ok(Self {
            name,
            access: Access::Ptp(port.filter(|_| found.len() > 1)),
        })
    }

    fn mount(cancel: &AtomicBool) -> Result<Self> {
        let dir = std::env::temp_dir().join(format!("frameferry-mount-{}", unique()));
        std::fs::create_dir_all(&dir)?;
        let mut cmd = Command::new("ifuse");
        cmd.arg(&dir);
        match run(cmd, cancel, &mut || {}) {
            Ok(o) if o.ok => Ok(Self {
                name: "iPhone or iPad".into(),
                access: Access::Folder(dir, true),
            }),
            r => {
                let _ = std::fs::remove_dir(&dir);
                r?;
                bail!("The device could not be mounted. Keep it unlocked and try again.");
            }
        }
    }

    /// A mounted device, camera card or any other folder.
    pub fn open_folder(root: &Path) -> Result<Self> {
        if !root.is_dir() {
            bail!("{} is not a folder", root.display());
        }
        Ok(Self {
            name: root.file_name().map_or_else(
                || root.display().to_string(),
                |n| n.to_string_lossy().into(),
            ),
            access: Access::Folder(root.into(), false),
        })
    }

    /// Everything on the device, newest first.
    pub fn list(&self, cancel: &AtomicBool) -> Result<Vec<DeviceItem>> {
        let mut items = match &self.access {
            Access::Ptp(port) => {
                let mut cmd = gphoto2(port);
                cmd.arg("--list-files");
                let o = run(cmd, cancel, &mut || {})?;
                if !o.ok {
                    bail!("{}", explain(&o.err));
                }
                parse_listing(&o.out)
            }
            Access::Folder(root, _) => list_folder(root, cancel)?,
        };
        items.sort_by(|a, b| (b.taken, &b.folder, &b.name).cmp(&(a.taken, &a.folder, &a.name)));
        Ok(items)
    }

    /// Previews (`thumbs::SIDE` square RGBA) of some items, reported as they arrive.
    pub fn thumbs(
        &self,
        items: &[DeviceItem],
        cancel: &AtomicBool,
        on: &mut dyn FnMut(usize, Option<Vec<u8>>),
    ) -> Result<()> {
        match &self.access {
            Access::Folder(root, _) => {
                for (i, item) in items.iter().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let path = root.join(&item.folder).join(&item.name);
                    on(i, thumbs::thumbnail(&path, item.kind).ok());
                }
            }
            Access::Ptp(port) => {
                let work = Scratch::new(&std::env::temp_dir())?;
                let get = Get {
                    port,
                    what: "--get-thumbnail",
                    work: &work.0,
                    cancel,
                };
                get.all(items, &mut |i, file| {
                    on(i, file.ok().and_then(|f| thumbs::small_jpeg(&f).ok()));
                })?;
            }
        }
        Ok(())
    }

    /// Copy `items` into `dest`, keeping their folders and dates. `on` gets the bytes copied so far.
    /// Failed items are reported in the result; an error means that nothing could be copied.
    pub fn fetch(
        &self,
        items: &[DeviceItem],
        dest: &Path,
        cancel: &AtomicBool,
        on: &mut dyn FnMut(u64),
    ) -> Result<Fetched> {
        let needed: u64 = items.iter().filter_map(|i| i.bytes).sum();
        if let Some(free) = free_space(dest).filter(|f| *f < needed) {
            bail!(
                "Not enough disk space: these items need {}, and {} is free.",
                human(needed),
                human(free)
            );
        }
        std::fs::create_dir_all(dest)?;
        let mut got = Fetched::default();
        let mut copied = 0;
        let mut taken = HashSet::new();
        let mut target = |item: &DeviceItem| -> Result<PathBuf> {
            let dir = dest.join(item.local_folder());
            std::fs::create_dir_all(&dir)?;
            // two storages can both have a 100APPLE/IMG_0001.JPG
            let (stem, ext) = item.name.rsplit_once('.').unwrap_or((&item.name, ""));
            let mut path = dir.join(&item.name);
            let mut n = 1;
            while !taken.insert(path.to_string_lossy().to_lowercase()) || path.exists() {
                path = dir.join(format!("{stem}_{n}.{ext}"));
                n += 1;
            }
            Ok(path)
        };
        match &self.access {
            Access::Folder(root, _) => {
                for (i, item) in items.iter().enumerate() {
                    let src = root.join(&item.folder).join(&item.name);
                    let r = target(item).and_then(|dst| {
                        copy(&src, &dst, cancel, &mut |n| on(copied + n))?;
                        Ok(dst)
                    });
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    match r {
                        Ok(dst) => got.files.push((i, dst)),
                        Err(e) => got.failed.push((i, format!("{e:#}"))),
                    }
                    copied += item.bytes.unwrap_or(0);
                    on(copied);
                }
            }
            Access::Ptp(port) => {
                // on the output disk: phone videos can be bigger than a RAM-backed /tmp
                let work = Scratch::new(dest)?;
                let get = Get {
                    port,
                    what: "--get-file",
                    work: &work.0,
                    cancel,
                };
                let all = get.all(items, &mut |i, file| {
                    let item = &items[i];
                    let r = file.and_then(|f| {
                        let dst = target(item)?;
                        if let Some(t) = item.taken.and_then(|t| u64::try_from(t).ok()) {
                            let when = UNIX_EPOCH + Duration::from_secs(t);
                            let _ = std::fs::File::open(&f).and_then(|h| h.set_modified(when));
                        }
                        std::fs::rename(&f, &dst)?;
                        Ok(dst)
                    });
                    match r {
                        Ok(dst) => got.files.push((i, dst)),
                        Err(e) => got.failed.push((i, format!("{e:#}"))),
                    }
                    copied += item.bytes.unwrap_or(0);
                    on(copied);
                });
                if let Err(e) = all {
                    if got.files.is_empty() {
                        return Err(e);
                    }
                    // the phone went away: keep what arrived and report the rest
                    let known: HashSet<usize> = got
                        .files
                        .iter()
                        .map(|f| f.0)
                        .chain(got.failed.iter().map(|f| f.0))
                        .collect();
                    let rest = (0..items.len()).filter(|i| !known.contains(i));
                    got.failed.extend(rest.map(|i| (i, format!("{e:#}"))));
                }
            }
        }
        got.files.sort();
        Ok(got)
    }
}

fn unique() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// A working folder that disappears again.
struct Scratch(PathBuf);

impl Scratch {
    fn new(parent: &Path) -> Result<Self> {
        let dir = parent.join(format!(".frameferry-get-{}", unique()));
        // must be new: whatever is found in it afterwards came from the device
        std::fs::create_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn gphoto2(port: &Option<String>) -> Command {
    if cfg!(target_os = "macos") {
        // macOS's ptpcamerad grabs the phone again and again
        let _ = Command::new("killall")
            .arg("ptpcamerad")
            .stderr(Stdio::null())
            .status();
    }
    let mut cmd = Command::new("gphoto2");
    cmd.env("LC_ALL", "C").env("LANGUAGE", "C"); // the output is parsed
    if let Some(p) = port {
        cmd.args(["--port", p]);
    }
    cmd
}

/// File name without extension.
fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// Gets files or previews off the device with gphoto2, several per call.
struct Get<'a> {
    port: &'a Option<String>,
    what: &'a str,
    work: &'a Path,
    cancel: &'a AtomicBool,
}

impl Get<'_> {
    /// Calls `on` once per item, except for those left when cancelled. A file is only there
    /// during the call.
    fn all(&self, items: &[DeviceItem], on: &mut dyn FnMut(usize, Result<PathBuf>)) -> Result<()> {
        let mut folders: Vec<(&str, Vec<usize>)> = vec![];
        let mut at: HashMap<&str, usize> = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            let n = *at.entry(&item.folder).or_insert_with(|| {
                folders.push((&item.folder, vec![]));
                folders.len() - 1
            });
            folders[n].1.push(i);
        }
        let mut stuck = 0;
        for (folder, mut left) in folders {
            while !left.is_empty() {
                // files are told apart by stem: previews can get another extension than the item,
                // and gphoto2 names all files of one call by the same pattern
                let mut stems = HashSet::new();
                let batch: Vec<usize> = left
                    .iter()
                    .filter(|i| stems.insert(stem(&items[**i].name).to_lowercase()))
                    .take(BATCH)
                    .copied()
                    .collect();
                let mut cmd = gphoto2(self.port);
                // gphoto2 writes a temp file to the current folder first
                cmd.current_dir(self.work)
                    // without this gphoto2 waits for an answer when a file exists
                    .args(["--force-overwrite", "--filename", "%f.%C"])
                    .args(["--folder", folder]);
                for i in &batch {
                    cmd.args([self.what, &items[*i].name]);
                }
                let mut seen: Vec<usize> = vec![];
                let mut collect = |last: bool, seen: &mut Vec<usize>| {
                    let files: HashMap<String, PathBuf> = std::fs::read_dir(self.work)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|e| {
                            let name = e.file_name().into_string().ok()?;
                            Some((stem(&name).to_lowercase(), e.path()))
                        })
                        .collect();
                    let ready: Vec<(usize, &PathBuf)> = batch
                        .iter()
                        .filter(|i| !seen.contains(i))
                        .filter_map(|i| {
                            Some((*i, files.get(&stem(&items[*i].name).to_lowercase())?))
                        })
                        .collect();
                    // the newest one may still be written
                    let n = if last {
                        ready.len()
                    } else {
                        ready.len().saturating_sub(1)
                    };
                    for (i, file) in &ready[..n] {
                        seen.push(*i);
                        on(*i, Ok((*file).clone()));
                        let _ = std::fs::remove_file(file);
                    }
                };
                let r = run(cmd, self.cancel, &mut || collect(false, &mut seen));
                if self.cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let o = r?;
                collect(true, &mut seen);
                let progress = !seen.is_empty();
                left.retain(|i| !seen.contains(i));
                if progress {
                    stuck = 0;
                    continue; // whatever is missing gets another try
                }
                // nothing arrived: the first one is the culprit
                stuck += 1;
                let error = explain(&o.err);
                on(left.remove(0), Err(anyhow::anyhow!(error.clone())));
                if stuck >= 3 && !o.ok {
                    bail!("{error}"); // the device is gone or locked
                }
            }
        }
        Ok(())
    }
}

struct Output {
    ok: bool,
    out: String,
    err: String,
}

/// Run a tool to the end, calling `tick` meanwhile; killed when `cancel` is set.
fn run(mut cmd: Command, cancel: &AtomicBool, tick: &mut dyn FnMut()) -> Result<Output> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {name}"))?;
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = vec![];
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as _));
    let err = read(child.stderr.take().map(|p| Box::new(p) as _));
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("cancelled");
        }
        tick();
        std::thread::sleep(Duration::from_millis(40));
    };
    // ifuse stays in the background and may keep the pipes open
    if name == "ifuse" {
        return Ok(Output {
            ok: status.success(),
            out: String::new(),
            err: String::new(),
        });
    }
    Ok(Output {
        ok: status.success(),
        out: out.join().unwrap_or_default(),
        err: err.join().unwrap_or_default(),
    })
}

/// gphoto2's errors in words that say what to do.
fn explain(stderr: &str) -> String {
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("*** Error ("))
        .or_else(|| {
            stderr
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("***"))
        })
        .unwrap_or("the device did not answer")
        .trim_matches(['*', ' ']);
    let hint = if line.contains("(-53") {
        "Another app is using the device. Close Photos, Image Capture or the file manager's view of it, then try again."
    } else {
        "Keep the device unlocked and connected, then try again."
    };
    format!("{hint} ({line})")
}

/// Name and port from a line of `gphoto2 --auto-detect`.
fn split_detected(line: &str) -> (String, Option<String>) {
    match line.trim().rsplit_once(char::is_whitespace) {
        Some((name, port)) if port.contains(':') => {
            let name = name.trim().trim_end_matches("(PTP mode)").trim();
            (name.into(), Some(port.into()))
        }
        _ => (line.trim().into(), None),
    }
}

/// Photos and videos in the output of `gphoto2 --list-files`.
fn parse_listing(out: &str) -> Vec<DeviceItem> {
    let mut folder = String::new();
    let mut items = vec![];
    for line in out.lines() {
        if let Some((_, f)) = line.split_once(" in folder '") {
            folder = f
                .trim_end()
                .trim_end_matches('.')
                .trim_end_matches('\'')
                .into();
        } else if let Some(mut item) = line.strip_prefix('#').and_then(parse_entry) {
            item.folder.clone_from(&folder);
            items.push(item);
        }
    }
    items
}

/// `12    IMG_0001.HEIC               rd  1838 KB 4032x3024 image/heif 1700000000`
fn parse_entry(line: &str) -> Option<DeviceItem> {
    let rest = line
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start();
    // names can hold spaces; the read/delete flags end them
    let flags = [" rd", " r-", " -d", " --"]
        .iter()
        .filter_map(|f| rest.rfind(&format!("{f} ")))
        .max();
    let (name, info) = match flags {
        Some(at) => (rest[..at].trim_end(), &rest[at + 3..]),
        None => (rest.trim_end(), ""),
    };
    // a device could send anything; this becomes a file name
    if name.contains('/') || name.starts_with('.') {
        return None;
    }
    let words: Vec<&str> = info.split_whitespace().collect();
    let kb = words
        .iter()
        .position(|w| *w == "KB")
        .and_then(|i| words.get(i.checked_sub(1)?)?.parse::<u64>().ok());
    let taken = words
        .last()
        .and_then(|w| w.parse::<i64>().ok())
        .filter(|t| *t > 0);
    Some(DeviceItem {
        folder: String::new(),
        name: name.into(),
        kind: kind_of(name)?,
        bytes: kb.map(|k| k.saturating_mul(1024)),
        taken,
    })
}

fn list_folder(root: &Path, cancel: &AtomicBool) -> Result<Vec<DeviceItem>> {
    let dcim = root.join("DCIM");
    let start = if dcim.is_dir() { &dcim } else { root };
    let mut items = vec![];
    for path in sources::scan_folder(start) {
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
            continue;
        };
        let (Some(name), Some(folder)) = (
            name.to_str(),
            dir.strip_prefix(root).ok().and_then(Path::to_str),
        ) else {
            continue;
        };
        let (Some(kind), Ok(meta)) = (kind_of(name), std::fs::metadata(&path)) else {
            continue;
        };
        items.push(DeviceItem {
            folder: folder.into(),
            name: name.into(),
            kind,
            bytes: Some(meta.len()),
            taken: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64),
        });
    }
    Ok(items)
}

/// Copy through a `.part` file; `on` gets the bytes written so far.
fn copy(src: &Path, dst: &Path, cancel: &AtomicBool, on: &mut dyn FnMut(u64)) -> Result<()> {
    let name = dst.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dst.with_file_name(format!(".{name}.part"));
    let r = (|| {
        let mut from =
            std::fs::File::open(src).with_context(|| format!("reading {}", src.display()))?;
        let mut to = std::fs::File::create(&tmp)?;
        let mut buf = vec![0; 1 << 20];
        let mut done = 0;
        loop {
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            to.write_all(&buf[..n])?;
            done += n as u64;
            on(done);
            if cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
        }
        if let Ok(t) = from.metadata().and_then(|m| m.modified()) {
            let _ = to.set_modified(t);
        }
        std::fs::rename(&tmp, dst)?;
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Keys of the items imported and converted before, for the "new only" filter.
#[derive(Debug, Default)]
pub struct Imported {
    path: Option<PathBuf>,
    keys: HashSet<String>,
}

impl Imported {
    /// Missing or damaged files count as "nothing imported yet".
    pub fn load(path: Option<PathBuf>) -> Self {
        let keys = path
            .as_ref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| {
                Some(
                    v.as_array()?
                        .iter()
                        .filter_map(|k| k.as_str().map(Into::into))
                        .collect(),
                )
            })
            .unwrap_or_default();
        Self { path, keys }
    }

    pub fn has(&self, item: &DeviceItem) -> bool {
        self.keys.contains(&item.key())
    }

    pub fn add(&mut self, key: String) -> std::io::Result<()> {
        if !self.keys.insert(key) {
            return Ok(());
        }
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut keys: Vec<&String> = self.keys.iter().collect();
        keys.sort();
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&keys)?)?;
        std::fs::rename(tmp, path)
    }
}

/// Where picked items are copied before they are converted.
fn picked_dir(out_dir: &Path) -> PathBuf {
    out_dir.join(".frameferry/picked")
}

/// A fresh folder for one import, on the output disk.
pub fn picked_dest(out_dir: &Path) -> PathBuf {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%3f").to_string();
    picked_dir(out_dir).join(stamp)
}

/// Delete copies from sessions more than a day ago. The originals are still on the device.
pub fn remove_stale_picks(out_dir: &Path) {
    crate::photos::remove_older_than(&picked_dir(out_dir), Duration::from_secs(24 * 3600));
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = "\
There is no file in folder '/'.
There are 3 files in folder '/store_00010001/DCIM/100APPLE'.
#1     IMG_0001.HEIC               rd  1838 KB 4032x3024 image/heif 1700000000
#2     IMG_0001.MOV                r-  3000 KB video/quicktime 1700000001
#3     IMG_0001.AAE                rd     1 KB application/octet-stream 1700000001
There is 1 file in folder '/store_00010001/DCIM/202612_a'.
#4     My clip rd 2.MOV            rd 12000 KB video/quicktime 1700000500
#5     IMG_9.JPG
#6     ../../evil.jpg              rd    1 KB image/jpeg 5
";

    #[test]
    fn listing() {
        let items = parse_listing(LISTING);
        let names: Vec<&str> = items.iter().map(|i| &*i.name).collect();
        assert_eq!(
            names,
            [
                "IMG_0001.HEIC",
                "IMG_0001.MOV",
                "My clip rd 2.MOV",
                "IMG_9.JPG"
            ]
        );
        assert_eq!(items[0].bytes, Some(1838 * 1024));
        assert_eq!(items[0].taken, Some(1_700_000_000));
        assert_eq!(items[0].folder, "/store_00010001/DCIM/100APPLE");
        assert_eq!(items[0].local_folder(), Path::new("100APPLE"));
        assert_eq!(items[2].kind, MediaKind::Video);
        assert_eq!((items[3].bytes, items[3].taken), (None, None));
        assert_eq!(live_clips(&items), HashSet::from([1]));
    }

    #[test]
    fn keys_match_across_access_methods() {
        let mut a = parse_listing(LISTING).remove(0);
        let key = a.key();
        a.bytes = Some(1838 * 1024 - 300); // exact size from a mounted device
        a.folder = "DCIM/100APPLE".into();
        assert_eq!(a.key(), key);
    }

    #[test]
    fn detected_devices_and_errors() {
        assert_eq!(
            split_detected("Apple iPhone (PTP mode)        usb:001,005"),
            ("Apple iPhone".into(), Some("usb:001,005".into()))
        );
        let e = explain("\n*** Error ***\nCould not claim\n*** Error (-53: 'Could not claim the USB device') ***\n");
        assert!(e.contains("Another app") && e.contains("-53"), "{e}");
    }

    #[test]
    fn imported_items_are_remembered() {
        let d = tempfile::tempdir().unwrap();
        let p = Some(d.path().join("a/imported.json"));
        let item = parse_listing(LISTING).remove(0);
        let mut i = Imported::load(p.clone());
        assert!(!i.has(&item));
        i.add(item.key()).unwrap();
        assert!(Imported::load(p.clone()).has(&item));
        std::fs::write(p.as_ref().unwrap(), "{broken").unwrap();
        assert!(!Imported::load(p).has(&item));
    }
}
