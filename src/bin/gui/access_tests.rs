//! The app used without a mouse, through the same tree that screen readers get. After every
//! `run()` the harness also fails when a control has no name.

use super::*;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;

type Window = Harness<'static, Option<App>>;

/// The app with its settings in `dir`, and `files` (made up) in the list.
fn window(dir: &Path, files: &[&str]) -> Window {
    let paths: Vec<PathBuf> = files.iter().map(|f| dir.join(f)).collect();
    for p in &paths {
        std::fs::write(p, p.to_string_lossy().as_bytes()).unwrap();
    }
    let (store, out) = (dir.join("settings.json"), dir.join("out"));
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 700.0))
        .build_ui_state(
            move |ui, app: &mut Option<App>| {
                app.get_or_insert_with(|| {
                    let mut a = App::with_settings(ui.ctx(), Some(store.clone()));
                    a.out_dir.clone_from(&out);
                    a.with_args(paths.clone())
                })
                .draw(ui);
            },
            None,
        );
    h.run_ok();
    h
}

fn app(h: &Window) -> &App {
    h.state().as_ref().unwrap()
}

fn press(h: &mut Window, key: egui::Key) {
    h.key_press(key);
    h.run_steps(4);
}

/// Label of what has the keyboard focus.
fn focused(h: &Window) -> Option<String> {
    let node = h.root().children_recursive().find(|n| n.is_focused())?;
    node.accesskit_node().label()
}

/// Tab until `name` has the focus.
fn tab_to(h: &mut Window, name: &str) {
    let mut seen = vec![];
    for _ in 0..60 {
        press(h, egui::Key::Tab);
        let now = focused(h).unwrap_or_default();
        if now.starts_with(name) {
            return;
        }
        seen.push(now);
    }
    panic!("Tab never reaches {name:?}, only {seen:#?}");
}

#[test]
fn every_control_is_reached_with_tab() {
    let d = tempfile::tempdir().unwrap();
    let mut h = window(d.path(), &["a.jpg", "b.MOV"]);
    for name in [
        "Add Files",
        "Import from Device",
        "Clear",
        "Convert 2 items",
        "Output format",
        "Change",
        "File names",
        "Insert {date}",
        "Sort into date folders",
        "Slo-mo clips",
        "More for a.jpg",
        "Remove b.MOV from the list",
    ] {
        tab_to(&mut h, name);
    }
}

#[test]
fn options_and_rows_work_from_the_keyboard() {
    let d = tempfile::tempdir().unwrap();
    let mut h = window(d.path(), &["a.jpg", "b.jpg", "c.jpg"]);
    tab_to(&mut h, "Make edit proxies");
    press(&mut h, egui::Key::Space);
    assert!(app(&h).proxies);

    // move b down through its menu; the focus goes along
    tab_to(&mut h, "More for b.jpg");
    press(&mut h, egui::Key::Space);
    tab_to(&mut h, "Move down");
    press(&mut h, egui::Key::Enter);
    let names = |h: &Window| -> Vec<String> {
        let items = &app(h).items;
        items.iter().map(|i| i.name().into_owned()).collect()
    };
    assert_eq!(names(&h), ["a.jpg", "c.jpg", "b.jpg"]);
    assert_eq!(focused(&h).as_deref(), Some("More for b.jpg"));

    // removing a row leaves the focus in the list
    tab_to(&mut h, "Remove a.jpg");
    press(&mut h, egui::Key::Space);
    assert_eq!(names(&h), ["c.jpg", "b.jpg"]);
    assert_eq!(focused(&h).as_deref(), Some("More for c.jpg"));
}

#[test]
fn windows_take_the_focus_and_close_with_escape() {
    let d = tempfile::tempdir().unwrap();
    let mut h = window(d.path(), &[]);
    let ctx = h.ctx.clone();
    for a in [Action::About, Action::Shortcuts] {
        h.state_mut().as_mut().unwrap().do_action(a, &ctx);
        h.run_steps(4);
        assert_eq!(focused(&h).as_deref(), Some("Close"), "{a:?}");
        press(&mut h, egui::Key::Escape);
        assert!(h.query_by_label("Close").is_none(), "{a:?}");
    }
}

#[test]
fn messages_are_announced_and_errors_are_text() {
    let d = tempfile::tempdir().unwrap();
    let mut h = window(d.path(), &["a.jpg"]);
    let status = h.get_by_role(egui::accesskit::Role::Status);
    let node = status.accesskit_node();
    assert_eq!(node.label().as_deref(), Some("Added 1 item(s)."));
    assert_eq!(node.live(), egui::accesskit::Live::Polite);
    h.state_mut().as_mut().unwrap().items[0].status = Status::Failed("ffmpeg: no space".into());
    h.run_steps(4);
    h.get_by_label("ffmpeg: no space");
}

#[test]
fn device_items_are_picked_with_the_keyboard() {
    let d = tempfile::tempdir().unwrap();
    let card = d.path().join("card/DCIM/100CANON");
    std::fs::create_dir_all(&card).unwrap();
    for n in 0..60 {
        std::fs::write(card.join(format!("IMG_{n:02}.JPG")), "x").unwrap();
    }
    let mut h = window(d.path(), &[]);
    let ctx = h.ctx.clone();
    let folder = Some(d.path().join("card"));
    h.state_mut()
        .as_mut()
        .unwrap()
        .open_browser(&ctx, folder, false);
    for _ in 0..200 {
        h.run_steps(1);
        if h.query_by_label("Select all").is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    h.run_steps(4);
    // newest first, so the highest number
    tab_to(&mut h, "IMG_59.JPG, photo, ");
    press(&mut h, egui::Key::Space);
    press(&mut h, egui::Key::ArrowRight);
    assert!(focused(&h).unwrap().starts_with("IMG_58.JPG"));
    press(&mut h, egui::Key::ArrowRight);
    // up to here
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Space);
    h.run_steps(4);
    h.get_by_label("Import 3");
    // the last one is far below what fits in the window
    press(&mut h, egui::Key::End);
    h.run_steps(20);
    assert!(
        focused(&h).unwrap().starts_with("IMG_00.JPG"),
        "{:?}",
        focused(&h)
    );
    press(&mut h, egui::Key::ArrowUp);
    press(&mut h, egui::Key::Space);
    h.get_by_label("Import 4");
    press(&mut h, egui::Key::Home);
    h.run_steps(20);
    assert!(focused(&h).unwrap().starts_with("IMG_59.JPG"));
    // one Tab leaves the grid instead of going through 60 items
    press(&mut h, egui::Key::Tab);
    assert!(!focused(&h).unwrap_or_default().starts_with("IMG_"));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(4);
    h.get_by_label("Import 60");
}
