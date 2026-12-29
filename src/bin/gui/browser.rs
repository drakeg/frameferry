//! The "Import from Device" view: previews by day, pick some, copy them. All device access happens
//! on one background thread, because gphoto2 can only talk to a phone once at a time.

use crate::theme;
use chrono::{Local, NaiveDate, TimeZone};
use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use frameferry::device::{
    self, live_clips, picked_dest, Device, DeviceItem, Fetched, Found, Imported,
};
use frameferry::disk::human;
use frameferry::sources::{MediaKind, Via};
use frameferry::thumbs::SIDE;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

const TILE: f32 = 108.0;
const GAP: f32 = 8.0;
const HEADER: f32 = 34.0;
/// Previews kept in memory; the ones out of sight the longest go first.
const MAX_TEXTURES: usize = 600;
/// Previews fetched at a time, so an import never waits long for them.
const THUMB_BATCH: usize = 12;

enum Msg {
    /// Memory cards and mounted phones that can be opened instead.
    Cards(Vec<Found>),
    /// Name, folder (unless connected by USB) and contents.
    Opened(String, Option<PathBuf>, Vec<DeviceItem>),
    Failed(String),
    Thumb(usize, Option<ColorImage>),
    Copied(u64),
    Fetched(Result<Fetched, String>),
}

#[derive(Default)]
struct Work {
    /// Previews to load; replaced every frame by what is on screen.
    thumbs: Vec<usize>,
    fetch: Option<(Vec<usize>, PathBuf)>,
}

#[derive(Default)]
struct Shared {
    work: Mutex<Work>,
    wake: Condvar,
    quit: AtomicBool,
    /// Ends the running import only.
    stop: AtomicBool,
}

#[derive(Clone, Copy, PartialEq)]
enum Show {
    All,
    Photos,
    Videos,
}

enum State {
    Opening,
    Ready,
    Importing { items: Vec<usize>, copied: u64 },
    Failed(String),
}

struct Entry {
    item: DeviceItem,
    day: Option<NaiveDate>,
    label: String,
    /// The label for screen readers.
    name: String,
    new: bool,
    /// The clip of a Live Photo.
    live: bool,
}

/// What the app has to do after a frame.
pub enum Outcome {
    Close,
    /// Look again, at this folder or for a connected device.
    Open(Option<PathBuf>),
    /// Look for a USB device only; a memory card won't do.
    OpenUsb,
    /// Local copies with the keys to remember once they are converted.
    Imported(Vec<(PathBuf, String)>, String),
}

pub struct Browser {
    name: String,
    folder: Option<PathBuf>,
    cards: Vec<Found>,
    state: State,
    entries: Vec<Entry>,
    selected: HashSet<usize>,
    last_click: Option<usize>,
    /// The item the arrow keys start from. Tab stops at one item only, not at thousands.
    cursor: Option<usize>,
    /// Give this item the keyboard focus once it is on screen.
    focus: Option<usize>,
    show: Show,
    new_only: bool,
    live_clips: bool,
    textures: HashMap<usize, (Option<TextureHandle>, u64)>,
    frame: u64,
    note: String,
    shared: Arc<Shared>,
    rx: Receiver<Msg>,
    thread: Option<JoinHandle<()>>,
}

