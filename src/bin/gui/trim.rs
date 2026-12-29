//! Window for choosing the part of a clip to keep, with the first and last picture of it.

use crate::theme;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use frameferry::edit::{format_time, parse_time, Trim};
use frameferry::probe::{probe, VideoInfo};
use frameferry::thumbs::{frame, FRAME};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

/// Shortest part that can be kept, in seconds.
const MIN: f64 = 0.1;

pub struct TrimWindow {
    pub path: PathBuf,
    length: f64,
    /// Wider than the 4:3 preview area.
    wide: bool,
    start: f64,
    end: f64,
    /// Asked-for and shown time, and picture, of the start and the end.
    asked: [Option<f64>; 2],
    pictures: [Option<TextureHandle>; 2],
    ask: Sender<(usize, f64)>,
    ready: Receiver<(usize, Option<ColorImage>)>,
    /// The keyboard starts at the first slider.
    focused: bool,
}

fn loader(
    path: &Path,
    info: &VideoInfo,
    asked: &Receiver<(usize, f64)>,
    send: &Sender<(usize, Option<ColorImage>)>,
    ctx: &egui::Context,
) {
    while let Ok(first) = asked.recv() {
        // while a slider moves, only its newest position matters
        let mut newest = [None; 2];
        newest[first.0] = Some(first.1);
        while let Ok((i, t)) = asked.try_recv() {
            newest[i] = Some(t);
        }
        for (i, t) in newest.into_iter().enumerate() {
            let Some(t) = t else { continue };
            let img = frame(path, info, t)
                .ok()
                .map(|px| ColorImage::from_rgba_unmultiplied([FRAME, FRAME], &px));
            if send.send((i, img)).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    }
}

impl TrimWindow {
    pub fn open(ctx: &egui::Context, path: &Path, trim: Trim) -> Result<Self, String> {
        let info = probe(path).map_err(|e| format!("{e:#}"))?;
        let length = info
            .duration
            .filter(|d| *d > MIN)
            .ok_or("This clip is too short to trim.")?;
        let (w, h) = info.display_size();
        let wide = u64::from(w) * 3 > u64::from(h) * 4;
        let (ask, asked) = channel();
        let (send, ready) = channel();
        let (file, ctx) = (path.to_path_buf(), ctx.clone());
        std::thread::spawn(move || loader(&file, &info, &asked, &send, &ctx));
        Ok(Self {
            path: path.into(),
            length,
            wide,
            start: trim.start.min(length - MIN),
            end: trim.end.unwrap_or(length).min(length),
            asked: [None; 2],
            pictures: [None, None],
            ask,
            ready,
            focused: false,
        })
    }

    /// The chosen part once the window is done: `Some(None)` when it was cancelled.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Option<Trim>> {
        for (i, img) in self.ready.try_iter() {
            self.pictures[i] =
                img.map(|img| ctx.load_texture(format!("trim-{i}"), img, TextureOptions::LINEAR));
        }
        for (i, t) in [self.start, self.end].into_iter().enumerate() {
            if self.asked[i] != Some(t) {
                self.asked[i] = Some(t);
                let _ = self.ask.send((i, t));
            }
        }
        let mut done = None;
        let r = egui::Modal::new(egui::Id::unique("trim")).show(ctx, |ui| {
            ui.set_width(560.0);
            let name = self.path.file_name().unwrap_or_default().to_string_lossy();
            ui.label(
                egui::RichText::new(format!("Trim {name}"))
                    .size(16.0)
                    .strong(),
            );
            ui.add_space(4.0);
            ui.columns(2, |ui| {
                for (i, ui) in ui.iter_mut().enumerate() {
                    let side = ui.available_width();
                    let (rect, picture) =
                        ui.allocate_exact_size(egui::vec2(side, side * 0.75), egui::Sense::hover());
                    let what = ["First picture", "Last picture"][i];
                    picture
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, what));
                    ui.painter().rect_filled(
                        rect,
                        egui::CornerRadius::same(8),
                        egui::Color32::BLACK,
                    );
                    if let Some(t) = &self.pictures[i] {
                        // the square picture has black bars: wide clips fill the width
                        let side = if self.wide {
                            rect.width()
                        } else {
                            rect.height()
                        };
                        let square =
                            egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(side));
                        let clipped = ui.painter().with_clip_rect(rect);
                        let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                        clipped.image(t.id(), square, uv, egui::Color32::WHITE);
                    }
                    let (label, value, range) = if i == 0 {
                        ("Start", &mut self.start, 0.0..=self.end - MIN)
                    } else {
                        ("End", &mut self.end, self.start + MIN..=self.length)
                    };
                    ui.label(egui::RichText::new(label).strong());
                    ui.spacing_mut().slider_width = side - 90.0;
                    // named here: the slider's own text would be shown a second time
                    let slider = ui
                        .scope(|ui| {
                            ui.add(
                                egui::Slider::new(value, range)
                                    .step_by(0.1)
                                    .custom_formatter(|t, _| format_time(t))
                                    .custom_parser(parse_time),
                            )
                        })
                        .inner
                        .accessible_name(format!("{label} of the part to keep"));
                    if i == 0 && !self.focused {
                        self.focused = true;
                        slider.request_focus();
                    }
                }
            });
            ui.label(
                egui::RichText::new(format!(
                    "Keeps {} of {}. The original is not changed.",
                    format_time(self.end - self.start),
                    format_time(self.length)
                ))
                .weak(),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(theme::primary("Trim")).clicked() {
                    done = Some(Some(Trim {
                        start: self.start,
                        // the end of the clip stays open, so rounding can't cut the last frame
                        end: (self.end < self.length - MIN / 2.0).then_some(self.end),
                    }));
                }
                if ui.button("Use whole clip").clicked() {
                    done = Some(Some(Trim::default()));
                }
                if ui.button("Cancel").clicked() {
                    done = Some(None);
                }
            });
        });
        if done.is_none() && r.should_close() {
            done = Some(None);
        }
        done
    }
}
