//! FrameFerry desktop app: drop photos/videos (from Photos, Finder or a file manager) or pick them,
//! then convert each one to the right editor-friendly format.

#[cfg(target_os = "macos")]
mod macos;
mod theme;
mod thumbs;

use eframe::egui;
use frameferry::convert::{self, Event, Kind, Layout, Options, SlowMo};
use frameferry::disk::Space;
use frameferry::encoder::Encoder;
use frameferry::presets::PRESETS;
use frameferry::settings::{self, Settings};
use frameferry::sources::{self, media_kind, MediaKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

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
    /// Being converted; 0 when the progress can't be measured.
    Working(f32),
    Done(PathBuf),
    Failed(String),
}

enum Msg {
    Progress(Event),
    Finished {
        cancelled: bool,
    },
    /// Nothing was started: the result may not fit.
    LowSpace(Space),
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
    show_about: bool,
    proxies: bool,
    hardware: bool,
    verify: bool,
    cancel: Arc<AtomicBool>,
    saved: Settings,
    thumbs: thumbs::Thumbs,
    low_space: Option<Space>,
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
        theme::apply(&cc.egui_ctx);
        // originals exported from Photos in earlier sessions
        std::thread::spawn(frameferry::photos::remove_stale_exports);
        let s = settings::default_path()
            .map(|p| Settings::load(&p))
            .unwrap_or_default();
        Self {
            items: vec![],
            preset: PRESETS.iter().position(|p| p.name == s.preset).unwrap_or(0),
            out_dir: s.out_dir.clone().unwrap_or_else(default_out_dir),
            date_folders: s.date_folders,
            keep_hdr: s.keep_hdr,
            slomo: s.slomo,
            running: None,
            message: "Ready.".into(),
            photos_jobs: Vec::new(),
            show_about: false,
            proxies: s.proxies,
            hardware: s.hardware,
            verify: s.verify,
            cancel: Arc::default(),
            saved: s,
            thumbs: thumbs::Thumbs::new(&cc.egui_ctx),
            low_space: None,
        }
    }

    /// Remember the options as soon as they change.
    fn save_settings(&mut self) {
        let now = Settings {
            preset: PRESETS[self.preset].name.into(),
            out_dir: (self.out_dir != default_out_dir()).then(|| self.out_dir.clone()),
            date_folders: self.date_folders,
            keep_hdr: self.keep_hdr,
            slomo: self.slomo,
            proxies: self.proxies,
            hardware: self.hardware,
            verify: self.verify,
        };
        if now != self.saved {
            if let Some(p) = settings::default_path() {
                if let Err(e) = now.save(&p) {
                    self.message = format!("Couldn't save settings: {e}");
                }
            }
            self.saved = now;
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
        let mut dupes = 0;
        let mut unknown = 0;
        for p in paths {
            // Photos hands out previews from inside its library (a video arrives as a JPEG);
            // ask Photos for the original instead.
            if sources::inside_photos_library(&p) {
                if let Some(id) = frameferry::photos::asset_uuid(&p) {
                    if !photo_ids.contains(&id) {
                        photo_ids.push(id);
                    }
                } else {
                    unknown += 1;
                }
                continue;
            }
            let files = if p.is_dir() {
                sources::scan_folder(&p)
            } else {
                vec![p]
            };
            for f in files {
                if self
                    .items
                    .iter()
                    .any(|i| i.path == f || same_file(&i.path, &f))
                {
                    dupes += 1;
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
        self.message = if dupes > 0 {
            format!("Added {added} item(s); {dupes} already in the list.")
        } else {
            format!("Added {added} item(s).")
        };
        if unknown > 0 {
            self.message += &format!(
                " Skipped {unknown} file(s) inside the Photos library; use Add from Photos instead."
            );
        }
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

    /// `anyway` skips the free-space check.
    fn start(&mut self, ctx: &egui::Context, anyway: bool) {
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
        self.cancel = Arc::default();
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
            proxies: self.proxies,
            encoder: if self.hardware {
                Encoder::Auto
            } else {
                Encoder::Software
            },
            verify: self.verify,
            cancel: Some(self.cancel.clone()),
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
            let jobs = match convert::plan(&files, root, &opts) {
                Ok(j) => j,
                Err(e) => return send(Msg::Error(format!("{e:#}"))),
            };
            if !anyway {
                if let Some(s) = convert::check_space(&jobs, &opts).filter(|s| s.is_short()) {
                    return send(Msg::LowSpace(s));
                }
            }
            match convert::run(jobs, &opts, &|e| send(Msg::Progress(e))) {
                Ok(r) => send(Msg::Finished {
                    cancelled: r.cancelled,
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
                Msg::Progress(Event::Progress { src, fraction, .. }) => {
                    if let Some(i) = self.items.iter_mut().find(|i| i.path == src) {
                        i.status = Status::Working(fraction);
                    }
                }
                Msg::LowSpace(space) => {
                    self.message = format!("Not started: {space}.");
                    self.low_space = Some(space);
                    done_running = true;
                }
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
                Msg::Finished { cancelled } => {
                    let failed = self
                        .items
                        .iter()
                        .filter(|i| matches!(i.status, Status::Failed(_)))
                        .count();
                    self.message = if cancelled {
                        format!("Stopped after {finished} of {total}.")
                    } else if failed > 0 {
                        format!("Finished {total}: {failed} failed.")
                    } else {
                        format!("Finished {total} of {total}.")
                    };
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
            for i in &mut self.items {
                if matches!(i.status, Status::Working(_)) {
                    i.status = Status::Queued; // stopped halfway
                }
            }
        }
    }

    fn target_label(&self, item: &Item) -> String {
        match convert::target(&item.path, &PRESETS[self.preset]) {
            Ok((ext, Kind::Copy)) => format!("copy as {ext}"),
            Ok((ext, _)) => format!("to {ext}"),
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
        self.thumbs.poll(ctx);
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
        if !dropped.is_empty() {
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

        let vis = root.visuals().clone();
        let mut act: Option<Action> = None;
        #[cfg(target_os = "macos")]
        for a in macos::take_menu_actions() {
            act = Action::from_tag(a).or(act);
        }
        if !cfg!(target_os = "macos") {
            act = act.or_else(|| shortcut_action(ctx));
        }
        let ready = self.items.iter().any(|i| i.kind.is_some());
        let photos = self
            .items
            .iter()
            .filter(|i| i.kind == Some(MediaKind::Photo))
            .count();
        let videos = self
            .items
            .iter()
            .filter(|i| i.kind == Some(MediaKind::Video))
            .count();

        // ---- header: logo, title, toolbar (and the in-window menu on Linux) ----
        egui::Panel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(vis.window_fill)
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .stroke(vis.widgets.noninteractive.bg_stroke),
            )
            .show(root, |ui| {
                if !cfg!(target_os = "macos") {
                    egui::MenuBar::new().ui(ui, |ui| {
                        ui.menu_button("File", |ui| {
                            for (a, label) in [
                                (Action::AddFiles, "Add Files…  Ctrl+O"),
                                (Action::ChooseOut, "Choose Output Folder…"),
                                (Action::RevealOut, "Show Output Folder  Ctrl+Shift+O"),
                                (Action::Convert, "Convert  Ctrl+Enter"),
                                (Action::Clear, "Clear List"),
                            ] {
                                if ui.button(label).clicked() {
                                    act = Some(a);
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button("Quit  Ctrl+Q").clicked() {
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        });
                        ui.menu_button("Help", |ui| {
                            for (a, label) in [
                                (Action::Help, "FrameFerry Help"),
                                (Action::Issues, "Report an Issue…"),
                                (Action::About, "About FrameFerry"),
                            ] {
                                if ui.button(label).clicked() {
                                    act = Some(a);
                                    ui.close();
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    theme::logo(ui);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(egui::RichText::new("FrameFerry").size(19.0).strong());
                        ui.label(
                            egui::RichText::new("Photos & iPhone media, ready for your editor")
                                .small()
                                .weak(),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!busy && !self.items.is_empty(), egui::Button::new("Clear"))
                            .clicked()
                        {
                            act = Some(Action::Clear);
                        }
                        if cfg!(target_os = "macos")
                            && ui
                                .add_enabled(
                                    !busy && self.photos_jobs.is_empty(),
                                    egui::Button::new("Add from Photos"),
                                )
                                .on_hover_text("Select items in the Photos app, then click to import their originals")
                                .clicked()
                        {
                            act = Some(Action::AddFromPhotos);
                        }
                        if ui
                            .add_enabled(!busy, theme::primary("Add Files…"))
                            .clicked()
                        {
                            act = Some(Action::AddFiles);
                        }
                    });
                });
            });

        // ---- status bar: progress, message, Convert ----
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(vis.window_fill)
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .stroke(vis.widgets.noninteractive.bg_stroke),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    if let Some((_, n, total)) = &self.running {
                        let working: f32 = self
                            .items
                            .iter()
                            .map(|i| match i.status {
                                Status::Working(f) => f,
                                _ => 0.0,
                            })
                            .sum();
                        ui.add(
                            egui::ProgressBar::new((*n as f32 + working) / (*total).max(1) as f32)
                                .desired_width(200.0)
                                .fill(theme::ACCENT)
                                .text(format!("{n} of {total}")),
                        );
                    } else if !self.photos_jobs.is_empty() {
                        ui.spinner();
                    }
                    ui.label(egui::RichText::new(&self.message).weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let todo = self
                            .items
                            .iter()
                            .filter(|i| i.kind.is_some() && !matches!(i.status, Status::Done(_)))
                            .count();
                        let label = if busy {
                            "Converting…".to_string()
                        } else if todo == 0 {
                            "Convert".to_string()
                        } else {
                            format!("Convert {todo} item{}", if todo == 1 { "" } else { "s" })
                        };
                        if busy {
                            let stopping = self.cancel.load(Ordering::Relaxed);
                            let label = if stopping { "Stopping…" } else { "Stop" };
                            if ui
                                .add_enabled(!stopping, egui::Button::new(label))
                                .clicked()
                            {
                                self.cancel.store(true, Ordering::Relaxed);
                            }
                        }
                        if ui
                            .add_enabled(
                                !busy && ready,
                                theme::primary(&label).min_size(egui::vec2(170.0, 34.0)),
                            )
                            .clicked()
                        {
                            act = Some(Action::Convert);
                        }
                    });
                });
            });

        // ---- settings sidebar ----
        egui::Panel::right("settings")
            .resizable(false)
            .exact_size(270.0)
            .frame(
                egui::Frame::new()
                    .fill(vis.panel_fill)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(root, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    theme::card(ui).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        theme::section_title(ui, "Output format");
                        ui.add_enabled_ui(!busy, |ui| {
                            egui::ComboBox::from_id_salt("preset")
                                .width(ui.available_width())
                                .selected_text(PRESETS[self.preset].name)
                                .show_ui(ui, |ui| {
                                    for (i, p) in PRESETS.iter().enumerate() {
                                        ui.selectable_value(&mut self.preset, i, p.name)
                                            .on_hover_text(p.summary);
                                    }
                                });
                        });
                        ui.label(
                            egui::RichText::new(PRESETS[self.preset].summary)
                                .small()
                                .weak(),
                        );
                    });
                    ui.add_space(10.0);
                    theme::card(ui).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        theme::section_title(ui, "Save to");
                        let shown = self
                            .out_dir
                            .strip_prefix(
                                std::env::var_os("HOME")
                                    .map(PathBuf::from)
                                    .unwrap_or_default(),
                            )
                            .map(|p| format!("~/{}", p.display()))
                            .unwrap_or_else(|_| self.out_dir.display().to_string());
                        ui.add(egui::Label::new(egui::RichText::new(shown).monospace()).truncate())
                            .on_hover_text(self.out_dir.display().to_string());
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(!busy, egui::Button::new("Change…"))
                                .clicked()
                            {
                                act = Some(Action::ChooseOut);
                            }
                            if ui.button(if cfg!(target_os = "macos") {"Show in Finder"} else {"Open folder"}).clicked() {
                                act = Some(Action::RevealOut);
                            }
                        });
                    });
                    ui.add_space(10.0);
                    theme::card(ui).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        theme::section_title(ui, "Options");
                        ui.add_enabled_ui(!busy, |ui| {
                            ui.checkbox(&mut self.date_folders, "Sort into date folders");
                            ui.checkbox(&mut self.keep_hdr, "Keep HDR video");
                            ui.checkbox(&mut self.proxies, "Make edit proxies")
                                .on_hover_text("Also writes a small copy of every video into a Proxy folder, for smooth editing on slower computers");
                            ui.checkbox(&mut self.hardware, "Hardware encoding")
                                .on_hover_text("Faster H.264 when this computer supports it; files can be a little larger");
                            ui.checkbox(&mut self.verify, "Verify copies")
                                .on_hover_text("Compares files that are copied unchanged with their originals, byte for byte (SHA-256). Takes a little longer");
                            ui.label(egui::RichText::new("Slo-mo clips").small().weak());
                            egui::ComboBox::from_id_salt("slomo")
                                .width(ui.available_width())
                                .selected_text(slomo_label(self.slomo))
                                .show_ui(ui, |ui| {
                                    for s in [SlowMo::Keep, SlowMo::Slow, SlowMo::Realtime] {
                                        ui.selectable_value(&mut self.slomo, s, slomo_label(s));
                                    }
                                });
                        });
                    });
                });
            });

        // ---- queue ----
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(vis.panel_fill)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(root, |ui| {
                if !self.items.is_empty() {
                    ui.horizontal(|ui| {
                        theme::section_title(ui, "Queue");
                        if photos > 0 {
                            theme::pill(
                                ui,
                                &format!("{photos} photo{}", if photos == 1 { "" } else { "s" }),
                                theme::GREEN,
                            );
                        }
                        if videos > 0 {
                            theme::pill(
                                ui,
                                &format!("{videos} video{}", if videos == 1 { "" } else { "s" }),
                                theme::PURPLE,
                            );
                        }
                        let done = self
                            .items
                            .iter()
                            .filter(|i| matches!(i.status, Status::Done(_)))
                            .count();
                        if done > 0 {
                            theme::pill(ui, &format!("{done} done"), theme::ACCENT);
                        }
                    });
                    ui.add_space(4.0);
                }
                let stroke = if hovering {
                    egui::Stroke::new(2.0, theme::ACCENT)
                } else {
                    ui.visuals().widgets.noninteractive.bg_stroke
                };
                let zone = egui::Frame::new()
                    .fill(if hovering {
                        theme::ACCENT.gamma_multiply(0.08)
                    } else {
                        ui.visuals().extreme_bg_color
                    })
                    .stroke(stroke)
                    .corner_radius(egui::CornerRadius::same(12))
                    .inner_margin(egui::Margin::same(10));
                zone.show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    if self.items.is_empty() {
                        ui.vertical_centered(|ui| {
                            ui.add_space((ui.available_height() / 2.0 - 110.0).max(10.0));
                            theme::logo_sized(ui, 64.0);
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new("Drop photos or videos here")
                                    .size(20.0)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new(
                                    "Drag straight from Photos, Finder or your file manager",
                                )
                                .weak(),
                            );
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let w = if cfg!(target_os = "macos") {
                                    320.0
                                } else {
                                    150.0
                                };
                                ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                                if ui
                                    .add_enabled(!busy, theme::primary("Add Files…"))
                                    .clicked()
                                {
                                    act = Some(Action::AddFiles);
                                }
                                if cfg!(target_os = "macos")
                                    && ui
                                        .add_enabled(
                                            self.photos_jobs.is_empty(),
                                            egui::Button::new("Add from Photos"),
                                        )
                                        .clicked()
                                {
                                    act = Some(Action::AddFromPhotos);
                                }
                            });
                        });
                        return;
                    }
                    let mut remove = None;
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (idx, item) in self.items.iter().enumerate() {
                                theme::card(ui)
                                    .inner_margin(egui::Margin::symmetric(12, 8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            self.preview(ui, item);
                                            match item.kind {
                                                Some(MediaKind::Photo) => {
                                                    theme::pill(ui, "PHOTO", theme::GREEN)
                                                }
                                                Some(MediaKind::Video) => {
                                                    theme::pill(ui, "VIDEO", theme::PURPLE)
                                                }
                                                None => theme::pill(ui, "UNKNOWN", theme::AMBER),
                                            };
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                ui.add_space(5.0);
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(
                                                            item.path
                                                                .file_name()
                                                                .unwrap_or_default()
                                                                .to_string_lossy(),
                                                        )
                                                        .strong(),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(item.path.display().to_string());
                                                ui.label(
                                                    egui::RichText::new(self.target_label(item))
                                                        .small()
                                                        .weak(),
                                                );
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add_enabled(
                                                            !busy,
                                                            egui::Button::new(
                                                                egui::RichText::new("×").size(18.0),
                                                            )
                                                            .frame(false),
                                                        )
                                                        .on_hover_text("Remove from list")
                                                        .clicked()
                                                    {
                                                        remove = Some(idx);
                                                    }
                                                    match &item.status {
                                                        Status::Queued if busy => {
                                                            theme::pill(
                                                                ui,
                                                                "Waiting",
                                                                ui.visuals().weak_text_color(),
                                                            );
                                                        }
                                                        Status::Working(f) if *f > 0.0 => {
                                                            ui.add(
                                                                egui::ProgressBar::new(*f)
                                                                    .desired_width(110.0)
                                                                    .fill(theme::ACCENT)
                                                                    .text(format!(
                                                                        "{:.0}%",
                                                                        f * 100.0
                                                                    )),
                                                            );
                                                        }
                                                        Status::Working(_) => {
                                                            ui.spinner();
                                                        }
                                                        Status::Queued => {
                                                            theme::pill(
                                                                ui,
                                                                "Ready",
                                                                ui.visuals().weak_text_color(),
                                                            );
                                                        }
                                                        Status::Done(dst) => {
                                                            let r = theme::pill(
                                                                ui,
                                                                "Done · Show",
                                                                theme::GREEN,
                                                            )
                                                            .interact(egui::Sense::click())
                                                            .on_hover_cursor(
                                                                egui::CursorIcon::PointingHand,
                                                            )
                                                            .on_hover_text(
                                                                dst.display().to_string(),
                                                            );
                                                            if r.clicked() {
                                                                open_in_file_manager(
                                                                    dst.parent()
                                                                        .unwrap_or(&self.out_dir),
                                                                );
                                                            }
                                                        }
                                                        Status::Failed(e) => {
                                                            theme::pill(ui, "Failed", theme::RED)
                                                                .on_hover_text(e);
                                                        }
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(4.0);
                            }
                        });
                    if let Some(i) = remove {
                        self.thumbs.forget(&self.items[i].path);
                        self.items.remove(i);
                    }
                });
            });

        if let Some(a) = act {
            self.do_action(a, ctx);
        }
        self.about_window(ctx);
        self.low_space_window(ctx);
        self.save_settings();
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    AddFiles = 1,
    AddFromPhotos,
    ChooseOut,
    RevealOut,
    Convert,
    Clear,
    Help,
    Issues,
    About,
    Quit,
}