fn worker(
    shared: &Shared,
    folder: Option<&Path>,
    usb: bool,
    tx: &Sender<Msg>,
    ctx: &egui::Context,
) {
    let send = |m: Msg| {
        let _ = tx.send(m);
        ctx.request_repaint();
    };
    // disks can be slow to answer, so this isn't done where it would hold up the window
    send(Msg::Cards(device::cards()));
    let opened = match folder {
        Some(f) => Device::open_folder(f),
        None => Device::open(Via::Auto, &shared.quit),
    }
    .and_then(|d| {
        if usb && d.folder().is_some() {
            anyhow::bail!(device::NOTHING_FOUND);
        }
        let items = d.list(&shared.quit)?;
        Ok((d, items))
    });
    let (device, items) = match opened {
        Ok(x) => x,
        Err(e) => return send(Msg::Failed(format!("{e:#}"))),
    };
    let at = device.folder().map(Path::to_path_buf);
    send(Msg::Opened(device.name.clone(), at, items.clone()));
    loop {
        let (thumbs, fetch) = {
            let mut w = shared.work.lock().unwrap();
            loop {
                if shared.quit.load(Ordering::Relaxed) {
                    return;
                }
                if w.fetch.is_some() || !w.thumbs.is_empty() {
                    break;
                }
                w = shared.wake.wait(w).unwrap();
            }
            let n = w.thumbs.len().min(THUMB_BATCH);
            (w.thumbs.drain(..n).collect::<Vec<_>>(), w.fetch.take())
        };
        if let Some((wanted, dest)) = fetch {
            let list: Vec<DeviceItem> = wanted.iter().map(|i| items[*i].clone()).collect();
            let r = device.fetch(&list, &dest, &shared.stop, &mut |n| send(Msg::Copied(n)));
            send(Msg::Fetched(r.map_err(|e| format!("{e:#}"))));
            continue;
        }
        let list: Vec<DeviceItem> = thumbs.iter().map(|i| items[*i].clone()).collect();
        let mut missing: HashSet<usize> = thumbs.iter().copied().collect();
        let _ = device.thumbs(&list, &shared.quit, &mut |n, px| {
            missing.remove(&thumbs[n]);
            let img = px.map(|p| ColorImage::from_rgba_unmultiplied([SIDE, SIDE], &p));
            send(Msg::Thumb(thumbs[n], img));
        });
        for i in missing {
            send(Msg::Thumb(i, None)); // don't ask again and again
        }
    }
}

impl Browser {
    /// `folder` is a mounted device or card; `None` looks for a connected one.
    pub fn open(ctx: &egui::Context, folder: Option<PathBuf>, usb: bool) -> Self {
        let shared = Arc::new(Shared::default());
        let (tx, rx) = channel();
        let thread = {
            let (shared, ctx, folder) = (shared.clone(), ctx.clone(), folder.clone());
            std::thread::spawn(move || worker(&shared, folder.as_deref(), usb, &tx, &ctx))
        };
        Self {
            name: "Phone or camera".into(),
            folder,
            cards: vec![],
            state: State::Opening,
            entries: vec![],
            selected: HashSet::new(),
            last_click: None,
            cursor: None,
            focus: None,
            show: Show::All,
            new_only: true,
            live_clips: false,
            textures: HashMap::new(),
            frame: 0,
            note: String::new(),
            shared,
            rx,
            thread: Some(thread),
        }
    }

    /// Stop the background work. Join the result before the app ends, so the device is unmounted.
    pub fn close(mut self) -> Option<JoinHandle<()>> {
        self.shared.quit.store(true, Ordering::Relaxed);
        self.shared.stop.store(true, Ordering::Relaxed);
        // taken so the worker is either waiting or will see `quit` before it waits
        drop(self.shared.work.lock());
        self.shared.wake.notify_all();
        self.thread.take()
    }

