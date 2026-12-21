//! FrameFerry desktop app: drop photos/videos (from Photos, Finder or a file manager) or pick them,
//! then convert each one to the right editor-friendly format.

#[cfg(target_os = "macos")]
mod macos;

use eframe::egui;
use frameferry::convert::{self, Event, Kind, Layout, Options, SlowMo};
use frameferry::presets::PRESETS;
use frameferry::sources::{self, media_kind, MediaKind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};

const PICK_EXTS: &[&str] = &[
    "heic", "heif", "jpg", "jpeg", "png", "dng", "tif", "tiff", "gif", "webp", "mov", "mp4", "m4v",
    "3gp", "avi", "HEIC", "HEIF", "JPG", "JPEG", "PNG", "DNG", "MOV", "MP4", "M4V",
];

struct Item {
    path: PathBuf,
    kind: Option<MediaKind>,
    status: Status,
}

#[derive(Clone, PartialEq)]
enum Status {
    Queued,
    Done(PathBuf),
    Failed(String),
}

enum Msg {
    Progress(Event),
    Finished { skipped: usize },
    Error(String),
}

struct App {
    items: Vec<Item>,
    preset: usize,
    out_dir: PathBuf,
    date_folders: bool,
    keep_hdr: bool,
    slomo: SlowMo,
    running: Option<(Receiver<Msg>, usize, usize)>, // (events, finished, total)
    message: String,
    photos_jobs: Vec<std::sync::mpsc::Receiver<Result<Vec<PathBuf>, String>>>,
}

fn default_out_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| ".".into());
    let movies = if cfg!(target_os = "macos") {
        "Movies"
    } else {
        "Videos"
    };
    home.join(movies).join("FrameFerry")
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(target_os = "macos")]
        macos::install(cc);
        let _ = cc;
        Self {
            items: vec![],
            preset: 0,
            out_dir: default_out_dir(),
            date_folders: false,
            keep_hdr: false,
            slomo: SlowMo::Keep,
            running: None,
            message: "Drop photos or videos here, or click Choose…".into(),
            photos_jobs: Vec::new(),
        }
    }

    /// Files passed on the command line (e.g. "Open with FrameFerry" from a Linux file manager).
    fn with_args(mut self, args: Vec<PathBuf>) -> Self {
        if !args.is_empty() {
            self.add_paths(args);
        }
        self
    }

    fn add_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let mut added = 0;
        let mut photo_ids: Vec<String> = Vec::new();
        for p in paths {
            // Photos hands out previews from inside its library (a video arrives as a JPEG);
            // ask Photos for the original instead.
            if sources::inside_photos_library(&p) {
                if let Some(id) = frameferry::photos::asset_uuid(&p) {
                    if !photo_ids.contains(&id) {
                        photo_ids.push(id);
                    }
                }
                continue;
            }
            let files = if p.is_dir() {
                sources::scan_folder(&p)
            } else {
                vec![p]
            };
            for f in files {
                if self.items.iter().any(|i| i.path == f) {
                    continue;
                }
                let kind = media_kind(&f);
                added += usize::from(kind.is_some());
                self.items.push(Item {
                    path: f,
                    kind,
                    status: Status::Queued,
                });
            }
        }
        self.message = format!("Added {added} item(s).");
        if !photo_ids.is_empty() {
            self.fetch_from_photos(photo_ids);
        }
    }

    /// Export originals from Photos in the background (empty `ids` = current Photos selection).
    fn fetch_from_photos(&mut self, ids: Vec<String>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let n = ids.len();
        std::thread::spawn(move || {
            let r = frameferry::photos::temp_dest()
                .and_then(|d| frameferry::photos::export_originals(&ids, &d))
                .map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        self.photos_jobs.push(rx);
        self.message = if n == 0 {
            "Getting the selected items' originals from Photos…".into()
        } else {
            format!("Getting {n} original(s) from Photos…")
        };
    }

    fn poll_photos(&mut self) {
        let mut done = Vec::new();
        self.photos_jobs.retain(|rx| match rx.try_recv() {
            Ok(r) => {
                done.push(r);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(_) => false,
        });
        for r in done {
            match r {
                Ok(files) => self.add_paths(files),
                Err(e) => self.message = e,
            }
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let files: Vec<PathBuf> = self
            .items
            .iter()
            .filter(|i| i.kind.is_some() && !matches!(i.status, Status::Done(_)))
            .map(|i| i.path.clone())
            .collect();
        if files.is_empty() {
            self.message = "Nothing to convert.".into();
            return;
        }
        let opts = Options {
            layout: if self.date_folders {
                Layout::Date
            } else {
                Layout::Flat
            },
            keep_hdr: self.keep_hdr,
            jobs: std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1)),
            force: true, // the user picked these explicitly
            slomo: self.slomo,
            ..Options::new(&PRESETS[self.preset], self.out_dir.clone())
        };
        let (tx, rx) = channel();
        let total = files.len();
        let queued = files.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let root = Path::new("/");
            let send = |m: Msg| {
                let _ = tx.send(m);
                ctx.request_repaint();
            };
            match convert::plan(&files, root, &opts)
                .and_then(|jobs| convert::run(jobs, &opts, &|e| send(Msg::Progress(e))))
            {
                Ok(r) => send(Msg::Finished {
                    skipped: r.skipped.len(),
                }),
                Err(e) => send(Msg::Error(format!("{e:#}"))),
            }
        });
        for i in &mut self.items {
            if queued.contains(&i.path) {
                i.status = Status::Queued;
            }
        }
        self.running = Some((rx, 0, total));
        self.message = format!("Converting {total} item(s)…");
    }

    fn poll(&mut self) {
        let Some((rx, finished, total)) = &mut self.running else {
            return;
        };
        let mut done_running = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                Msg::Progress(Event::Done {
                    src,
                    dst,
                    finished: n,
                    ..
                }) => {
                    *finished = n;
                    if let Some(i) = self.items.iter_mut().find(|i| i.path == src) {
                        i.status = Status::Done(dst);
                    }
                }
                Msg::Progress(Event::Failed {
                    src,
                    error,
                    finished: n,
                    ..
                }) => {
                    *finished = n;
                    if let Some(i) = self.items.iter_mut().find(|i| i.path == src) {
                        i.status = Status::Failed(error);
                    }
                }
                Msg::Finished { skipped } => {
                    let failed = self
                        .items
                        .iter()
                        .filter(|i| matches!(i.status, Status::Failed(_)))
                        .count();
                    self.message = format!(
                        "Finished {finished} of {total}: {failed} failed, {skipped} skipped."
                    );
                    done_running = true;
                }
                Msg::Error(e) => {
                    self.message = format!("Error: {e}");
                    done_running = true;
                }
            }
        }
        if done_running {
            self.running = None;
        }
    }

    fn target_label(&self, item: &Item) -> String {
        match convert::target(&item.path, &PRESETS[self.preset]) {
            Ok((ext, Kind::Copy)) => format!("copy as {ext}"),
            Ok((ext, _)) => format!("→ {ext}"),
            Err(_) => "not a photo or video".into(),
        }
    }
}