impl Action {
    pub fn from_tag(t: isize) -> Option<Self> {
        use Action::*;
        [
            AddFiles,
            AddFromPhotos,
            ChooseOut,
            RevealOut,
            Convert,
            Clear,
            Help,
            Issues,
            About,
            Quit,
        ]
        .into_iter()
        .find(|a| *a as isize == t)
    }
}

/// Keyboard shortcuts where there is no native menu to provide them (Linux).
fn shortcut_action(ctx: &egui::Context) -> Option<Action> {
    use egui::{Key, KeyboardShortcut, Modifiers};
    let cmd = Modifiers::COMMAND;
    ctx.input_mut(|i| {
        if i.consume_shortcut(&KeyboardShortcut::new(cmd | Modifiers::SHIFT, Key::O)) {
            Some(Action::RevealOut)
        } else if i.consume_shortcut(&KeyboardShortcut::new(cmd, Key::O)) {
            Some(Action::AddFiles)
        } else if i.consume_shortcut(&KeyboardShortcut::new(cmd, Key::Enter)) {
            Some(Action::Convert)
        } else if i.consume_shortcut(&KeyboardShortcut::new(cmd, Key::Q)) {
            Some(Action::Quit)
        } else {
            None
        }
    })
}

impl App {
    fn do_action(&mut self, a: Action, ctx: &egui::Context) {
        let busy = self.running.is_some();
        match a {
            Action::AddFiles if !busy => {
                if let Some(files) = rfd::FileDialog::new()
                    .set_title("Choose photos or videos")
                    .add_filter("Photos and videos", PICK_EXTS)
                    .pick_files()
                {
                    self.add_paths(files);
                }
            }
            Action::AddFromPhotos if !busy && self.photos_jobs.is_empty() => {
                self.fetch_from_photos(Vec::new())
            }
            Action::ChooseOut if !busy => {
                if let Some(d) = rfd::FileDialog::new()
                    .set_directory(&self.out_dir)
                    .pick_folder()
                {
                    self.out_dir = d;
                }
            }
            Action::RevealOut => {
                let _ = std::fs::create_dir_all(&self.out_dir);
                open_in_file_manager(&self.out_dir);
            }
            Action::Convert if !busy && self.items.iter().any(|i| i.kind.is_some()) => {
                self.start(ctx, false)
            }
            Action::Clear if !busy => {
                self.items.clear();
                self.thumbs.clear();
                self.message = "Ready.".into();
            }
            Action::Help => open_url("https://github.com/drakeg/frameferry#readme"),
            Action::Issues => open_url("https://github.com/drakeg/frameferry/issues/new"),
            Action::About => self.show_about = true,
            Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => {}
        }
    }

