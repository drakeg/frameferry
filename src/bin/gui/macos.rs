//! Native macOS drag-and-drop.
//!
//! The Photos app does not hand out file paths when you drag from it; it offers *file promises*
//! (`NSFilePromiseProvider`) that the receiver must ask it to write out. winit only understands plain
//! file paths, so we teach its content view to accept promises (and file URLs) and collect the
//! delivered files ourselves.

use block2::RcBlock;
use eframe::egui;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{msg_send, sel, ClassType, Message};
use objc2_app_kit::{NSFilePromiseReceiver, NSPasteboard, NSPasteboardTypeFileURL, NSView};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSOperationQueue, NSString, NSURL};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static DROPS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static HOVER: AtomicBool = AtomicBool::new(false);
static CTX: OnceLock<egui::Context> = OnceLock::new();

const NS_DRAG_OPERATION_COPY: usize = 1;

/// Files delivered since the last call.
pub fn take_drops() -> Vec<PathBuf> {
    std::mem::take(&mut *DROPS.lock().unwrap())
}

pub fn is_hovering() -> bool {
    HOVER.load(Ordering::Relaxed)
}

fn repaint() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

fn push(path: PathBuf) {
    DROPS.lock().unwrap().push(path);
    repaint();
}

extern "C-unwind" fn dragging_entered(_this: &AnyObject, _sel: Sel, _sender: &AnyObject) -> usize {
    HOVER.store(true, Ordering::Relaxed);
    repaint();
    NS_DRAG_OPERATION_COPY
}

extern "C-unwind" fn dragging_exited(_this: &AnyObject, _sel: Sel, _sender: *mut AnyObject) {
    HOVER.store(false, Ordering::Relaxed);
    repaint();
}

extern "C-unwind" fn perform_drag(_this: &AnyObject, _sel: Sel, sender: &AnyObject) -> Bool {
    HOVER.store(false, Ordering::Relaxed);
    let pasteboard: Retained<NSPasteboard> = unsafe { msg_send![sender, draggingPasteboard] };

    // File promises first. Photos also puts file URLs on the pasteboard, but for a video those
    // point at a JPEG preview inside the library; those are swapped for originals in add_paths.
    if receive_promises(&pasteboard) {
        return Bool::YES;
    }

    // Plain files (Finder, file managers, apps that export before dragging).
    let url_class: &AnyClass = NSURL::class();
    let classes = NSArray::from_slice(&[url_class]);
    let mut got_files = false;
    if let Some(objects) = unsafe { pasteboard.readObjectsForClasses_options(&classes, None) } {
        for obj in objects.iter() {
            if let Some(path) = obj.downcast_ref::<NSURL>().and_then(|u| u.to_file_path()) {
                // Paths inside the Photos library are previews; the app swaps them for originals.
                push(path);
                got_files = true;
            }
        }
    }
    Bool::new(got_files)
}

/// Ask the source app (Photos) to write the originals into a temp folder. False if none offered.
fn receive_promises(pasteboard: &NSPasteboard) -> bool {
    let receiver_class: &AnyClass = NSFilePromiseReceiver::class();
    let classes = NSArray::from_slice(&[receiver_class]);
    let Some(objects) = (unsafe { pasteboard.readObjectsForClasses_options(&classes, None) })
    else {
        return false;
    };
    if objects.is_empty() {
        return false;
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%3f").to_string();
    let dest = std::env::temp_dir().join("frameferry-drops").join(stamp);
    if std::fs::create_dir_all(&dest).is_err() {
        return false;
    }
    let Some(dest_url) = NSURL::from_directory_path(&dest) else {
        return false;
    };
    let queue = NSOperationQueue::new();
    let reader = RcBlock::new(|url: NonNull<NSURL>, error: *mut NSError| {
        if error.is_null() {
            if let Some(path) = unsafe { url.as_ref() }.to_file_path() {
                push(path);
            }
        }
    });
    let mut any = false;
    for obj in objects.iter() {
        if let Some(receiver) = obj.downcast_ref::<NSFilePromiseReceiver>() {
            unsafe {
                receiver.receivePromisedFilesAtDestination_options_operationQueue_reader(
                    &dest_url,
                    &NSDictionary::new(),
                    &queue,
                    &reader,
                );
            }
            any = true;
        }
    }
    any
}

/// Make the app window's content view accept Photos file promises and file URLs.
pub fn install(cc: &eframe::CreationContext<'_>) {
    let _ = CTX.set(cc.egui_ctx.clone());
    let Ok(handle) = cc.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    // SAFETY: winit guarantees ns_view is a live NSView for the window's lifetime.
    let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
    let class = view.class() as *const AnyClass as *mut AnyClass;
    unsafe {
        let add = |name: Sel, imp: Imp, types: &std::ffi::CStr| {
            objc2::ffi::class_replaceMethod(class, name, imp, types.as_ptr());
        };
        add(
            sel!(draggingEntered:),
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> usize, Imp>(
                dragging_entered,
            ),
            c"Q@:@",
        );
        add(
            sel!(draggingUpdated:),
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> usize, Imp>(
                dragging_entered,
            ),
            c"Q@:@",
        );
        add(
            sel!(draggingExited:),
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject), Imp>(
                dragging_exited,
            ),
            c"v@:@",
        );
        add(
            sel!(performDragOperation:),
            std::mem::transmute::<extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> Bool, Imp>(
                perform_drag,
            ),
            c"B@:@",
        );
        let promise_types = NSFilePromiseReceiver::readableDraggedTypes();
        let mut types: Vec<Retained<NSString>> = promise_types.to_vec();
        types.push(NSPasteboardTypeFileURL.retain());
        view.registerForDraggedTypes(&NSArray::from_retained_slice(&types));
    }
}