    /// Ends the running import.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_importing(&self) -> bool {
        matches!(self.state, State::Importing { .. })
    }

    fn poll(&mut self, ctx: &egui::Context, imported: &Imported) -> Option<Outcome> {
        let mut out = None;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Cards(c) => self.cards = c,
                Msg::Opened(name, folder, items) => {
                    self.name = name;
                    self.folder = folder;
                    let live = live_clips(&items);
                    self.entries = items
                        .into_iter()
                        .enumerate()
                        .map(|(i, item)| {
                            let at = item.taken.and_then(|t| Local.timestamp_opt(t, 0).single());
                            let (label, new) = (label(&item, at), !imported.has(&item));
                            Entry {
                                day: at.map(|t| t.date_naive()),
                                name: spoken(&label, item.kind, new),
                                label,
                                new,
                                live: live.contains(&i),
                                item,
                            }
                        })
                        .collect();
                    self.state = State::Ready;
                }
                Msg::Failed(e) => self.state = State::Failed(e),
                Msg::Thumb(i, img) => {
                    let t = img.map(|img| {
                        ctx.load_texture(format!("device-{i}"), img, TextureOptions::LINEAR)
                    });
                    self.textures.insert(i, (t, self.frame));
                }
                Msg::Copied(n) => {
                    if let State::Importing { copied, .. } = &mut self.state {
                        *copied = n;
                    }
                }
                Msg::Fetched(r) => {
                    let State::Importing { items, .. } =
                        std::mem::replace(&mut self.state, State::Ready)
                    else {
                        continue;
                    };
                    match r {
                        Err(e) => self.note = e,
                        Ok(f) => {
                            let files: Vec<(PathBuf, String)> = f
                                .files
                                .into_iter()
                                .rev() // oldest first: the order for joining and numbering
                                .map(|(i, p)| (p, self.entries[items[i]].item.key()))
                                .collect();
                            let first = f.failed.first().map(|(i, e)| {
                                format!("{}: {e}", self.entries[items[*i]].item.name)
                            });
                            let problem = match first {
                                Some(e) => {
                                    format!("{} item(s) could not be copied. {e}", f.failed.len())
                                }
                                None => String::new(),
                            };
                            if files.is_empty() {
                                self.note = if problem.is_empty() {
                                    "Stopped.".into()
                                } else {
                                    problem
                                };
                            } else {
                                out = Some(Outcome::Imported(files, problem));
                            }
                        }
                    }
                }
            }
        }
        out
    }

    fn visible(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                (self.live_clips || !e.live)
                    && (e.new || !self.new_only)
                    && match self.show {
                        Show::All => true,
                        Show::Photos => e.item.kind == MediaKind::Photo,
                        Show::Videos => e.item.kind == MediaKind::Video,
                    }
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        imported: &Imported,
        out_dir: &Path,
    ) -> Option<Outcome> {
        self.frame += 1;
        let ctx = ui.ctx().clone();
        let mut out = self.poll(&ctx, imported);
        let busy = self.is_importing();
        ui.horizontal(|ui| {
            theme::section_title(ui, &self.name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    out = Some(Outcome::Close);
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("Refresh"))
                    .clicked()
                {
                    out = Some(Outcome::Open(self.folder.clone()));
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("Open folder…"))
                    .on_hover_text("A memory card, a mounted phone or any other folder")
                    .clicked()
                {
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        out = Some(Outcome::Open(Some(d)));
                    }
                }
            });
        });
        // other places to look
        let here = self.folder.as_deref();
        let others: Vec<&Found> = self
            .cards
            .iter()
            .filter(|c| c.path.as_deref() != here)
            .collect();
        if !others.is_empty() || here.is_some() {
            ui.add_enabled_ui(!busy, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Switch to:").weak());
                    for c in others {
                        if ui.button(&c.name).clicked() {
                            out = Some(Outcome::Open(c.path.clone()));
                        }
                    }
                    if here.is_some() && ui.button("USB phone or camera").clicked() {
                        out = Some(Outcome::OpenUsb);
                    }
                });
            });
        }
        match &self.state {
            State::Opening => {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 3.0);
                    ui.spinner();
                    ui.label("Reading the list of photos and videos…");
                    ui.label(
                        egui::RichText::new(
                            "This can take a minute with a full phone. Keep it unlocked.",
                        )
                        .weak(),
                    );
                });
                return out;
            }
            State::Failed(e) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 3.0);
                    ui.label(
                        egui::RichText::new("Can't read the device")
                            .size(18.0)
                            .strong(),
                    );
                    ui.label(e);
                });
                return out;
            }
            _ => {}
        }
        if self.entries.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() / 3.0);
                ui.label(
                    egui::RichText::new("No photos or videos found")
                        .size(18.0)
                        .strong(),
                );
                ui.label("A locked phone looks empty: unlock it, then click Refresh. On an iPhone also tap Trust; on Android choose File transfer or PTP.");
            });
            return out;
        }
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (s, label) in [
                    (Show::All, "All"),
                    (Show::Photos, "Photos"),
                    (Show::Videos, "Videos"),
                ] {
                    ui.selectable_value(&mut self.show, s, label);
                }
                ui.checkbox(&mut self.new_only, "New only")
                    .on_hover_text("Hides items that FrameFerry imported and converted before");
                ui.checkbox(&mut self.live_clips, "Live Photo clips")
                    .on_hover_text("Also lists the short video that belongs to each Live Photo");
            });
        });
        let visible = self.visible();
        let all = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::A);
        if !busy && !ctx.text_edit_focused() && ui.input_mut(|i| i.consume_shortcut(&all)) {
            self.selected.extend(&visible);
        }
        self.bottom(ui, &visible, out_dir);
        self.grid(ui, &visible, busy);
        out
    }

    /// Selection summary and buttons, below the grid.
    fn bottom(&mut self, ui: &mut egui::Ui, visible: &[usize], out_dir: &Path) {
        egui::Panel::bottom("browser_actions")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)))
            .show(ui, |ui| {
                if !self.note.is_empty() {
                    ui.label(egui::RichText::new(&self.note).color(theme::error(ui)));
                }
                ui.horizontal(|ui| {
                    if let State::Importing { items, copied } = &self.state {
                        let total = self.bytes(items.iter()).max(1);
                        ui.add(
                            egui::ProgressBar::new((*copied as f32 / total as f32).min(1.0))
                                .desired_width(220.0)
                                .fill(theme::ACCENT)
                                .text(format!("{} of {}", human(*copied), human(total))),
                        );
                        ui.label(format!("Copying {} item(s)…", items.len()));
                        let stopping = self.shared.stop.load(Ordering::Relaxed);
                        let label = if stopping { "Stopping…" } else { "Stop" };
                        if ui.add_enabled(!stopping, egui::Button::new(label)).clicked() {
                            self.shared.stop.store(true, Ordering::Relaxed);
                        }
                        return;
                    }
                    // only what can be seen is imported
                    let picked: Vec<usize> = visible
                        .iter()
                        .filter(|i| self.selected.contains(i))
                        .copied()
                        .collect();
                    if ui
                        .add_enabled(!visible.is_empty(), egui::Button::new("Select all"))
                        .clicked()
                    {
                        self.selected.extend(visible);
                    }
                    if ui
                        .add_enabled(!picked.is_empty(), egui::Button::new("Select none"))
                        .clicked()
                    {
                        self.selected.clear();
                    }
                    ui.label(
                        egui::RichText::new(if picked.is_empty() {
                            format!("{} item(s)", visible.len())
                        } else {
                            format!(
                                "{} of {} selected, {}",
                                picked.len(),
                                visible.len(),
                                human(self.bytes(picked.iter()))
                            )
                        })
                        .weak(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = match picked.len() {
                            0 => "Import".into(),
                            n => format!("Import {n}"),
                        };
                        if ui
                            .add_enabled(!picked.is_empty(), theme::primary(&label))
                            .on_hover_text("Copies the originals and adds them to the queue. Nothing on the device changes")
                            .clicked()
                        {
                            self.note.clear();
                            self.shared.stop.store(false, Ordering::Relaxed);
                            self.shared.work.lock().unwrap().fetch =
                                Some((picked.clone(), picked_dest(out_dir)));
                            self.shared.wake.notify_all();
                            self.state = State::Importing {
                                items: picked,
                                copied: 0,
                            };
                        }
                    });
                });
            });
    }

    fn bytes<'a>(&self, items: impl Iterator<Item = &'a usize>) -> u64 {
        items.filter_map(|i| self.entries[*i].item.bytes).sum()
    }

    fn grid(&mut self, ui: &mut egui::Ui, visible: &[usize], busy: bool) {
        if visible.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(40.0);
                ui.label(if self.new_only {
                    "Nothing new here. Turn off \"New only\" to see everything."
                } else {
                    "Nothing to show."
                });
            });
            return;
        }
        // rows: a header for each day, then its tiles
        let width = ui.available_width() - 12.0;
        let columns = (((width + GAP) / (TILE + GAP)) as usize).max(1);
        let mut rows: Vec<(f32, bool, &[usize])> = vec![];
        let mut y = 0.0;
        for day in visible.chunk_by(|a, b| self.entries[*a].day == self.entries[*b].day) {
            rows.push((y, true, day));
            y += HEADER;
            for r in day.chunks(columns) {
                rows.push((y, false, r));
                y += TILE + GAP;
            }
        }
        let moved = self.move_cursor(ui, visible, &rows, columns);
        let mut wanted = vec![];
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, view| {
                ui.set_height(y);
                ui.set_width(width);
                let origin = ui.max_rect().min;
                if let Some(top) = moved {
                    // with the day's title, and a little room
                    let at = origin + egui::vec2(0.0, top - HEADER);
                    let size = egui::vec2(TILE, TILE + 2.0 * HEADER);
                    ui.scroll_to_rect(egui::Rect::from_min_size(at, size), None);
                }
                let first = rows.partition_point(|r| r.0 < view.min.y).saturating_sub(1);
                // Tab stops at the item used last, or the first one in sight
                let shown = rows[first..].iter().take_while(|r| r.0 <= view.max.y);
                let shown: Vec<usize> = shown.filter(|r| !r.1).flat_map(|r| r.2).copied().collect();
                let stop = self
                    .cursor
                    .filter(|c| shown.contains(c))
                    .or(shown.first().copied());
                for (top, header, items) in &rows[first..] {
                    if *top > view.max.y {
                        break;
                    }
                    let at = origin + egui::vec2(0.0, *top);
                    if *header {
                        let rect = egui::Rect::from_min_size(at, egui::vec2(width, HEADER));
                        self.day_header(ui, rect, items, busy);
                        continue;
                    }
                    for (c, i) in items.iter().enumerate() {
                        let rect = egui::Rect::from_min_size(
                            at + egui::vec2(c as f32 * (TILE + GAP), 0.0),
                            egui::Vec2::splat(TILE),
                        );
                        if self.tile(ui, rect, *i, visible, busy, stop == Some(*i)) {
                            wanted.push(*i);
                        }
                    }
                }
            });
        let mut work = self.shared.work.lock().unwrap();
        work.thumbs = wanted;
        if !work.thumbs.is_empty() {
            self.shared.wake.notify_all();
        }
        drop(work);
        if self.textures.len() > MAX_TEXTURES {
            let mut ages: Vec<u64> = self.textures.values().map(|t| t.1).collect();
            ages.sort_unstable();
            let limit = ages[ages.len() - MAX_TEXTURES * 3 / 4];
            let now = self.frame;
            self.textures.retain(|_, t| t.1 >= limit || t.1 == now);
        }
    }

    /// Arrow keys, Home, End and Page Up/Down in the grid. Returns where to scroll to.
    fn move_cursor(
        &mut self,
        ui: &egui::Ui,
        visible: &[usize],
        rows: &[(f32, bool, &[usize])],
        columns: usize,
    ) -> Option<f32> {
        use egui::Key;
        let from = self.cursor?;
        if !ui.memory(|m| m.has_focus(tile_id(ui, from))) {
            return None;
        }
        let keys = [
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
        ];
        let key = ui.input(|i| keys.into_iter().find(|k| i.key_pressed(*k)))?;
        let at = visible.iter().position(|v| *v == from)?;
        let tiles: Vec<_> = rows.iter().filter(|r| !r.1).collect();
        let row = tiles.iter().position(|r| r.2.contains(&from))?;
        let col = tiles[row]
            .2
            .iter()
            .position(|i| *i == from)?
            .min(columns - 1);
        let page = ((ui.available_height() / (TILE + GAP)) as usize).max(1);
        let in_row = |r: usize| {
            let r = tiles[r.min(tiles.len() - 1)].2;
            r[col.min(r.len() - 1)]
        };
        let to = match key {
            Key::ArrowLeft => visible[at.saturating_sub(1)],
            Key::ArrowRight => visible[(at + 1).min(visible.len() - 1)],
            Key::ArrowUp if row > 0 => in_row(row - 1),
            Key::ArrowDown if row + 1 < tiles.len() => in_row(row + 1),
            Key::Home => visible[0],
            Key::End => visible[visible.len() - 1],
            Key::PageUp => in_row(row.saturating_sub(page)),
            Key::PageDown => in_row(row + page),
            _ => from,
        };
        self.cursor = Some(to);
        self.focus = Some(to);
        tiles.iter().find(|r| r.2.contains(&to)).map(|r| r.0)
    }

    fn day_header(&mut self, ui: &mut egui::Ui, rect: egui::Rect, items: &[usize], busy: bool) {
        let day = self.entries[items[0]].day;
        let title = day.map_or("Unknown date".into(), |d| {
            d.format("%A, %-d %B %Y").to_string()
        });
        let mut all = items.iter().all(|i| self.selected.contains(i));
        let builder = egui::UiBuilder::new()
            .id_salt(("day", day))
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center));
        ui.scope_builder(builder, |ui| {
            if ui
                .add_enabled(
                    !busy,
                    egui::Checkbox::new(&mut all, egui::RichText::new(title).strong()),
                )
                .changed()
            {
                for i in items {
                    if all {
                        self.selected.insert(*i);
                    } else {
                        self.selected.remove(i);
                    }
                }
            }
        });
    }

    /// Draws one item; true when its preview still has to be loaded.
    fn tile(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        i: usize,
        visible: &[usize],
        busy: bool,
        tab_stop: bool,
    ) -> bool {
        let e = &self.entries[i];
        let selected = self.selected.contains(&i);
        let sense = if busy {
            egui::Sense::hover()
        } else if tab_stop || self.focus == Some(i) {
            egui::Sense::click()
        } else {
            egui::Sense::CLICK
        };
        let r = ui.interact(rect, tile_id(ui, i), sense);
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::CheckBox, !busy, selected, &e.name)
        });
        if self.focus == Some(i) {
            self.focus = None;
            r.request_focus();
        }
        if r.has_focus() {
            self.cursor = Some(i);
            let arrows = egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(r.id, arrows));
        }
        let round = egui::CornerRadius::same(8);
        let p = ui.painter().clone();
        p.rect_filled(rect, round, ui.visuals().widgets.inactive.weak_bg_fill);
        let known = match self.textures.get_mut(&i) {
            Some((t, seen)) => {
                *seen = self.frame;
                if let Some(t) = t {
                    egui::Image::new(&*t)
                        .corner_radius(round)
                        .paint_at(ui, rect);
                }
                true
            }
            None => false,
        };
        let small = egui::FontId::proportional(10.5);
        let tag = |at: egui::Align2, text: &str| {
            let g = p.layout_no_wrap(text.into(), small.clone(), Color32::WHITE);
            let size = g.size() + egui::vec2(8.0, 4.0);
            let r = at.align_size_within_rect(size, rect.shrink(5.0));
            p.rect_filled(
                r,
                egui::CornerRadius::same(4),
                Color32::from_black_alpha(150),
            );
            p.galley(r.min + egui::vec2(4.0, 2.0), g, Color32::WHITE);
        };
        if e.item.kind == MediaKind::Video {
            tag(egui::Align2::LEFT_BOTTOM, "VIDEO");
        }
        if !e.new {
            tag(egui::Align2::RIGHT_BOTTOM, "IMPORTED");
        }
        if selected {
            p.rect_filled(rect, round, theme::ACCENT.gamma_multiply(0.18));
            let c = rect.left_top() + egui::vec2(15.0, 15.0);
            p.circle_filled(c, 10.0, theme::ACCENT);
            let tick = [(-4.5, 0.0), (-1.5, 3.5), (4.5, -3.5)]
                .map(|(x, y)| c + egui::vec2(x, y))
                .to_vec();
            p.line(tick, egui::Stroke::new(2.0, Color32::WHITE));
        }
        if selected || r.hovered() {
            let s = egui::Stroke::new(if selected { 3.0 } else { 1.5 }, theme::ACCENT);
            p.rect_stroke(rect, round, s, egui::StrokeKind::Inside);
        }
        if r.has_focus() {
            let ring = ui.visuals().widgets.active.bg_stroke;
            p.rect_stroke(rect, round, ring, egui::StrokeKind::Outside);
        }
        if r.clicked() {
            let place = |i| visible.iter().position(|v| *v == i);
            let from = self.last_click.and_then(place);
            match (ui.input(|i| i.modifiers.shift), from, place(i)) {
                (true, Some(a), Some(b)) => self.selected.extend(&visible[a.min(b)..=a.max(b)]),
                _ if selected => {
                    self.selected.remove(&i);
                }
                _ => {
                    self.selected.insert(i);
                }
            }
            self.last_click = Some(i);
            self.cursor = Some(i);
            // the arrow keys go on from here
            self.focus = Some(i);
        }
        r.on_hover_text(&self.entries[i].label);
        !known
    }
}

fn tile_id(ui: &egui::Ui, i: usize) -> egui::Id {
    ui.ctx().viewport_id().0.with(("device tile", i))
}

/// `IMG_0001.MOV, video, 3 Dec 2026, 14:05, 12.0 MB, imported before`
fn spoken(label: &str, kind: MediaKind, new: bool) -> String {
    let kind = match kind {
        MediaKind::Photo => "photo",
        MediaKind::Video => "video",
    };
    let mut lines: Vec<&str> = label.lines().collect();
    lines.insert(1, kind);
    if !new {
        lines.push("imported before");
    }
    lines.join(", ")
}

fn label(item: &DeviceItem, at: Option<chrono::DateTime<Local>>) -> String {
    let mut s = item.name.clone();
    if let Some(t) = at {
        s += &t.format("\n%-d %b %Y, %H:%M").to_string();
    }
    if let Some(b) = item.bytes {
        s += &format!("\n{}", human(b));
    }
    s
}
