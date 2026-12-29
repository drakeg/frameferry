//! Look at what is on a connected phone or camera (or a mounted one, or a memory card) and copy
//! chosen items.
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
        sources::below_dcim(Path::new(&self.folder))
    }

    /// Identifies the item in the staging folder's index.
    fn id(&self) -> String {
        format!(
            "{}/{}:{}",
            self.folder,
            self.name,
            self.bytes.map_or_else(String::new, |b| b.to_string())
        )
    }

    /// Whether `file` can be a copy of this item, going by its size.
    fn is_copy(&self, file: &Path) -> bool {
        let Ok(m) = std::fs::metadata(file) else {
            return false;
        };
        self.bytes
            .is_none_or(|b| b.div_ceil(1024) == m.len().div_ceil(1024))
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

/// Something `Device` can open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    /// gphoto2's port, for a phone or camera connected by USB.
    pub port: Option<String>,
    /// The folder of a memory card or mounted phone.
    pub path: Option<PathBuf>,
}

impl Found {
    fn matches(&self, wanted: &str) -> bool {
        self.name.to_lowercase().contains(&wanted.to_lowercase())
            || self.port.as_deref() == Some(wanted)
            || self.path.as_deref() == Some(Path::new(wanted))
    }
}

/// Phones and cameras that gphoto2 sees.
pub fn connected() -> Vec<Found> {
    sources::detect_devices()
        .iter()
        .map(|l| split_detected(l))
        // gphoto2 lists memory cards too; `cards` knows them better
        .filter(|(_, port)| !port.as_ref().is_some_and(|p| p.starts_with("disk:")))
        .map(|(name, port)| Found {
            name,
            port,
            path: None,
        })
        .collect()
}

/// Memory cards and mounted phones: disks with a camera folder on them.
pub fn cards() -> Vec<Found> {
    let mut parents: Vec<PathBuf> = vec![];
    if cfg!(target_os = "macos") {
        parents.push("/Volumes".into());
    } else {
        if let Some(user) = std::env::var_os("USER") {
            parents.push(Path::new("/media").join(&user));
            parents.push(Path::new("/run/media").join(&user));
        }
        parents.push("/media".into());
        parents.push("/mnt".into());
        // where GNOME mounts Android phones
        if let Some(run) = std::env::var_os("XDG_RUNTIME_DIR") {
            parents.push(Path::new(&run).join("gvfs"));
        }
    }
    cards_in(&parents)
}

fn cards_in(parents: &[PathBuf]) -> Vec<Found> {
    let mut found: Vec<Found> = parents
        .iter()
        .flat_map(|p| std::fs::read_dir(p).into_iter().flatten().flatten())
        .map(|e| e.path())
        .filter(|p| !parents.contains(p) && !sources::camera_folders(p).is_empty())
        .map(|p| Found {
            name: folder_name(&p),
            port: None,
            path: Some(p),
        })
        .collect();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// A folder's name; GNOME's `mtp:host=Google_Pixel_7_1234` becomes `Google Pixel 7 1234`.
fn folder_name(path: &Path) -> String {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy()) else {
        return path.display().to_string();
    };
    match name.split_once(":host=") {
        Some((_, host)) => host.replace("%20", " ").replace('_', " "),
        None => name.into(),
    }
}

/// What came out of `Device::pull`.
#[derive(Debug, Default)]
pub struct Pulled {
    pub copied: usize,
    /// Copied by an earlier run.
    pub staged: usize,
    pub failed: Vec<String>,
}

/// Items still to be copied to a staging folder, and how many are there already.
pub struct Plan {
    pub todo: Vec<DeviceItem>,
    pub staged: usize,
}

impl Plan {
    pub fn bytes(&self) -> u64 {
        self.todo.iter().filter_map(|i| i.bytes).sum()
    }
}

/// Which staged file belongs to which item. The size alone doesn't tell: an iPhone that converts
/// to JPEG while copying announces the size of the HEIC.
const STAGED: &str = ".staged.json";

type Index = serde_json::Map<String, serde_json::Value>;