    /// Square preview at the start of a row; only rows on screen load one.
    fn preview(&self, ui: &mut egui::Ui, item: &Item) {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(44.0), egui::Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let round = egui::CornerRadius::same(6);
        let texture = item.kind.and_then(|k| self.thumbs.get(&item.path, k));
        match texture {
            Some(t) => egui::Image::new(&t).corner_radius(round).paint_at(ui, rect),
            None => {
                let fill = ui.visuals().widgets.inactive.weak_bg_fill;
                ui.painter().rect_filled(rect, round, fill);
            }
        }
    }

    /// Asks before a run that may fill the disk.
    fn low_space_window(&mut self, ctx: &egui::Context) {
        let Some(space) = self.low_space else {
            return;
        };
        let mut choice = None;
        let r = egui::Modal::new(egui::Id::unique("low_space")).show(ctx, |ui| {
            ui.set_max_width(380.0);
            ui.label(
                egui::RichText::new("There may not be enough disk space")
                    .size(16.0)
                    .strong(),
            );
            ui.label(format!(
                "Converting these items needs about {}, and {} is free where they will be saved. \
                 The size is an estimate.",
                frameferry::disk::human(space.needed),
                frameferry::disk::human(space.free),
            ));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(theme::primary("Cancel")).clicked() {
                    choice = Some(false);
                }
                if ui.button("Convert anyway").clicked() {
                    choice = Some(true);
                }
            });
        });
        if choice.is_none() && r.should_close() {
            choice = Some(false);
        }
        if let Some(go) = choice {
            self.low_space = None;
            if go {
                self.start(ctx, true);
            }
        }
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.show_about {
            return;
        }
        let mut open = true;
        egui::Window::new("About FrameFerry")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    theme::logo(ui);
                    ui.label(egui::RichText::new("FrameFerry").size(18.0).strong());
                    ui.label(
                        egui::RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .weak(),
                    );
                    ui.label(env!("CARGO_PKG_DESCRIPTION"));
                    ui.hyperlink_to(
                        "github.com/drakeg/frameferry",
                        "https://github.com/drakeg/frameferry",
                    );
                });
            });
        self.show_about = open;
    }
}

fn open_url(url: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(url).spawn();
}

/// Same name and contents: the same Photos item exported twice lands in different temp folders.
fn same_file(a: &Path, b: &Path) -> bool {
    a.file_name() == b.file_name()
        && matches!((convert::fingerprint(a), convert::fingerprint(b)), (Ok(x), Ok(y)) if x == y)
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
            .with_inner_size([1000.0, 660.0])
            .with_min_inner_size([780.0, 500.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "FrameFerry",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc).with_args(args)))),
    )
}