fn open_in_file_manager(path: &Path) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(path).spawn();
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        self.poll();
        self.poll_photos();
        if !self.photos_jobs.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
        let mut dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        #[cfg(target_os = "macos")]
        dropped.extend(macos::take_drops());
        if !dropped.is_empty() && self.running.is_none() {
            self.add_paths(dropped);
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty()) || {
            #[cfg(target_os = "macos")]
            {
                macos::is_hovering()
            }
            #[cfg(not(target_os = "macos"))]
            {
                false
            }
        };
        let busy = self.running.is_some();

        egui::Panel::bottom("controls").show(root, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label("Format:");
                egui::ComboBox::from_id_salt("preset")
                    .selected_text(PRESETS[self.preset].name)
                    .show_ui(ui, |ui| {
                        for (i, p) in PRESETS.iter().enumerate() {
                            ui.selectable_value(&mut self.preset, i, p.name)
                                .on_hover_text(p.summary);
                        }
                    });
                ui.label(
                    egui::RichText::new(PRESETS[self.preset].summary)
                        .small()
                        .weak(),
                );
            });
            ui.horizontal(|ui| {
                ui.label("Save to:");
                ui.monospace(self.out_dir.display().to_string());
                if ui
                    .add_enabled(!busy, egui::Button::new("Change…"))
                    .clicked()
                {
                    if let Some(d) = rfd::FileDialog::new()
                        .set_directory(&self.out_dir)
                        .pick_folder()
                    {
                        self.out_dir = d;
                    }
                }
                if ui.button("Open").clicked() {
                    let _ = std::fs::create_dir_all(&self.out_dir);
                    open_in_file_manager(&self.out_dir);
                }
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.date_folders, "Sort into date folders");
                ui.checkbox(&mut self.keep_hdr, "Keep HDR video");
                egui::ComboBox::from_label("Slo-mo")
                    .selected_text(slomo_label(self.slomo))
                    .show_ui(ui, |ui| {
                        for s in [SlowMo::Keep, SlowMo::Slow, SlowMo::Realtime] {
                            ui.selectable_value(&mut self.slomo, s, slomo_label(s));
                        }
                    });
            });
            ui.separator();
            ui.horizontal(|ui| {
                let ready = self.items.iter().any(|i| i.kind.is_some());
                if ui
                    .add_enabled(!busy && ready, egui::Button::new("Convert"))
                    .clicked()
                {
                    self.start(ctx);
                }
                if let Some((_, n, total)) = &self.running {
                    ui.add(
                        egui::ProgressBar::new(*n as f32 / (*total).max(1) as f32)
                            .text(format!("{n}/{total}")),
                    );
                }
                ui.label(&self.message);
            });
            ui.add_space(6.0);
        });

        egui::CentralPanel::default().show(root, |ui| {
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Button::new("Choose photos or videos…")).clicked() {
                    if let Some(files) = rfd::FileDialog::new()
                        .set_title("Choose photos or videos")
                        .add_filter("Photos and videos", PICK_EXTS)
                        .pick_files()
                    {
                        self.add_paths(files);
                    }
                }
                if cfg!(target_os = "macos")
                    && ui
                        .add_enabled(!busy && self.photos_jobs.is_empty(), egui::Button::new("Add selected from Photos"))
                        .on_hover_text("Select photos/videos in the Photos app, then click to import their originals")
                        .clicked()
                {
                    self.fetch_from_photos(Vec::new());
                }
                if ui.add_enabled(!busy && !self.items.is_empty(), egui::Button::new("Clear")).clicked() {
                    self.items.clear();
                }
                let photos = self.items.iter().filter(|i| i.kind == Some(MediaKind::Photo)).count();
                let videos = self.items.iter().filter(|i| i.kind == Some(MediaKind::Video)).count();
                ui.label(format!("{photos} photo(s), {videos} video(s)"));
            });
            ui.add_space(6.0);

            let frame = egui::Frame::group(ui.style()).stroke(egui::Stroke::new(
                if hovering { 3.0 } else { 1.0 },
                if hovering { ui.visuals().selection.bg_fill } else { ui.visuals().widgets.noninteractive.bg_stroke.color },
            ));
            frame.show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                if self.items.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.heading("Drop photos or videos here\n(from Photos, Finder or your file manager)");
                    });
                    return;
                }
                let mut remove = None;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    egui::Grid::new("items").striped(true).num_columns(5).show(ui, |ui| {
                        for (idx, item) in self.items.iter().enumerate() {
                            ui.label(match item.kind {
                                Some(MediaKind::Photo) => "📷 Photo",
                                Some(MediaKind::Video) => "🎬 Video",
                                None => "⚠ Unknown",
                            });
                            ui.label(item.path.file_name().unwrap_or_default().to_string_lossy())
                                .on_hover_text(item.path.display().to_string());
                            ui.label(self.target_label(item));
                            match &item.status {
                                Status::Queued if busy => ui.spinner(),
                                Status::Queued => ui.label(""),
                                Status::Done(dst) => {
                                    let r = ui.link("✔ Done");
                                    if r.clicked() {
                                        open_in_file_manager(dst.parent().unwrap_or(&self.out_dir));
                                    }
                                    r
                                }
                                Status::Failed(e) => ui.colored_label(ui.visuals().error_fg_color, "✖ Failed").on_hover_text(e),
                            };
                            if ui.add_enabled(!busy, egui::Button::new("✕").small()).clicked() {
                                remove = Some(idx);
                            }
                            ui.end_row();
                        }
                    });
                });
                if let Some(i) = remove {
                    self.items.remove(i);
                }
            });
        });
    }
}

fn slomo_label(s: SlowMo) -> &'static str {
    match s {
        SlowMo::Keep => "Keep high frame rate",
        SlowMo::Slow => "Slow motion (30 fps)",
        SlowMo::Realtime => "Normal speed (60 fps)",
    }
}

fn main() -> eframe::Result {
    let args: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .collect();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FrameFerry")
            .with_inner_size([760.0, 520.0])
            .with_min_inner_size([560.0, 380.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "FrameFerry",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc).with_args(args)))),
    )
}