fn load_index(staging: &Path) -> Index {
    std::fs::read(staging.join(STAGED))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub const NOTHING_FOUND: &str =
    "No phone, camera or memory card found. Connect it by USB and unlock it. \
     iPhone or iPad: tap Trust. Android: choose File transfer or PTP in the USB notification.";

impl Device {
    /// The connected phone or camera; without one, `Via::Auto` takes the first memory card.
    pub fn open(via: Via, cancel: &AtomicBool) -> Result<Self> {
        Self::open_named(via, None, cancel)
    }

    /// Like `open`, for the device or card called `wanted` (part of the name, port or folder).
    pub fn open_named(via: Via, wanted: Option<&str>, cancel: &AtomicBool) -> Result<Self> {
        if wanted.is_none() && sources::resolve_via(via) == Via::Ifuse {
            match Self::mount(cancel) {
                Err(_) if via == Via::Auto && which("gphoto2") => {}
                r => return r,
            }
        }
        let fits = |f: &&Found| wanted.is_none_or(|w| f.matches(w));
        let usb = connected();
        if let Some(f) = usb.iter().find(fits) {
            return Ok(Self {
                name: f.name.clone(),
                access: Access::Ptp(f.port.clone().filter(|_| usb.len() > 1)),
            });
        }
        if via == Via::Auto {
            let cards = cards();
            if let Some(p) = cards.iter().find(fits).and_then(|f| f.path.as_deref()) {
                return Self::open_folder(p);
            }
        }
        if !which("gphoto2") {
            let how = if cfg!(target_os = "macos") {
                "brew install gphoto2"
            } else {
                "sudo apt install gphoto2"
            };
            bail!("Reading a phone or camera over USB needs gphoto2. Install it with: {how}");
        }
        match wanted {
            Some(w) => {
                bail!("No connected device is called {w:?}. `frameferry devices` lists them.")
            }
            None => bail!(NOTHING_FOUND),
        }
    }

    /// The opened folder; `None` for a USB connection or a phone mounted here.
    pub fn folder(&self) -> Option<&Path> {
        match &self.access {
            Access::Folder(root, false) => Some(root),
            _ => None,
        }
    }

    /// What `pull` would copy. Items from before `since` (a Unix time) are left out.
    pub fn plan(&self, staging: &Path, since: Option<i64>, cancel: &AtomicBool) -> Result<Plan> {
        let mut items = self.list(cancel)?;
        items.retain(|i| !matches!((i.taken, since), (Some(t), Some(s)) if t < s));
        // a fixed order, so items with the same name are matched the same way every time
        items.sort_by(|a, b| (&a.folder, &a.name).cmp(&(&b.folder, &b.name)));
        let all = items.len();
        let index = load_index(staging);
        let mut claimed = HashSet::new();
        items.retain(|item| {
            let known = index.get(&item.id()).and_then(|v| v.as_str());
            if let Some(p) = known.map(|p| staging.join(p)).filter(|p| p.exists()) {
                claimed.insert(p);
                return false;
            }
            let dir = staging.join(item.local_folder());
            // versions before 0.6 put everything into one folder
            let old = staging.join(&item.name);
            let there = numbered(&dir, &item.name)
                .take_while(|p| p.exists())
                .chain(std::iter::once(old))
                .find(|p| !claimed.contains(p) && item.is_copy(p));
            match there {
                Some(p) => !claimed.insert(p),
                None => true,
            }
        });
        Ok(Plan {
            staged: all - items.len(),
            todo: items,
        })
    }

    /// Copy everything that isn't in `staging` yet. `on` gets the bytes copied so far.
    pub fn pull(
        &self,
        plan: &Plan,
        staging: &Path,
        cancel: &AtomicBool,
        on: &mut dyn FnMut(u64),
    ) -> Result<Pulled> {
        std::fs::create_dir_all(staging)?;
        let mut r = Pulled {
            staged: plan.staged,
            ..Default::default()
        };
        if plan.todo.is_empty() {
            return Ok(r);
        }
        let got = self.fetch(&plan.todo, staging, cancel, on)?;
        let mut index = load_index(staging);
        for (n, path) in &got.files {
            let rel = path.strip_prefix(staging).unwrap_or(path);
            index.insert(plan.todo[*n].id(), rel.to_string_lossy().into());
        }
        let tmp = staging.join(format!("{STAGED}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec(&index)?)?;
        std::fs::rename(tmp, staging.join(STAGED))?;
        r.copied = got.files.len();
        r.failed = got
            .failed
            .into_iter()
            .map(|(n, e)| format!("{} could not be copied: {e}", plan.todo[n].name))
            .collect();
        Ok(r)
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
            name: folder_name(root),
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
            let free = numbered(&dir, &item.name)
                .find(|p| taken.insert(p.to_string_lossy().to_lowercase()) && !p.exists());
            free.context("no free name")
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

/// `a.jpg`, `a_1.jpg`, `a_2.jpg`, ... in `dir`.
fn numbered<'a>(dir: &'a Path, name: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    let more = (1..).map(move |n: u32| dir.join(format!("{stem}_{n}.{ext}")));
    std::iter::once(dir.join(name)).chain(more)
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
            // "Google Inc Pixel 7 (MTP+ADB)", "Apple iPhone (PTP mode)"
            let name = name.trim();
            let plain = name
                .rsplit_once(" (")
                .filter(|(_, mode)| mode.starts_with("MTP") || mode.starts_with("PTP"));
            let name = plain.map_or(name, |(n, _)| n.trim());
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
        } else if folder
            .split('/')
            .any(|f| f == "Android" || f.starts_with('.'))
        {
            // app data and preview caches of Android phones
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
    let mut items = vec![];
    for path in sources::scan_card(root) {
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
            taken: sources::unix_time(&meta),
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
There is 1 file in folder '/store_00010001/Android/media/com.app'.
#7     cover.jpg                   rd    1 KB image/jpeg 5
There is 1 file in folder '/store_00010001/DCIM/.thumbnails'.
#8     123.jpg                     rd    1 KB image/jpeg 5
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
        assert_eq!(
            split_detected("Google Inc Pixel 7/7 Pro (MTP+ADB)     usb:020,004").0,
            "Google Inc Pixel 7/7 Pro"
        );
        assert_eq!(
            split_detected("Canon EOS R6 (tethered)     usb:020,004").0,
            "Canon EOS R6 (tethered)"
        );
        let e = explain("\n*** Error ***\nCould not claim\n*** Error (-53: 'Could not claim the USB device') ***\n");
        assert!(e.contains("Another app") && e.contains("-53"), "{e}");
    }

    #[test]
    fn cards_are_found() {
        let d = tempfile::tempdir().unwrap();
        let (media, user) = (d.path().join("media"), d.path().join("media/greg"));
        for dir in [
            "greg/EOS_DIGITAL/DCIM/100CANON",
            "greg/BACKUP/Documents",
            "mtp:host=Google_Pixel_7/Internal storage/DCIM",
            "mtp:host=Google_Pixel_7/Internal storage/Android",
        ] {
            std::fs::create_dir_all(media.join(dir)).unwrap();
        }
        let found = cards_in(&[media, user.clone()]);
        let names: Vec<&str> = found.iter().map(|f| &*f.name).collect();
        assert_eq!(names, ["EOS_DIGITAL", "Google Pixel 7"]);
        assert!(found[0].matches("eos") && !found[0].matches("pixel"));
        assert!(found[0].matches(user.join("EOS_DIGITAL").to_str().unwrap()));
    }

    #[test]
    fn pull_is_incremental() {
        let d = tempfile::tempdir().unwrap();
        let (card, staging) = (d.path().join("card"), d.path().join("staging"));
        for (f, body) in [
            ("DCIM/100CANON/IMG_1.CR3", "a"),
            ("PRIVATE/AVCHD/BDMV/STREAM/00001.MTS", "b"),
        ] {
            let p = card.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        let go = AtomicBool::new(false);
        let dev = Device::open_folder(&card).unwrap();
        let run = || {
            let plan = dev.plan(&staging, None, &go).unwrap();
            let r = dev.pull(&plan, &staging, &go, &mut |_| {}).unwrap();
            assert!(r.failed.is_empty(), "{r:?}");
            (r.copied, r.staged)
        };
        assert_eq!(run(), (2, 0));
        let first = staging.join("100CANON/IMG_1.CR3");
        assert!(first.exists());
        assert_eq!(run(), (0, 2));
        // another size than announced, as with an iPhone's JPEG conversion: not copied again
        std::fs::write(&first, "a".repeat(9000)).unwrap();
        assert_eq!(run(), (0, 2));
        // the camera's counter started again: same name, other picture
        std::fs::write(card.join("DCIM/100CANON/IMG_1.CR3"), "x".repeat(5000)).unwrap();
        assert_eq!(run(), (1, 1));
        assert!(staging.join("100CANON/IMG_1_1.CR3").exists());
        assert_eq!(run(), (0, 2));
        assert_eq!(dev.plan(&staging, Some(i64::MAX), &go).unwrap().staged, 0);
        // copies made by versions before 0.6
        let old = d.path().join("old");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("00001.MTS"), "b").unwrap();
        let plan = dev.plan(&old, None, &go).unwrap();
        assert_eq!((plan.staged, plan.todo.len()), (1, 1));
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
