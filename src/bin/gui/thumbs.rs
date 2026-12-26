//! Loads row previews in the background and keeps them as textures.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use frameferry::sources::MediaKind;
use frameferry::thumbs::{thumbnail, SIDE};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

const WORKERS: usize = 2;

pub struct Thumbs {
    ask: Sender<(PathBuf, MediaKind)>,
    ready: Receiver<(PathBuf, ColorImage)>,
    /// `None` until a preview is ready; it stays that way for files without one.
    map: RefCell<HashMap<PathBuf, Option<TextureHandle>>>,
}

impl Thumbs {
    pub fn new(ctx: &egui::Context) -> Self {
        let (ask, asked) = channel::<(PathBuf, MediaKind)>();
        let (send, ready) = channel();
        let asked = Arc::new(Mutex::new(asked));
        for _ in 0..WORKERS {
            let (asked, send, ctx) = (asked.clone(), send.clone(), ctx.clone());
            std::thread::spawn(move || loop {
                let next = asked.lock().unwrap().recv();
                let Ok((path, kind)) = next else {
                    break;
                };
                if let Ok(px) = thumbnail(&path, kind) {
                    let img = ColorImage::from_rgba_unmultiplied([SIDE, SIDE], &px);
                    if send.send((path, img)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self {
            ask,
            ready,
            map: RefCell::default(),
        }
    }

    /// Take in finished previews.
    pub fn poll(&self, ctx: &egui::Context) {
        while let Ok((path, img)) = self.ready.try_recv() {
            // removed from the list in the meantime?
            if let Some(slot) = self.map.borrow_mut().get_mut(&path) {
                let name = path.to_string_lossy();
                *slot = Some(ctx.load_texture(name, img, TextureOptions::LINEAR));
            }
        }
    }

    /// The preview of `path`, asked for the first time it is needed.
    pub fn get(&self, path: &Path, kind: MediaKind) -> Option<TextureHandle> {
        if let Some(t) = self.map.borrow().get(path) {
            return t.clone();
        }
        self.map.borrow_mut().insert(path.into(), None);
        let _ = self.ask.send((path.into(), kind));
        None
    }

    pub fn forget(&self, path: &Path) {
        self.map.borrow_mut().remove(path);
    }

    pub fn clear(&self) {
        self.map.borrow_mut().clear();
    }
}
