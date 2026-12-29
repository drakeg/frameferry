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
    install_menu();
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

// ---------------------------------------------------------------------------------------------
// Native menu bar. winit only gives a bare app menu; we install a full one whose custom items
// send `menuAction:` to a tiny target object. Their tags are `crate::Action` values.

static MENU_ACTIONS: Mutex<Vec<isize>> = Mutex::new(Vec::new());

/// Menu commands chosen since the last call (as `Action` tags).
pub fn take_menu_actions() -> Vec<isize> {
    std::mem::take(&mut *MENU_ACTIONS.lock().unwrap())
}

extern "C-unwind" fn menu_action(_this: *mut AnyObject, _sel: Sel, sender: *mut AnyObject) {
    let Some(sender) = (unsafe { sender.as_ref() }) else {
        return;
    };
    let tag: isize = unsafe { msg_send![sender, tag] };
    MENU_ACTIONS.lock().unwrap().push(tag);
    repaint();
}

const CMD: usize = 1 << 20;
const SHIFT: usize = 1 << 17;
const OPT: usize = 1 << 19;
const CTRL: usize = 1 << 18;

fn class(name: &std::ffi::CStr) -> &'static AnyClass {
    AnyClass::get(name).expect("AppKit class")
}

unsafe fn new_menu(title: &str) -> Retained<AnyObject> {
    let m: Retained<AnyObject> = msg_send![class(c"NSMenu"), new];
    let _: () = msg_send![&*m, setTitle: &*NSString::from_str(title)];
    m
}

/// Add an item to `menu`. `target` None sends `action` up the responder chain (standard items).
unsafe fn add_item(
    menu: &AnyObject,
    title: &str,
    action: Sel,
    key: &str,
    mods: usize,
    target: Option<&AnyObject>,
    tag: isize,
) {
    let it: Retained<AnyObject> = msg_send![class(c"NSMenuItem"), new];
    let _: () = msg_send![&*it, setTitle: &*NSString::from_str(title)];
    let _: () = msg_send![&*it, setAction: action];
    let _: () = msg_send![&*it, setKeyEquivalent: &*NSString::from_str(key)];
    let _: () = msg_send![&*it, setKeyEquivalentModifierMask: mods];
    let _: () = msg_send![&*it, setTarget: target];
    let _: () = msg_send![&*it, setTag: tag];
    let _: () = msg_send![menu, addItem: &*it];
}

unsafe fn add_sep(menu: &AnyObject) {
    let sep: Retained<AnyObject> = msg_send![class(c"NSMenuItem"), separatorItem];
    let _: () = msg_send![menu, addItem: &*sep];
}

/// Attach `sub` to the main menu bar under `title`.
unsafe fn attach(bar: &AnyObject, title: &str, sub: &AnyObject) {
    let it: Retained<AnyObject> = msg_send![class(c"NSMenuItem"), new];
    let _: () = msg_send![&*it, setTitle: &*NSString::from_str(title)];
    let _: () = msg_send![&*it, setSubmenu: sub];
    let _: () = msg_send![bar, addItem: &*it];
}

pub fn install_menu() {
    use crate::Action as A;
    unsafe {
        let mut b = objc2::runtime::ClassBuilder::new(c"FFMenuTarget", class(c"NSObject"))
            .expect("FFMenuTarget registered once");
        b.add_method(
            sel!(menuAction:),
            menu_action as extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject),
        );
        let cls = b.register();
        let target: Retained<AnyObject> = msg_send![cls, new];
        // The menu holds its target weakly; keep it alive for the app's lifetime.
        let target: &'static AnyObject = &*Retained::into_raw(target);
        let t = Some(target);
        let act = sel!(menuAction:);

        let bar = new_menu("");

        let app = new_menu("FrameFerry");
        add_item(
            &app,
            "About FrameFerry",
            sel!(orderFrontStandardAboutPanel:),
            "",
            0,
            None,
            0,
        );
        add_sep(&app);
        add_item(&app, "Hide FrameFerry", sel!(hide:), "h", CMD, None, 0);
        add_item(
            &app,
            "Hide Others",
            sel!(hideOtherApplications:),
            "h",
            CMD | OPT,
            None,
            0,
        );
        add_item(
            &app,
            "Show All",
            sel!(unhideAllApplications:),
            "",
            0,
            None,
            0,
        );
        add_sep(&app);
        add_item(&app, "Quit FrameFerry", sel!(terminate:), "q", CMD, None, 0);
        attach(&bar, "FrameFerry", &app);

        let file = new_menu("File");
        add_item(&file, "Add Files…", act, "o", CMD, t, A::AddFiles as isize);
        add_item(
            &file,
            "Import from Device…",
            act,
            "i",
            CMD,
            t,
            A::Browse as isize,
        );
        add_item(
            &file,
            "Add Selected from Photos",
            act,
            "i",
            CMD | SHIFT,
            t,
            A::AddFromPhotos as isize,
        );
        add_sep(&file);
        add_item(&file, "Convert", act, "\r", CMD, t, A::Convert as isize);
        add_item(&file, "Stop", act, ".", CMD, t, A::Stop as isize);
        add_item(&file, "Clear List", act, "\u{8}", CMD, t, A::Clear as isize);
        add_sep(&file);
        add_item(
            &file,
            "Choose Output Folder…",
            act,
            "o",
            CMD | OPT,
            t,
            A::ChooseOut as isize,
        );
        add_item(
            &file,
            "Show Output Folder in Finder",
            act,
            "o",
            CMD | SHIFT,
            t,
            A::RevealOut as isize,
        );
        add_sep(&file);
        add_item(
            &file,
            "Close Window",
            sel!(performClose:),
            "w",
            CMD,
            None,
            0,
        );
        attach(&bar, "File", &file);

        let view = new_menu("View");
        add_item(
            &view,
            "Enter Full Screen",
            sel!(toggleFullScreen:),
            "f",
            CMD | CTRL,
            None,
            0,
        );
        attach(&bar, "View", &view);

        let window = new_menu("Window");
        add_item(
            &window,
            "Minimize",
            sel!(performMiniaturize:),
            "m",
            CMD,
            None,
            0,
        );
        add_item(&window, "Zoom", sel!(performZoom:), "", 0, None, 0);
        add_sep(&window);
        add_item(
            &window,
            "Bring All to Front",
            sel!(arrangeInFront:),
            "",
            0,
            None,
            0,
        );
        attach(&bar, "Window", &window);

        let help = new_menu("Help");
        add_item(&help, "FrameFerry Help", act, "?", CMD, t, A::Help as isize);
        add_item(
            &help,
            "Keyboard Shortcuts",
            act,
            "/",
            CMD,
            t,
            A::Shortcuts as isize,
        );
        add_item(&help, "Report an Issue…", act, "", 0, t, A::Issues as isize);
        attach(&bar, "Help", &help);

        let nsapp: Retained<AnyObject> = msg_send![class(c"NSApplication"), sharedApplication];
        let _: () = msg_send![&*nsapp, setMainMenu: &*bar];
        let _: () = msg_send![&*nsapp, setWindowsMenu: &*window];
        let _: () = msg_send![&*nsapp, setHelpMenu: &*help];
    }
}
