//! File → Package…: the dialog, saving first, the folder or the downloaded zip, Show Package.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use craft::ui::dialog::{DialogId, HeldOk, dialog_id};
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::file_access::{Access, AutomationRoots};

use super::*;
use crate::i18n::LangExt as _;
use crate::tests_background::{Files, Gate, written};
use crate::{VectorcraftApp, background};

/// A fresh folder for one test (removed when dropped).
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vectorcraft-ui-package-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An app with a window, so its dialogs have a host.
fn windowed() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    // A window context and a held file service.
    let _ = crate::tests::picks::scripted(&mut app);
    app
}

/// The id of the Package dialog.
fn package_id() -> DialogId {
    dialog_id("package")
}

/// Runs `f` on the open Package dialog.
fn with_package<R>(app: &VectorcraftApp, f: impl FnOnce(&mut HostedParamDialog) -> R) -> Option<R> {
    app.dialogs()?.with(|host| host.get_mut_by_id::<HostedParamDialog>(package_id()).map(f))
}

/// Sets the Package dialog's field `field`, as automation does.
fn set(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, package_id(), field, value))
}

/// Presses OK on the dialog `id`: it files its answer, the pump runs the app's OK and answers it, and a second OK
/// closes the dialog when the answer was accepted. Whether it closed.
fn press_ok_on(app: &mut VectorcraftApp, id: DialogId) -> bool {
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    let dialogs = app.dialogs().unwrap();
    dialogs.with(|host| host.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
    // A refused answer keeps the dialog open with its reason: another press would file the answer again.
    if matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(_))) {
        return false;
    }
    dialogs.with(|host| host.confirm_by_id(&ctx, id))
}

/// [`press_ok_on`] the Package dialog.
fn press_ok(app: &mut VectorcraftApp) -> bool {
    press_ok_on(app, package_id())
}

fn held_state(app: &VectorcraftApp) -> Option<HeldOk> {
    app.dialogs().unwrap().with(|host| host.held_state(package_id()))
}

/// What OK does with the dialog's values, for a test that reads the reply (the dialog stays open).
fn reply(app: &mut VectorcraftApp) -> Result<Value, String> {
    let fields = with_package(app, |d| d.fields().clone()).expect("the Package dialog is open");
    package::confirm(app, &fields)
}

/// The question the package asked (the one that is not the Package dialog), if one is open.
fn question_id(app: &VectorcraftApp) -> Option<DialogId> {
    let opened = app.dialogs()?.with(|host| host.open_dialogs());
    opened.into_iter().rev().find(|d| d.id != package_id()).map(|d| d.id)
}

/// Answers the question the package asked with OK, and runs what it asks for.
fn answer_question(app: &mut VectorcraftApp) {
    let id = question_id(app).expect("a question is open");
    press_ok_on(app, id);
}

/// Closes every open dialog, as Escape would.
fn close_all(app: &VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    app.dialogs().unwrap().with(|host| {
        for d in host.open_dialogs().into_iter().rev() {
            host.cancel_by_id(&ctx, d.id);
        }
    });
}

/// An app writing through `std::fs`, with a saved document holding a placed linked image.
fn saved(dir: &Folder) -> VectorcraftApp {
    let mut app = windowed();
    #[cfg(not(target_arch = "wasm32"))]
    {
        app.services.write_new = Some(crate::testing::new_file_writer());
    }
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(300, 300, image::Rgba([1, 2, 3, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    std::fs::write(dir.path("pic.png"), &png).unwrap();
    app.run("file.place", json!({"path": dir.path("pic.png")})).unwrap();
    app.run("document.save", json!({"path": dir.path("card.vectorcraft")})).unwrap();
    app
}

#[test]
fn an_unsaved_document_is_offered_save_as_first() {
    let mut app = windowed();
    assert!(!crate::menus::enabled(&app, "ui.packageDialog"), "no document");
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("ui.packageDialog", json!({})).unwrap();
    let (_, _, command) = confirm::open_question(&app).unwrap();
    assert_eq!(command, "file.saveAs");
    assert!(with_package(&app, |_| ()).is_none(), "no Package dialog for a document never saved");
}

#[test]
fn package_writes_the_folder_then_offers_to_show_it() {
    let dir = Folder::new("folder");
    let mut app = saved(&dir);
    app.run("ui.packageDialog", json!({})).unwrap();
    let (name, copy_fonts, folder) = with_package(&app, |d| {
        (d.fields().text("name").map(str::to_string), d.fields().bool("copyFonts"), d.fields().text("folder").map(str::to_string))
    })
    .unwrap();
    assert_eq!((name.as_deref(), copy_fonts), (Some("card Folder"), Some(true)));
    assert_eq!(folder.as_deref().map(std::path::Path::new), Some(dir.0.as_path()), "next to the document");
    let out = dir.path("out");
    std::fs::create_dir_all(&out).unwrap();
    set(&app, "folder", json!(out)).unwrap();
    // Unsaved changes are saved first.
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    assert!(press_ok(&mut app), "the accepted OK closes the dialog");
    assert!(!app.session.active().unwrap().is_dirty());
    let root = std::path::Path::new(&out).join("card Folder");
    assert!(root.join("card.vectorcraft").is_file() && root.join("Links/pic.png").is_file());
    // The offer to show the folder stays open after the Package dialog closes.
    let (_, detail, command) = confirm::open_question(&app).unwrap();
    assert_eq!(command, "file.showPackage");
    assert!(detail.contains(root.to_string_lossy().as_ref()), "{detail}");
    assert!(with_package(&app, |_| ()).is_none());
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let o = opened.clone();
    app.services.open_file = Some(Box::new(move |p: &str| {
        o.borrow_mut().push(p.to_string());
        Ok(())
    }));
    answer_question(&mut app);
    assert_eq!(opened.borrow().first().map(std::path::PathBuf::from), Some(root));
}

/// [`saved`] with a thread-safe writer, the background thread's, that records the files it is
/// given once `gate` opens.
fn saved_with_worker(dir: &Folder, gate: &Gate) -> (VectorcraftApp, Files) {
    let mut app = saved(dir);
    let (files, g) = (Files::default(), gate.clone());
    let recorded = files.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        g.wait();
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    let write = app.services.write_shared.clone().unwrap();
    app.services.write_new = Some(Arc::new(move |path, bytes| {
        if std::path::Path::new(path).exists() {
            return Ok(false);
        }
        write(path, bytes).map(|()| true)
    }));
    (app, files)
}

/// Open the Package dialog for a package in `out`.
fn package_dialog(app: &mut VectorcraftApp, out: &str) {
    app.run("ui.packageDialog", json!({})).unwrap();
    set(app, "folder", json!(out)).unwrap();
}

#[test]
fn package_opening_drawing_is_required_before_saving_or_packaging() {
    let dir = Folder::new("opening-drawing");
    let mut app = saved(&dir);
    let source = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let destination = app.session.active().unwrap().uid;
    let destination_path = dir.path("destination.vectorcraft");
    app.run("document.save", json!({"path": destination_path})).unwrap();
    let saved_destination = std::fs::read(&destination_path).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();

    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, source);
    let out = dir.path("out");
    package_dialog(&mut app, &out);
    app.run("document.activate", json!({"index": 1})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, destination);
    let accepted = press_ok(&mut app);
    assert!(app.session.active().unwrap().is_dirty(), "Package leaves the different drawing unsaved");
    assert_eq!(std::fs::read(&destination_path).unwrap(), saved_destination);
    let package = std::path::Path::new(&out).join("card Folder");
    assert!(!package.exists());
    assert!(!accepted && matches!(held_state(&app), Some(HeldOk::Refused(_))));

    app.run("document.activate", json!({"index": 0})).unwrap();
    assert!(press_ok(&mut app));
    assert!(package.join("card.vectorcraft").is_file());
    assert!(!package.join("destination.vectorcraft").exists());
}

#[test]
fn package_is_written_in_the_background_as_it_is_at_once() {
    let dir = Folder::new("background");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let out = dir.path("out");
    let root = std::path::Path::new(&out).join("card Folder");
    // With Background Export off, the package is written at once through the UI thread's writer.
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": false}})).unwrap();
    package_dialog(&mut app, &out);
    let at_once = reply(&mut app).unwrap();
    let want: Vec<(String, Vec<u8>)> = at_once["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| root.join(f.as_str().unwrap()))
        .map(|p| (p.to_string_lossy().into_owned(), std::fs::read(&p).unwrap()))
        .collect();
    assert_eq!(want.len(), 3, "the document, its linked file and the report: {at_once}");
    let (status, detail) = (app.ui.status.clone(), confirm::open_question(&app).unwrap().1);
    std::fs::remove_dir_all(&root).unwrap();
    close_all(&app);
    // With Background Export on, the dialog closes at once, and the same files are written later.
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": true}})).unwrap();
    package_dialog(&mut app, &out);
    assert!(press_ok(&mut app), "closed");
    assert!(with_package(&app, |_| ()).is_none());
    assert!(app.background.jobs.last().is_some_and(|job| job.label.starts_with("Packaging card Folder")), "the job is named for the folder");
    assert!(written(&files).is_empty(), "nothing written yet");
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(*files.lock().unwrap(), want);
    assert_eq!(app.ui.status, status);
    let (_, later_detail, command) = confirm::open_question(&app).unwrap();
    assert_eq!((command.as_str(), later_detail), ("file.showPackage", detail));
}

/// A package into a folder that holds files of the same names asks before it replaces them, with
/// Background Export off and on: Cancel writes nothing, and OK writes the package.
#[test]
fn package_asks_before_replacing_files_that_are_there() {
    for in_background in [false, true] {
        let dir = Folder::new(if in_background { "replace-background" } else { "replace" });
        let gate = Gate::default();
        gate.open();
        let (mut app, files) = saved_with_worker(&dir, &gate);
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        app.session.execute("prefs.set", &json!({"values": {"backgroundExport": in_background}})).unwrap();
        #[cfg(not(target_arch = "wasm32"))]
        if !in_background {
            app.services.write_new = Some(crate::testing::new_file_writer());
        }
        let out = dir.path("out");
        let root = std::path::Path::new(&out).join("card Folder");
        let links = root.join("Links");
        std::fs::create_dir_all(&links).unwrap();
        std::fs::write(links.join("pic.png"), b"other art").unwrap();
        for proceed in [false, true] {
            package_dialog(&mut app, &out);
            assert!(press_ok(&mut app), "closed");
            background::wait_all(&mut app);
            // The question asked while the dialog closes opens on the next frame.
            let ctx = app.ui_ctx.clone().unwrap();
            crate::tests::picks::draw_dialogs(&mut app, &ctx);
            let there = confirm::open_replace_files(&app).unwrap_or_default();
            assert_eq!(there.iter().map(std::path::PathBuf::from).collect::<Vec<_>>(), [links.join("pic.png")], "in the background: {in_background}");
            crate::tests::picks::answer_replace(&mut app, proceed);
            crate::tests::picks::draw_dialogs(&mut app, &ctx);
            background::wait_all(&mut app);
            let packaged = if in_background { !written(&files).is_empty() } else { root.join("card.vectorcraft").is_file() };
            assert_eq!(packaged, proceed, "in the background: {in_background}");
            if !in_background {
                assert_eq!(std::fs::read(links.join("pic.png")).unwrap() == b"other art", !proceed);
            }
        }
        assert_eq!(confirm::open_question(&app).unwrap().2, "file.showPackage");
    }
}

#[test]
fn edits_after_ok_do_not_reach_the_package() {
    let dir = Folder::new("snapshot");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let nodes = app.session.active().unwrap().doc.node_count();
    package_dialog(&mut app, &dir.path("out"));
    assert_eq!(reply(&mut app).unwrap()["background"], true);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    // A dialog opened meanwhile stays open; the status bar reports the package.
    app.run("ui.packageDialog", json!({})).unwrap();
    gate.open();
    background::wait_all(&mut app);
    assert!(with_package(&app, |_| ()).is_some(), "the dialog opened meanwhile stays");
    assert!(app.ui.status.starts_with("Packaged 3 files in "), "{}", app.ui.status);
    let files = files.lock().unwrap();
    let (_, bytes) = files.iter().find(|(p, _)| p.ends_with("card.vectorcraft")).unwrap();
    assert_eq!(vectorcraft_format::load(bytes).unwrap().node_count(), nodes, "the document as it was at OK");
    assert!(files.iter().any(|(p, _)| p.ends_with("pic.png")), "its linked file");
}

#[test]
fn a_dirty_documents_save_is_written_before_its_package() {
    let dir = Folder::new("dirty");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let (doc, out) = (dir.path("card.vectorcraft"), dir.path("out"));
    // With Background Export on, the save and the package both run in the background, and the
    // package starts once the save is written.
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    package_dialog(&mut app, &out);
    // A thread opens the gate after 10 s at the latest, so a confirm that waits for the save ends.
    let opener = gate.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(10));
        opener.open();
    });
    assert_eq!(reply(&mut app).unwrap()["background"], true);
    assert_eq!(app.background.jobs.len(), 1, "the save; the package waits for it");
    gate.open();
    background::wait_all(&mut app);
    let paths = written(&files);
    assert_eq!(paths.first(), Some(&doc), "{paths:?}");
    assert_eq!(paths.len(), 4, "{paths:?}");
    assert!(!app.session.active().unwrap().is_dirty());
    // With Background Export off, the package is made at once, after the background save. The
    // interface does not wait for either.
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": false}})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    package_dialog(&mut app, &out);
    let waited = gate.open_on_wait();
    assert_eq!(reply(&mut app).unwrap()["background"], true);
    assert!(!waited.get(), "the interface waited for the save");
    let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
    assert!(!packaged.exists(), "the package comes after the save");
    gate.open();
    background::wait_all(&mut app);
    assert!(packaged.is_file());
    assert_eq!(written(&files), [doc]);
    assert!(app.background.jobs.is_empty() && !app.session.active().unwrap().is_dirty());
    assert!(app.ui.status.starts_with("Packaged 3 files in "), "the package's status came last: {}", app.ui.status);
}

/// A save before packaging that fails writes no package, with Background Export on or off.
#[test]
fn a_failed_save_before_packaging_writes_no_package() {
    let dir = Folder::new("failed-save");
    let (doc, out) = (dir.path("card.vectorcraft"), dir.path("out"));
    let root = std::path::Path::new(&out).join("card Folder");
    for background_export in [true, false] {
        let mut app = saved(&dir);
        let (files, refused) = (Files::default(), doc.clone());
        let recorded = files.clone();
        app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
            if p == refused {
                return Err("Access is denied. (os error 5)".into());
            }
            recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
            Ok(())
        }));
        app.session.execute("prefs.set", &json!({"values": {"backgroundExport": background_export}})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        package_dialog(&mut app, &out);
        assert_eq!(reply(&mut app).unwrap()["background"], true, "Background Export {background_export}");
        background::wait_all(&mut app);
        assert!(app.ui.status.contains("Access is denied"), "{}", app.ui.status);
        assert!(written(&files).is_empty(), "Background Export {background_export}: {:?}", written(&files));
        assert!(!root.exists(), "Background Export {background_export}: no package folder");
        assert!(app.session.active().unwrap().is_dirty(), "the save failed");
    }
}

/// A save before packaging that Cancel Save stops writes no package either: the document keeps
/// its unsaved changes, so the package would not hold it as saved.
#[test]
fn a_canceled_save_before_packaging_writes_no_package() {
    let dir = Folder::new("canceled-save");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let out = dir.path("out");
    // An export holds the worker, so the save waits behind it and Cancel comes before it starts.
    crate::io::export(&mut app, Some("svg"), Some(dir.path("first.svg")), &json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    package_dialog(&mut app, &out);
    assert_eq!(reply(&mut app).unwrap()["background"], true);
    assert_eq!(app.run("file.cancelSave", json!({})).unwrap()["cancelled"], 1);
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(written(&files), [dir.path("first.svg")], "only the export");
    assert!(!std::path::Path::new(&out).join("card Folder").exists(), "no package folder");
    assert!(app.session.active().unwrap().is_dirty(), "the save was canceled");
}

/// Cancel Export drops a package that waits for the document's save, and the save goes on.
#[test]
fn cancel_export_drops_a_package_that_waits_for_its_save() {
    for background_export in [true, false] {
        let dir = Folder::new("canceled-package");
        let gate = Gate::default();
        let (mut app, files) = saved_with_worker(&dir, &gate);
        app.session.execute("prefs.set", &json!({"values": {"backgroundExport": background_export}})).unwrap();
        let out = dir.path("out");
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        package_dialog(&mut app, &out);
        assert_eq!(reply(&mut app).unwrap()["background"], true);
        assert!(app.background.running(background::Kind::Export), "Cancel Export is available");
        app.run("file.cancelExport", json!({})).unwrap();
        gate.open();
        background::wait_all(&mut app);
        assert_eq!(written(&files), [dir.path("card.vectorcraft")], "Background Export {background_export}");
        assert!(!std::path::Path::new(&out).join("card Folder").exists(), "Background Export {background_export}");
        assert!(!app.session.active().unwrap().is_dirty(), "the save was written");
    }
}

/// What another app wrote over the document's file.
const OTHER: &[u8] = b"another app wrote this";

/// Writes [`OTHER`] over the document's file, changes the document and presses OK in a Package dialog for `out`,
/// which closes with the changed-on-disk question open.
fn package_over_a_changed_file(app: &mut VectorcraftApp, dir: &Folder, out: &str) {
    std::fs::write(dir.path("card.vectorcraft"), OTHER).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    package_dialog(app, out);
    assert!(press_ok(app), "OK closes the dialog");
    crate::io::save::wait_for_checks(app);
    assert!(question_id(app).is_some(), "the save asks about the changed file: {}", app.ui.status);
}

/// Runs a job that reads the document in front until `gate` opens: the document's saves and packages wait in the queue
/// behind it. An export does not hold them back.
fn hold_document(app: &mut VectorcraftApp, gate: &Gate) {
    let (uid, gate) = (app.session.active().unwrap().uid, gate.clone());
    let work = move |_: background::Writer| {
        gate.wait();
        Ok(Value::Null)
    };
    let r = background::run(app, true, "Working".into(), Some(uid), work, |_, r| r).unwrap();
    assert_eq!(r["background"], true, "the job runs on the worker");
}

/// Answers the changed-on-disk question with its button `choice`, or with Cancel, and lets the save go on.
fn answer_changed_file(app: &mut VectorcraftApp, choice: Option<&str>) {
    let id = question_id(app).expect("the changed-on-disk question is open");
    match choice {
        Some(choice) => crate::tests::picks::answer_dialog(app, id, &[("choice", json!(choice))], true),
        None => crate::tests::picks::cancel_dialog(app, id),
    }
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::poll(app, &ctx);
}

/// The save before packaging asks before it writes over a file another app changed. Cancel leaves that file and
/// writes no package; Replace writes the document and then its package.
#[test]
fn a_package_asks_before_its_save_replaces_a_changed_file() {
    for replace in [false, true] {
        let dir = Folder::new(if replace { "changed-replace" } else { "changed-cancel" });
        let mut app = saved(&dir);
        let (doc, out) = (dir.path("card.vectorcraft"), dir.path("out"));
        let root = std::path::Path::new(&out).join("card Folder");
        package_over_a_changed_file(&mut app, &dir, &out);
        background::wait_all(&mut app);
        assert_eq!(std::fs::read(&doc).unwrap(), OTHER, "nothing is written before the answer");
        assert!(!root.exists(), "no package before the answer");
        answer_changed_file(&mut app, replace.then_some("proceed"));
        background::wait_all(&mut app);
        assert_eq!(std::fs::read(&doc).unwrap() == OTHER, !replace, "Replace {replace}");
        assert_eq!(root.join("card.vectorcraft").is_file(), replace, "Replace {replace}: {}", app.ui.status);
        assert_eq!(app.session.active().unwrap().is_dirty(), !replace, "Replace {replace}");
    }
}

/// After Replace, a save written in the background comes before its package, and a save that fails leaves no package.
#[test]
fn a_package_follows_the_background_save_that_replaces_a_changed_file() {
    for fails in [false, true] {
        let dir = Folder::new(if fails { "changed-fails" } else { "changed-background" });
        let gate = Gate::default();
        gate.open();
        let (mut app, files) = saved_with_worker(&dir, &gate);
        let (doc, out) = (dir.path("card.vectorcraft"), dir.path("out"));
        if fails {
            let refused = doc.clone();
            let write = app.services.write_shared.take().unwrap();
            app.services.write_shared =
                Some(Arc::new(move |p: &str, b: &[u8]| if p == refused { Err("Access is denied. (os error 5)".into()) } else { write(p, b) }));
        }
        package_over_a_changed_file(&mut app, &dir, &out);
        answer_changed_file(&mut app, Some("proceed"));
        background::wait_all(&mut app);
        let paths = written(&files);
        if fails {
            assert!(paths.is_empty(), "the save failed: {paths:?}");
            assert!(app.session.active().unwrap().is_dirty(), "the save failed");
        } else {
            assert_eq!((paths.first(), paths.len()), (Some(&doc), 4), "{paths:?}");
            assert!(app.ui.status.starts_with("Packaged 3 files in "), "{}", app.ui.status);
        }
    }
}

/// While the save compares a file that holds the same bytes, the package waits: it goes on without a question, with
/// the document as it was at OK. A second package is refused until then, and another document stays in front.
#[test]
fn a_package_goes_on_after_its_save_compares_the_file() {
    let dir = Folder::new("compared");
    let mut app = saved(&dir);
    let (doc, out) = (dir.path("card.vectorcraft"), dir.path("out"));
    let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
    let later = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(4_000_000_000);
    std::fs::File::options().write(true).open(&doc).unwrap().set_modified(later).unwrap();
    let rect = json!({"x": 0, "y": 0, "width": 10, "height": 10});
    app.run("shape.rectangle", rect.clone()).unwrap();
    let nodes = app.session.active().unwrap().doc.node_count();
    package_dialog(&mut app, &out);
    app.saves.hold_answers = true;
    assert!(press_ok(&mut app), "OK closes the dialog");
    app.run("shape.rectangle", rect).unwrap();
    package_dialog(&mut app, &out);
    assert_eq!(reply(&mut app).unwrap_err(), craft::dialogs::save::SAVE_IN_PROGRESS.english, "one package waits for the save");
    close_all(&app);
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let front = app.session.active().unwrap().uid;
    background::wait_all(&mut app);
    assert!(!packaged.exists(), "the package waits for the comparison");
    crate::io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    let package = vectorcraft_format::load(&std::fs::read(&packaged).unwrap()).unwrap();
    assert_eq!(package.node_count(), nodes, "the document as it was at OK");
    let saved = vectorcraft_format::load(&std::fs::read(&doc).unwrap()).unwrap();
    assert!(saved.node_count() > nodes, "the save writes the document as it is then");
    assert_eq!(app.session.active().unwrap().uid, front, "the other document stays in front");
}

/// Save As in the changed-on-disk question leaves the changed file, and the package is named by the file picked.
#[test]
fn a_package_follows_save_as_from_the_changed_file_question() {
    let dir = Folder::new("changed-save-as");
    let mut app = saved(&dir);
    let picker = crate::tests::picks::scripted(&mut app);
    let out = dir.path("out");
    let root = std::path::Path::new(&out).join("card Folder");
    package_over_a_changed_file(&mut app, &dir, &out);
    answer_changed_file(&mut app, Some("alternate"));
    background::wait_all(&mut app);
    assert!(!root.exists(), "no package while the panel is open");
    picker.answer_saved(&dir.path("second.vectorcraft"), None);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::poll(&mut app, &ctx);
    background::wait_all(&mut app);
    assert_eq!(std::fs::read(dir.path("card.vectorcraft")).unwrap(), OTHER, "the changed file stays");
    assert!(root.join("second.vectorcraft").is_file(), "{}", app.ui.status);
    assert!(!root.join("card.vectorcraft").exists());
}

/// A file picked by a name without its extension asks before it replaces the file the full name has: the package
/// follows Replace, and Cancel leaves no package.
#[test]
fn a_package_follows_the_replace_question_of_a_picked_file() {
    for replace in [false, true] {
        let dir = Folder::new(if replace { "picked-replace" } else { "picked-cancel" });
        let mut app = saved(&dir);
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        let picker = crate::tests::picks::scripted(&mut app);
        let (second, out) = (dir.path("second.vectorcraft"), dir.path("out"));
        let packaged = std::path::Path::new(&out).join("card Folder/second.vectorcraft");
        std::fs::write(&second, OTHER).unwrap();
        package_over_a_changed_file(&mut app, &dir, &out);
        answer_changed_file(&mut app, Some("alternate"));
        picker.answer_saved(&dir.path("second"), None);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        background::wait_all(&mut app);
        assert_eq!(crate::tests::picks::replace_asked(&app).as_deref(), Some("second.vectorcraft"));
        assert!(!packaged.exists(), "no package before the answer");
        crate::tests::picks::answer_replace(&mut app, replace);
        crate::tests::picks::poll(&mut app, &ctx);
        background::wait_all(&mut app);
        assert_eq!(std::fs::read(&second).unwrap() != OTHER, replace, "Replace {replace}");
        assert_eq!(packaged.is_file(), replace, "Replace {replace}: {}", app.ui.status);
    }
}

/// Replace writes the document whose save asked, also when another one is in front by then. When that document was closed
/// or reverted, Replace writes nothing and the status bar says why.
#[test]
fn replacing_a_picked_file_writes_the_document_that_asked() {
    for case in ["behind", "closed", "reverted"] {
        let dir = Folder::new(&format!("replace-{case}"));
        let mut app = saved(&dir);
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        let picker = crate::tests::picks::scripted(&mut app);
        let (second, out) = (dir.path("second.vectorcraft"), dir.path("out"));
        let packaged = std::path::Path::new(&out).join("card Folder/second.vectorcraft");
        std::fs::write(&second, OTHER).unwrap();
        package_over_a_changed_file(&mut app, &dir, &out);
        answer_changed_file(&mut app, Some("alternate"));
        picker.answer_saved(&dir.path("second"), None);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        let asked = app.session.active().unwrap();
        let (uid, nodes) = (asked.uid, asked.doc.node_count());
        match case {
            "reverted" => app.session.active_mut().unwrap().reverts += 1,
            _ => {
                app.session.execute("file.new", &json!({"width": 50, "height": 50})).unwrap();
            }
        }
        if case == "closed" {
            assert!(app.session.close_document(0));
        }
        crate::tests::picks::answer_replace(&mut app, true);
        crate::tests::picks::poll(&mut app, &ctx);
        background::wait_all(&mut app);
        let written = std::fs::read(&second).unwrap();
        if case == "behind" {
            assert_eq!(vectorcraft_format::load(&written).unwrap().node_count(), nodes, "the document that asked: {}", app.ui.status);
            let other = app.session.documents().iter().find(|d| d.uid != uid).unwrap();
            assert_eq!(other.path, None, "the other document keeps no file");
        } else {
            assert_eq!(written, OTHER, "{case}: the picked file stays");
            let why = if case == "closed" { crate::file_asks::closed() } else { crate::file_asks::reverted() };
            assert_eq!(app.ui.status, why, "{case}");
        }
        assert_eq!(packaged.is_file(), case == "behind", "{case}: {}", app.ui.status);
    }
}

/// A save that waits in the queue behind a job of the document compares its file again when another app wrote it
/// meanwhile: it asks before it replaces that file.
#[test]
fn a_queued_save_asks_about_a_file_written_while_it_waited() {
    let dir = Folder::new("written-in-queue");
    let gate = Gate::default();
    let mut app = saved(&dir);
    app.services.write_shared = Some(Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    let doc = dir.path("card.vectorcraft");
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    hold_document(&mut app, &gate);
    app.run("file.save", json!({})).unwrap();
    assert_eq!(app.background.queued_labels().collect::<Vec<_>>(), ["Saving card.vectorcraft"], "the save waits for the job");
    std::fs::write(&doc, OTHER).unwrap();
    gate.open();
    background::wait_all(&mut app);
    crate::io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    assert_eq!(std::fs::read(&doc).unwrap(), OTHER, "nothing is written before the answer: {}", app.ui.status);
    answer_changed_file(&mut app, Some("proceed"));
    background::wait_all(&mut app);
    assert_ne!(std::fs::read(&doc).unwrap(), OTHER, "Replace writes the document: {}", app.ui.status);
    assert!(!app.session.active().unwrap().is_dirty(), "the document is saved");
}

/// A second package in the queue waits while the save of the first one asks whether to replace the picked file. Both are
/// then made with that file.
#[test]
fn a_queued_package_waits_for_the_replace_question_of_a_picked_file() {
    let dir = Folder::new("picked-replace-for-two");
    let gate = Gate::default();
    let mut app = saved(&dir);
    app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
    app.services.write_shared = Some(Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    std::fs::write(dir.path("second.vectorcraft"), OTHER).unwrap();
    std::fs::write(dir.path("card.vectorcraft"), OTHER).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    package_dialog(&mut app, &dir.path("a"));
    app.saves.hold_answers = true;
    assert!(press_ok(&mut app), "OK closes the dialog");
    hold_document(&mut app, &gate);
    package_dialog(&mut app, &dir.path("b"));
    assert_eq!(reply(&mut app).unwrap()["queued"], true);
    close_all(&app);
    crate::io::save::wait_for_checks(&mut app);
    gate.open();
    background::wait_all(&mut app);
    answer_changed_file(&mut app, Some("alternate"));
    picker.answer_saved(&dir.path("second"), None);
    crate::tests::picks::poll(&mut app, &ctx);
    background::wait_all(&mut app);
    assert_eq!(crate::tests::picks::replace_asked(&app).as_deref(), Some("second.vectorcraft"));
    assert_eq!(app.background.queued_labels().count(), 1, "the second package waits for the answer");
    crate::tests::picks::answer_replace(&mut app, true);
    crate::tests::picks::poll(&mut app, &ctx);
    background::wait_all(&mut app);
    for out in ["a", "b"] {
        assert!(dir.0.join(out).join("card Folder/second.vectorcraft").is_file(), "{out}: {}", app.ui.status);
    }
    assert_eq!(std::fs::read(dir.path("card.vectorcraft")).unwrap(), OTHER, "the changed file stays as it is");
}

/// Cancel Export drops the package. A queued save waits until the replace question is answered.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cancel_export_keeps_a_queued_save_behind_the_replace_question() {
    let dir = Folder::new("cancel-package-keep-save-order");
    let gate = Gate::default();
    let mut app = saved(&dir);
    app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
    app.services.write_shared = Some(Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let (second, out) = (dir.path("second.vectorcraft"), dir.path("out"));
    std::fs::write(&second, OTHER).unwrap();
    package_over_a_changed_file(&mut app, &dir, &out);
    answer_changed_file(&mut app, Some("alternate"));
    hold_document(&mut app, &gate);
    let (waits, kind) = (background::Waits::Document, background::Kind::Save);
    background::queue_once(&mut app, waits, kind, "Saving".into(), "file.save".into(), |_| Ok(Value::Null)).unwrap();
    gate.open();
    picker.answer_saved(&dir.path("second"), None);
    crate::tests::picks::poll(&mut app, &ctx);
    background::wait_all(&mut app);
    assert_eq!(crate::tests::picks::replace_asked(&app).as_deref(), Some("second.vectorcraft"));
    assert_eq!(app.background.queued_labels().count(), 1);

    assert_eq!(app.run("file.cancelExport", json!({})).unwrap()["cancelled"], 1);
    background::wait_all(&mut app);
    assert_eq!(app.background.queued_labels().count(), 1, "the save still waits for the answer");

    crate::tests::picks::answer_replace(&mut app, true);
    crate::tests::picks::poll(&mut app, &ctx);
    background::wait_all(&mut app);
    crate::io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    assert_eq!(app.background.queued_labels().count(), 0);
    assert_ne!(std::fs::read(&second).unwrap(), OTHER);
    assert!(!std::path::Path::new(&out).join("card Folder").exists());
}

/// A picked file whose write waits behind a job of the document is written before the package. When Cancel Save drops
/// that write, no package is made.
#[test]
fn a_package_follows_a_picked_files_queued_save() {
    for cancel in [false, true] {
        let dir = Folder::new(if cancel { "queued-cancel" } else { "queued-save" });
        let gate = Gate::default();
        let (mut app, files) = saved_with_worker(&dir, &gate);
        let picker = crate::tests::picks::scripted(&mut app);
        let (second, out) = (dir.path("second.vectorcraft"), dir.path("out"));
        package_over_a_changed_file(&mut app, &dir, &out);
        answer_changed_file(&mut app, Some("alternate"));
        hold_document(&mut app, &gate);
        picker.answer_saved(&second, None);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        assert_eq!(app.background.queued_labels().collect::<Vec<_>>(), ["Saving second.vectorcraft"], "the save waits for the job");
        if cancel {
            assert_eq!(app.run("file.cancelSave", json!({})).unwrap()["cancelled"], 1);
        }
        gate.open();
        background::wait_all(&mut app);
        let paths = written(&files);
        if cancel {
            assert!(paths.is_empty(), "{paths:?}");
        } else {
            assert_eq!(paths.first(), Some(&second), "{paths:?}");
            assert!(packaged_files(&files, &out).contains_key("second.vectorcraft"), "{paths:?}");
        }
    }
}

/// Cancel Export drops a package while its save still compares the file, asks whether to replace a picked file or waits
/// in the queue. The save goes on.
#[test]
fn cancel_export_drops_a_package_whose_save_still_asks() {
    for state in ["comparing", "replacing", "queued"] {
        let dir = Folder::new(&format!("canceled-{state}"));
        let mut app = saved(&dir);
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        let picker = crate::tests::picks::scripted(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let out = dir.path("out");
        let gate = Gate::default();
        let mut target = dir.path("card.vectorcraft");
        if state == "comparing" {
            let later = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(4_000_000_000);
            std::fs::File::options().write(true).open(&target).unwrap().set_modified(later).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
            package_dialog(&mut app, &out);
            app.saves.hold_answers = true;
            assert!(press_ok(&mut app), "OK closes the dialog");
            assert!(crate::menus::enabled(&app, "file.cancelExport"), "Cancel Export is available");
        } else {
            target = dir.path("second.vectorcraft");
            package_over_a_changed_file(&mut app, &dir, &out);
            answer_changed_file(&mut app, Some("alternate"));
            if state == "replacing" {
                std::fs::write(&target, OTHER).unwrap();
                picker.answer_saved(&dir.path("second"), None);
            } else {
                let held = gate.clone();
                app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
                    held.wait();
                    std::fs::write(p, b).map_err(|e| e.to_string())
                }));
                hold_document(&mut app, &gate);
                picker.answer_saved(&target, None);
            }
            crate::tests::picks::poll(&mut app, &ctx);
        }
        let before = std::fs::read(&target).ok();
        let queued: Vec<&str> = app.background.queued_labels().collect();
        assert_eq!(queued, if state == "queued" { vec!["Saving second.vectorcraft"] } else { vec![] }, "{state}");
        assert_eq!(crate::io::cancel_exports(&mut app)["cancelled"], 1, "{state}: the package counts");
        assert_eq!(app.ui.status, crate::io::EXPORT_CANCELLED, "{state}");
        match state {
            "comparing" => {
                assert!(!crate::menus::enabled(&app, "file.cancelExport"), "nothing left to cancel");
                crate::io::save::wait_for_checks(&mut app);
            }
            "replacing" => crate::tests::picks::answer_replace(&mut app, true),
            _ => gate.open(),
        }
        crate::tests::picks::poll(&mut app, &ctx);
        background::wait_all(&mut app);
        assert_ne!(std::fs::read(&target).ok(), before, "{state}: the save goes on");
        assert!(!std::path::Path::new(&out).join("card Folder").exists(), "{state}: no package");
    }
}

/// A copy of the document saved while the save before packaging asks about the changed file does not answer that
/// question: Replace still writes the document and then the package.
#[test]
fn a_copy_saved_meanwhile_leaves_the_changed_file_question() {
    let dir = Folder::new("copy-while-asked");
    let mut app = saved(&dir);
    let (doc, copy, out) = (dir.path("card.vectorcraft"), dir.path("copy.vectorcraft"), dir.path("out"));
    let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
    package_over_a_changed_file(&mut app, &dir, &out);
    app.run("file.saveCopy", json!({"path": copy, "format": "vectorcraft"})).unwrap();
    background::wait_all(&mut app);
    assert!(std::path::Path::new(&copy).is_file(), "{}", app.ui.status);
    assert_eq!(std::fs::read(&doc).unwrap(), OTHER, "the copy leaves the document's file");
    assert!(!packaged.exists(), "the package waits for the answer");
    answer_changed_file(&mut app, Some("proceed"));
    background::wait_all(&mut app);
    assert_ne!(std::fs::read(&doc).unwrap(), OTHER, "{}", app.ui.status);
    assert!(packaged.is_file(), "{}", app.ui.status);
}

/// An app whose document has unsaved changes and was saved as `card.eps` with a file for each artboard beside it,
/// which hold [`OTHER`] now: its next save asks before it replaces them. With `gate`, files are written in the
/// background once it opens.
fn saved_beside_others(dir: &Folder, gate: Option<&Gate>) -> VectorcraftApp {
    let write = |p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string());
    let mut app = windowed();
    app.services.write = Some(Box::new(write));
    app.services.write_new = Some(crate::testing::new_file_writer());
    app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
    app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    let options = json!({"useArtboards": true, "previewFormat": "none", "thumbnails": false});
    app.run("file.saveAs", json!({"path": dir.path("card.eps"), "options": options})).unwrap();
    // The app no longer knows that it wrote them, as after the document is opened again.
    app.saves.written_beside.clear();
    let beside = files_beside(dir);
    assert_eq!(beside.len(), 2, "{beside:?}");
    for file in beside {
        std::fs::write(file, OTHER).unwrap();
    }
    if let Some(gate) = gate {
        let held = gate.clone();
        app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
            held.wait();
            write(p, b)
        }));
    }
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app
}

/// The artboard files that a save of `card.eps` writes beside it.
fn files_beside(dir: &Folder) -> Vec<std::path::PathBuf> {
    let files = std::fs::read_dir(&dir.0).unwrap().map(|file| file.unwrap().path());
    files.filter(|file| file.file_name().is_some_and(|name| name.to_string_lossy().starts_with("card_"))).collect()
}

/// Whether [`files_beside`] still hold [`OTHER`].
fn beside_untouched(dir: &Folder) -> bool {
    files_beside(dir).iter().all(|file| std::fs::read(file).unwrap() == OTHER)
}

/// Lets the save go on until it asks whether to replace the files beside the document, or is written.
fn reach_files_question(app: &mut VectorcraftApp) {
    background::wait_all(app);
    crate::io::save::wait_for_checks(app);
    background::wait_all(app);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::draw_dialogs(app, &ctx);
}

/// The package follows a save that asks whether to replace files beside the document: OK writes the document and then
/// the package, Cancel writes neither, and after Cancel Export, OK writes the document alone.
#[test]
fn a_package_follows_the_question_about_files_beside_the_document() {
    for in_background in [false, true] {
        for end in ["replace", "cancel", "cancel export"] {
            let case = format!("{end}, in the background: {in_background}");
            let dir = Folder::new(&format!("beside-{in_background}-{}", end.replace(' ', "-")));
            let gate = Gate::default();
            gate.open();
            let mut app = saved_beside_others(&dir, in_background.then_some(&gate));
            let out = dir.path("out");
            let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
            package_dialog(&mut app, &out);
            assert!(press_ok(&mut app), "{case}: OK closes the dialog");
            reach_files_question(&mut app);
            assert!(confirm::open_replace_files(&app).is_some(), "{case}: {}", app.ui.status);
            assert!(!packaged.exists() && beside_untouched(&dir), "{case}: nothing is written before the answer");
            assert!(crate::menus::enabled(&app, "file.cancelExport"), "{case}: the package can be canceled");
            if end == "cancel export" {
                assert_eq!(crate::io::cancel_exports(&mut app)["cancelled"], 1, "{case}");
            }
            crate::tests::picks::answer_replace(&mut app, end != "cancel");
            reach_files_question(&mut app);
            assert_eq!(beside_untouched(&dir), end == "cancel", "{case}: {}", app.ui.status);
            assert_eq!(app.session.active().unwrap().is_dirty(), end == "cancel", "{case}: {}", app.ui.status);
            assert_eq!(packaged.is_file(), end == "replace", "{case}: {}", app.ui.status);
            assert!(!crate::io::save::followed(&app), "{case}: nothing waits for a save");
        }
    }
}

/// Two packages of a modified document wait behind a job of it. The save that the first one makes asks about files
/// beside the document: the second one waits for the answer too, without a question of its own.
#[test]
fn packages_queued_together_follow_one_question_about_files() {
    let dir = Folder::new("beside-queued");
    let gate = Gate::default();
    let mut app = saved_beside_others(&dir, Some(&gate));
    hold_document(&mut app, &gate);
    for out in ["a", "b"] {
        package_dialog(&mut app, &dir.path(out));
        assert!(press_ok(&mut app), "OK closes the dialog");
    }
    gate.open();
    reach_files_question(&mut app);
    assert!(confirm::open_replace_files(&app).is_some(), "{}", app.ui.status);
    crate::tests::picks::answer_replace(&mut app, true);
    reach_files_question(&mut app);
    assert!(confirm::open_replace_files(&app).is_none(), "asked once");
    for out in ["a", "b"] {
        assert!(dir.0.join(out).join("card Folder/card.vectorcraft").is_file(), "{out}: {}", app.ui.status);
    }
}

/// The save of a document that was opened with losses asks before it replaces the file it was opened from: OK writes the
/// document and then the package, and Cancel writes neither.
#[test]
fn a_package_follows_the_question_about_what_replacing_the_file_loses() {
    for proceed in [false, true] {
        let dir = Folder::new(if proceed { "losing-ok" } else { "losing-cancel" });
        let mut app = saved(&dir);
        let (doc, out) = (dir.path("card.vectorcraft"), dir.path("out"));
        let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
        let st = app.session.doc_mut().unwrap();
        st.imported_from = Some(doc.clone());
        st.import_losses = vec!["hidden type".into()];
        let before = std::fs::read(&doc).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        package_dialog(&mut app, &out);
        assert!(press_ok(&mut app), "OK closes the dialog");
        assert!(confirm::open_question(&app).is_some(), "the save asks first");
        assert!(crate::io::save::followed(&app), "the package waits for the answer");
        let id = question_id(&app).unwrap();
        if proceed {
            crate::tests::picks::answer_dialog(&mut app, id, &[], true)
        } else {
            crate::tests::picks::cancel_dialog(&mut app, id)
        }
        crate::io::save::wait_for_checks(&mut app);
        background::wait_all(&mut app);
        assert_eq!(std::fs::read(&doc).unwrap() != before, proceed, "OK {proceed}: {}", app.ui.status);
        assert_eq!(packaged.is_file(), proceed, "OK {proceed}: {}", app.ui.status);
        assert!(!crate::io::save::followed(&app), "OK {proceed}: nothing waits for a save");
    }
}

/// After a control request accepts what replacing the file loses, the save still compares the file, and asks before it
/// replaces what another app wrote there. Replace then writes the document and its package.
#[test]
fn a_request_that_accepts_the_losses_is_asked_about_a_changed_file() {
    let dir = Folder::new("losing-changed");
    let mut app = saved(&dir);
    let (doc, out) = (dir.path("card.vectorcraft"), dir.path("out"));
    let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(doc.clone());
    st.import_losses = vec!["hidden type".into()];
    std::fs::write(&doc, OTHER).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    package_dialog(&mut app, &out);
    let asked = crate::file_asks::as_automated(&mut app, true, reply).unwrap();
    assert_eq!(asked["pending"], confirm::KIND, "the save asks about the losses first");
    let losses = question_id(&app).unwrap();
    crate::tests::picks::answer_dialog(&mut app, losses, &[], true);
    crate::io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    assert_eq!(std::fs::read(&doc).unwrap(), OTHER, "nothing is written before the second answer: {}", app.ui.status);
    assert!(!packaged.exists(), "no package before the second answer");
    answer_changed_file(&mut app, Some("proceed"));
    background::wait_all(&mut app);
    assert_ne!(std::fs::read(&doc).unwrap(), OTHER, "Replace writes the document: {}", app.ui.status);
    assert!(packaged.is_file(), "{}", app.ui.status);
}

/// A package's save checks its own file again after the files beside it are approved.
#[test]
fn a_request_that_approves_files_beside_the_document_is_asked_about_a_changed_file() {
    use craft::ui::dialog::{PromptKind, StandardPrompt};

    let dir = Folder::new("beside-changed");
    let mut app = saved_beside_others(&dir, None);
    let (doc, out) = (dir.path("card.eps"), dir.path("out"));
    let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
    package_dialog(&mut app, &out);
    app.saves.hold_answers = true;
    let asked = crate::file_asks::as_automated(&mut app, true, reply).unwrap();
    assert_eq!(asked["pending"], "checkingFile");
    close_all(&app);
    reach_files_question(&mut app);
    assert!(confirm::open_replace_files(&app).is_some(), "{}", app.ui.status);

    std::fs::write(&doc, OTHER).unwrap();
    crate::tests::picks::answer_replace(&mut app, true);
    reach_files_question(&mut app);
    let id = question_id(&app).expect("the save asks about the changed file");
    assert!(app.dialogs().unwrap().with(|host| {
        matches!(host.get_by_id::<StandardPrompt>(id).map(StandardPrompt::kind), Some(PromptKind::ChangedOnDisk { name, .. }) if name == "card.eps")
    }));
    assert_eq!(std::fs::read(&doc).unwrap(), OTHER);
    assert!(beside_untouched(&dir) && !packaged.exists(), "nothing is written before the second answer");

    answer_changed_file(&mut app, Some("proceed"));
    reach_files_question(&mut app);
    assert_ne!(std::fs::read(&doc).unwrap(), OTHER, "{}", app.ui.status);
    assert!(!beside_untouched(&dir) && packaged.is_file(), "{}", app.ui.status);
    assert!(confirm::open_replace_files(&app).is_none(), "the side files were already approved");
}

/// A document closes once its save is written after OK in the question about what replacing its file loses. Cancel keeps
/// the document open.
#[test]
fn a_close_follows_the_question_about_what_replacing_the_file_loses() {
    use craft::quit::CloseAnswer;
    use craft::ui::dialog::HostedUnsavedChangesDialog;
    for proceed in [false, true] {
        let dir = Folder::new(if proceed { "close-losing-ok" } else { "close-losing-cancel" });
        let mut app = saved(&dir);
        let doc = dir.path("card.vectorcraft");
        let st = app.session.doc_mut().unwrap();
        st.imported_from = Some(doc.clone());
        st.import_losses = vec!["hidden type".into()];
        let before = std::fs::read(&doc).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("file.close", json!({})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|host| {
            host.get_mut::<HostedUnsavedChangesDialog>().expect("the close asks").set_answer(CloseAnswer::Save);
            host.confirm::<HostedUnsavedChangesDialog>(&ctx);
        });
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(confirm::open_question(&app).is_some(), "the save asks first: {}", app.ui.status);
        let id = question_id(&app).unwrap();
        if proceed {
            crate::tests::picks::answer_dialog(&mut app, id, &[], true)
        } else {
            crate::tests::picks::cancel_dialog(&mut app, id)
        }
        crate::io::save::wait_for_checks(&mut app);
        background::wait_all(&mut app);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(std::fs::read(&doc).unwrap() != before, proceed, "OK {proceed}: {}", app.ui.status);
        assert_eq!(app.session.documents().is_empty(), proceed, "OK {proceed}: {}", app.ui.status);
    }
}

/// Package follows an earlier Save As over the document's own file, which another app changed. After Replace, that save
/// asks for the format's options: their OK writes the document and then the package, and Cancel writes neither.
#[test]
fn a_package_follows_the_options_dialog_of_its_save() {
    for format in ["vectorcraft", "svg", "pdf"] {
        for proceed in [false, true] {
            let case = format!("{format}, OK {proceed}");
            let dir = Folder::new(&format!("options-{format}-{proceed}"));
            let mut app = saved(&dir);
            let picker = crate::tests::picks::scripted(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            let (doc, out) = (dir.path(&format!("card.{format}")), dir.path("out"));
            let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
            app.run("file.saveAs", json!({"path": doc, "options": {}})).unwrap();
            std::fs::write(&doc, OTHER).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
            app.run("file.saveAs", json!({})).unwrap();
            picker.answer_saved(&doc, None);
            crate::tests::picks::poll(&mut app, &ctx);
            crate::io::save::wait_for_checks(&mut app);
            package_dialog(&mut app, &out);
            assert!(press_ok(&mut app), "{case}: OK closes the dialog: {}", app.ui.status);
            answer_changed_file(&mut app, Some("proceed"));
            let options = question_id(&app).unwrap_or_else(|| panic!("{case}: the options dialog is open: {}", app.ui.status));
            background::wait_all(&mut app);
            assert_eq!(std::fs::read(&doc).unwrap(), OTHER, "{case}: nothing is written before the options");
            assert!(!packaged.exists() && crate::io::save::followed(&app), "{case}: the package waits for the options");
            if proceed {
                crate::tests::picks::answer_dialog(&mut app, options, &[], true);
            } else {
                crate::tests::picks::cancel_dialog(&mut app, options);
            }
            background::wait_all(&mut app);
            assert_eq!(std::fs::read(&doc).unwrap() != OTHER, proceed, "{case}: {}", app.ui.status);
            assert_eq!(packaged.is_file(), proceed, "{case}: {}", app.ui.status);
            assert!(!crate::io::save::followed(&app), "{case}: nothing waits for a save");
        }
    }
}

/// A copy of the document saved while the save before packaging still compares its file does not end that save: the
/// document and its package are written. When Cancel Export dropped the package first, the document alone is written.
#[test]
fn a_copy_saved_meanwhile_keeps_the_waiting_package() {
    for cancel in [false, true] {
        let dir = Folder::new(if cancel { "copied-canceled" } else { "copied-meanwhile" });
        let mut app = saved(&dir);
        let (doc, copy, out) = (dir.path("card.vectorcraft"), dir.path("copy.vectorcraft"), dir.path("out"));
        let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
        let later = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(4_000_000_000);
        std::fs::File::options().write(true).open(&doc).unwrap().set_modified(later).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        package_dialog(&mut app, &out);
        app.saves.hold_answers = true;
        assert!(press_ok(&mut app), "OK closes the dialog");
        if cancel {
            assert_eq!(crate::io::cancel_exports(&mut app)["cancelled"], 1, "the package waits for the save");
        }
        app.run("file.saveCopy", json!({"path": copy})).unwrap();
        background::wait_all(&mut app);
        assert!(std::path::Path::new(&copy).is_file(), "Cancel Export {cancel}: the copy is written: {}", app.ui.status);
        assert!(!packaged.exists(), "Cancel Export {cancel}: nothing is packaged before the comparison answers");
        crate::io::save::wait_for_checks(&mut app);
        background::wait_all(&mut app);
        assert!(!app.session.active().unwrap().is_dirty(), "Cancel Export {cancel}: the document is saved");
        assert_eq!(packaged.is_file(), !cancel, "Cancel Export {cancel}: {}", app.ui.status);
    }
}

/// A Save As to a given path that finishes while the save before packaging compares the changed file or asks about it
/// saves the document in its place: the package is made with the new file, the changed file stays as it is, and the
/// question closes, so the next save starts.
#[test]
fn a_save_as_to_a_path_saves_for_the_waiting_package() {
    for asking in [false, true] {
        let dir = Folder::new(if asking { "saved-as-asking" } else { "saved-as-comparing" });
        let mut app = saved(&dir);
        let (doc, second, out) = (dir.path("card.vectorcraft"), dir.path("second.vectorcraft"), dir.path("out"));
        let question = if asking {
            package_over_a_changed_file(&mut app, &dir, &out);
            question_id(&app)
        } else {
            std::fs::write(&doc, OTHER).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
            package_dialog(&mut app, &out);
            app.saves.hold_answers = true;
            assert!(press_ok(&mut app), "OK closes the dialog");
            None
        };
        app.run("file.saveAs", json!({"path": second})).unwrap();
        background::wait_all(&mut app);
        assert_eq!(std::fs::read(&doc).unwrap(), OTHER, "asking {asking}: the changed file stays as it is");
        let packaged = std::path::Path::new(&out).join("card Folder/second.vectorcraft");
        assert!(packaged.is_file(), "asking {asking}: {}", app.ui.status);
        if let Some(id) = question {
            assert!(app.dialogs().unwrap().with(|host| host.open_serial(id)).is_none(), "the question closes");
        }
        close_all(&app);
        app.run("shape.rectangle", json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("file.save", json!({})).unwrap();
        crate::io::save::wait_for_checks(&mut app);
        background::wait_all(&mut app);
        assert!(!app.session.active().unwrap().is_dirty(), "asking {asking}: the next save is written: {}", app.ui.status);
    }
}

/// Cancel on the question about the changed file, by its button or by closing it, ends the package also when a Save As
/// to a given path is written before the app takes that answer.
#[test]
fn a_canceled_question_makes_no_package_after_a_save_as() {
    for button in [false, true] {
        let dir = Folder::new(if button { "canceled-by-button" } else { "canceled-by-closing" });
        let mut app = saved(&dir);
        let (second, out) = (dir.path("second.vectorcraft"), dir.path("out"));
        package_over_a_changed_file(&mut app, &dir, &out);
        let id = question_id(&app).expect("the changed-on-disk question is open");
        // The dialog host files the answer. Without a pump, the save has not taken it when the Save As runs.
        let (ctx, uid) = (app.ui_ctx.clone().unwrap(), app.session.active().unwrap().uid);
        let answered = app.dialogs().unwrap().with(|host| {
            if button {
                host.set_json_field(&ctx, id, "choice", json!("cancel")).unwrap();
                host.confirm_by_id(&ctx, id)
            } else {
                host.cancel_by_id(&ctx, id)
            }
        });
        assert!(answered && app.dialogs().unwrap().with(|host| host.open_serial(id)).is_none(), "button {button}: the question closes");
        assert!(crate::io::save::asks(&app, uid) && crate::io::save::followed(&app), "button {button}: the save has not taken the answer");
        app.run("file.saveAs", json!({"path": second})).unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        background::wait_all(&mut app);
        assert!(std::path::Path::new(&second).is_file(), "button {button}: the Save As is written: {}", app.ui.status);
        assert!(!crate::io::save::followed(&app), "button {button}: no package waits");
        assert!(!std::path::Path::new(&out).join("card Folder").exists(), "button {button}: no package: {}", app.ui.status);
    }
}

/// A Save As to a given path that fails leaves the question about the changed file open, and the comparison before that
/// question (`comparing`) pending: Replace still writes the document and the package.
#[test]
fn a_failed_save_as_leaves_the_changed_file_question_open() {
    for comparing in [false, true] {
        let dir = Folder::new(if comparing { "failed-save-as-comparing" } else { "failed-save-as" });
        let mut app = saved(&dir);
        let uid = app.session.active().unwrap().uid;
        let (doc, second, out) = (dir.path("card.vectorcraft"), dir.path("missing/second.vectorcraft"), dir.path("out"));
        if comparing {
            std::fs::write(&doc, OTHER).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
            package_dialog(&mut app, &out);
            app.saves.hold_answers = true;
            assert!(press_ok(&mut app), "OK closes the dialog");
        } else {
            package_over_a_changed_file(&mut app, &dir, &out);
        }
        let asked = question_id(&app);
        let refused = app.run("file.saveAs", json!({"path": second}));
        background::wait_all(&mut app);
        assert!(!std::path::Path::new(&second).exists(), "the folder is missing: {refused:?}");
        assert_eq!(crate::io::save::checking(&app, uid), comparing, "the comparison stays: {}", app.ui.status);
        crate::io::save::wait_for_checks(&mut app);
        assert!(crate::io::save::asks(&app, uid), "comparing {comparing}: the save asks: {}", app.ui.status);
        let id = asked.or_else(|| question_id(&app)).expect("the changed-on-disk question is open");
        assert!(app.dialogs().unwrap().with(|host| host.open_serial(id)).is_some(), "comparing {comparing}: the question is open");
        crate::tests::picks::answer_dialog(&mut app, id, &[("choice", json!("proceed"))], true);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        background::wait_all(&mut app);
        assert_ne!(std::fs::read(&doc).unwrap(), OTHER, "comparing {comparing}: Replace writes the document");
        let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft").is_file();
        assert!(packaged, "comparing {comparing}: {}", app.ui.status);
    }
}

/// A Save As to a given path that fails while the write of the package's save waits for it in the queue leaves that write
/// there, and the package follows it.
#[test]
fn a_failed_save_as_leaves_the_queued_save_of_a_package() {
    let dir = Folder::new("failed-save-as-queued");
    let gate = Gate::default();
    let mut app = saved(&dir);
    let held = gate.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        held.wait();
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    let (second, out) = (dir.path("missing/second.vectorcraft"), dir.path("out"));
    package_over_a_changed_file(&mut app, &dir, &out);
    assert_eq!(app.run("file.saveAs", json!({"path": second})).unwrap()["background"], true);
    answer_changed_file(&mut app, Some("proceed"));
    assert_eq!(app.background.queued_labels().collect::<Vec<_>>(), ["Saving card.vectorcraft"]);
    gate.open();
    background::wait_all(&mut app);
    assert!(!std::path::Path::new(&second).exists(), "the folder is missing");
    assert_ne!(std::fs::read(dir.path("card.vectorcraft")).unwrap(), OTHER, "Replace writes the document");
    assert!(std::path::Path::new(&out).join("card Folder/card.vectorcraft").is_file(), "{}", app.ui.status);
}

/// An earlier Save As to a given path leaves the package that waits for a picked file, whose write is in the queue: when
/// that Save As is written, when it fails, and when it can't start after it waited in the queue itself.
#[test]
fn an_earlier_save_as_leaves_the_package_of_a_picked_file() {
    for end in ["written", "failed", "not-started"] {
        let dir = Folder::new(&format!("picked-behind-{end}"));
        let gate = Gate::default();
        let mut app = saved(&dir);
        let picker = crate::tests::picks::scripted(&mut app);
        let held = gate.clone();
        app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
            held.wait();
            std::fs::write(p, b).map_err(|e| e.to_string())
        }));
        let (third, out) = (dir.path("third.vectorcraft"), dir.path("out"));
        package_over_a_changed_file(&mut app, &dir, &out);
        let second = dir.path(if end == "failed" { "missing/second.vectorcraft" } else { "second.vectorcraft" });
        if end == "not-started" {
            hold_document(&mut app, &gate);
            // The options are checked when the save starts.
            let reply = app.run("file.saveAs", json!({"path": second, "options": {"compress": "wrong"}})).unwrap();
            assert_eq!(reply["queued"], true, "{reply}");
        } else {
            assert_eq!(app.run("file.saveAs", json!({"path": second})).unwrap()["background"], true);
        }
        answer_changed_file(&mut app, Some("alternate"));
        picker.answer_saved(&third, None);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        assert_eq!(app.background.queued_labels().last(), Some("Saving third.vectorcraft"), "{end}: the picked file's save waits");
        gate.open();
        background::wait_all(&mut app);
        assert_eq!(std::path::Path::new(&second).exists(), end == "written", "{end}: the earlier Save As");
        assert!(std::path::Path::new(&third).is_file(), "{end}: {}", app.ui.status);
        let packaged = std::path::Path::new(&out).join("card Folder/third.vectorcraft").is_file();
        assert!(packaged, "{end}: {}", app.ui.status);
    }
}

/// The question about a changed file goes with its window's graphics context: the save ends without writing, no package
/// waits for it, and the next save asks again.
#[test]
fn a_changed_file_question_lost_with_its_window_ends_the_save() {
    let dir = Folder::new("lost-question");
    let mut app = saved(&dir);
    let (doc, out) = (dir.path("card.vectorcraft"), dir.path("out"));
    package_over_a_changed_file(&mut app, &dir, &out);
    // A window with a new graphics context has a new dialog host.
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    crate::tests::picks::poll(&mut app, &ctx);
    assert!(!crate::io::save::followed(&app), "no package waits");
    assert_eq!(std::fs::read(&doc).unwrap(), OTHER, "nothing is written");
    app.run("file.save", json!({})).unwrap();
    crate::io::save::wait_for_checks(&mut app);
    assert!(question_id(&app).is_some(), "the next save asks: {}", app.ui.status);
    answer_changed_file(&mut app, Some("proceed"));
    background::wait_all(&mut app);
    assert_ne!(std::fs::read(&doc).unwrap(), OTHER, "Replace writes the document");
    assert!(!std::path::Path::new(&out).join("card Folder").exists(), "no package");
}

/// OK with a name that can't name a folder is refused before the document changes: it is not saved and its SVG Source
/// draft stays unapplied, also while the package would wait behind a job of the document (`waits`).
#[test]
fn a_package_refuses_a_bad_name_before_the_draft_is_applied() {
    for waits in [false, true] {
        let dir = Folder::new(if waits { "bad-name-queued" } else { "bad-name" });
        let gate = Gate::default();
        let (mut app, files) = saved_with_worker(&dir, &gate);
        app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
        crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
        let doc = dir.path("card.vectorcraft");
        let before = std::fs::read(&doc).unwrap();
        let state = |app: &VectorcraftApp| app.session.active().map(|st| (st.uid, st.revision)).unwrap();
        if waits {
            hold_document(&mut app, &gate);
        }
        let asked = state(&app);
        package_dialog(&mut app, &dir.path("out"));
        for name in ["", "..", "a/b"] {
            set(&app, "name", json!(name)).unwrap();
            let refused = reply(&mut app).unwrap_err();
            assert!(refused.contains(&format!("`{name}` can't name a folder")), "{refused}");
            assert_eq!(app.ui.status, refused);
            assert_eq!(state(&app), asked, "`{name}`: the document is as it was");
            assert!(app.ui.svg_source_editor.pending_for(asked.0), "`{name}`: the draft is not applied");
        }
        gate.open();
        background::wait_all(&mut app);
        assert!(written(&files).is_empty(), "waits {waits}: {:?}", written(&files));
        assert_eq!(std::fs::read(&doc).unwrap(), before, "the document is not saved");
    }
}

/// A name the document portal did not grant opens the save panel again, and the package follows the second answer. A
/// second package in the queue (`two`) waits for that answer too.
#[test]
fn a_package_follows_a_save_panel_that_opens_again() {
    for two in [false, true] {
        let dir = Folder::new(if two { "portal-for-two" } else { "portal" });
        let (gate, hold) = (Gate::default(), Gate::default());
        gate.open();
        let (mut app, files) = saved_with_worker(&dir, &gate);
        let picker = crate::tests::picks::scripted(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let (out, later) = (dir.path("out"), dir.path("later"));
        std::fs::write(dir.path("card.vectorcraft"), OTHER).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        package_dialog(&mut app, &out);
        app.saves.hold_answers = two;
        assert!(press_ok(&mut app), "OK closes the dialog");
        if two {
            hold_document(&mut app, &hold);
            package_dialog(&mut app, &later);
            assert_eq!(reply(&mut app).unwrap()["queued"], true);
            close_all(&app);
        }
        crate::io::save::wait_for_checks(&mut app);
        hold.open();
        background::wait_all(&mut app);
        answer_changed_file(&mut app, Some("alternate"));
        let granted = "/run/user/1000/doc/a1b2c3d4/second.vectorcraft";
        for (answer, panels) in [("/run/user/1000/doc/a1b2c3d4/second", 2), (granted, 2)] {
            picker.answer_saved(answer, None);
            crate::tests::picks::poll(&mut app, &ctx);
            background::wait_all(&mut app);
            assert_eq!(picker.requests().len(), panels, "{answer}, {two}");
            assert_eq!(written(&files).is_empty(), answer != granted, "{answer}, {two}: {}", app.ui.status);
        }
        assert_eq!(written(&files)[0], granted);
        assert!(packaged_files(&files, &out).contains_key("second.vectorcraft"), "{two}: {:?}", written(&files));
        assert_eq!(packaged_files(&files, &later).contains_key("second.vectorcraft"), two, "{two}: {:?}", written(&files));
    }
}

/// Package is refused while the document's save panel is open: its save would give up the panel. The file picked there
/// is then written.
#[test]
fn a_package_leaves_an_open_save_panel_alone() {
    let dir = Folder::new("open-panel");
    let mut app = saved(&dir);
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let (doc, second, out) = (dir.path("card.vectorcraft"), dir.path("second.vectorcraft"), dir.path("out"));
    let before = std::fs::read(&doc).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    package_dialog(&mut app, &out);
    app.run("file.saveAs", json!({})).unwrap();
    assert_eq!(reply(&mut app).unwrap_err(), crate::file_asks::busy());
    close_all(&app);
    picker.answer_saved(&second, None);
    crate::tests::picks::poll(&mut app, &ctx);
    // Save As asks for the format's options once the file is picked.
    let options = question_id(&app).unwrap_or_else(|| panic!("the options dialog is open: {}", app.ui.status));
    crate::tests::picks::answer_dialog(&mut app, options, &[], true);
    background::wait_all(&mut app);
    assert!(std::path::Path::new(&second).is_file(), "Save As goes on: {}", app.ui.status);
    assert_eq!(std::fs::read(&doc).unwrap(), before, "the package saved nothing");
    assert!(!std::path::Path::new(&out).join("card Folder").exists());
}

/// While a job of the document runs, which a package waits for, an open save panel refuses the package at once, before the SVG Source
/// draft is applied: nothing is queued.
#[test]
fn an_open_save_panel_refuses_a_package_before_the_draft_is_applied() {
    let dir = Folder::new("open-panel-queued");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
    package_dialog(&mut app, &dir.path("out"));
    app.run("file.saveAs", json!({})).unwrap();
    hold_document(&mut app, &gate);
    crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
    let state = |app: &VectorcraftApp| app.session.active().map(|st| (st.uid, st.revision)).unwrap();
    let asked = state(&app);
    assert_eq!(reply(&mut app).unwrap_err(), crate::file_asks::busy());
    assert_eq!(state(&app), asked, "the document is as it was");
    assert!(app.ui.svg_source_editor.pending_for(asked.0), "the draft is not applied");
    assert!(!app.background.queued_for(asked.0), "nothing is queued");
    close_all(&app);
    picker.cancel();
    crate::tests::picks::poll(&mut app, &ctx);
    gate.open();
    background::wait_all(&mut app);
    assert!(written(&files).is_empty(), "{:?}", written(&files));
}

/// While a package waits for the document's save, a second one is refused before the SVG Source draft is applied. The
/// first one is written.
#[test]
fn a_second_package_is_refused_before_the_draft_is_applied() {
    let dir = Folder::new("second-draft");
    let mut app = saved(&dir);
    let out = dir.path("out");
    let later = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(4_000_000_000);
    std::fs::File::options().write(true).open(dir.path("card.vectorcraft")).unwrap().set_modified(later).unwrap();
    app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
    package_dialog(&mut app, &out);
    app.saves.hold_answers = true;
    assert!(press_ok(&mut app), "OK closes the dialog");
    crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
    let state = |app: &VectorcraftApp| app.session.active().map(|st| (st.uid, st.revision)).unwrap();
    let asked = state(&app);
    package_dialog(&mut app, &out);
    assert_eq!(reply(&mut app).unwrap_err(), craft::dialogs::save::SAVE_IN_PROGRESS.english);
    assert_eq!(state(&app), asked, "the document is as it was");
    assert!(app.ui.svg_source_editor.pending_for(asked.0), "the draft is not applied");
    close_all(&app);
    crate::io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    assert!(std::path::Path::new(&out).join("card Folder/card.vectorcraft").is_file(), "{}", app.ui.status);
}

/// While the picked file is written from the queue, a Save a Copy panel that opens and is canceled does not end the
/// save that the package follows.
#[test]
fn canceling_a_copys_panel_keeps_the_package_of_a_running_save() {
    let dir = Folder::new("canceled-copy");
    let mut app = saved(&dir);
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let (second, out) = (dir.path("second.vectorcraft"), dir.path("out"));
    let (earlier, saves) = (Gate::default(), Gate::default());
    let (saving, saved_as) = (saves.clone(), second.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        if p == saved_as {
            saving.wait();
        }
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    package_over_a_changed_file(&mut app, &dir, &out);
    answer_changed_file(&mut app, Some("alternate"));
    hold_document(&mut app, &earlier);
    picker.answer_saved(&second, None);
    crate::tests::picks::poll(&mut app, &ctx);
    earlier.open();
    background::wait_until(&mut app, |_| false);
    background::poll(&mut app);
    assert_eq!(app.background.jobs.len(), 1, "the save is being written");
    app.run("file.saveCopy", json!({})).unwrap();
    assert_eq!(picker.requests().len(), 2, "the copy's panel is open");
    picker.cancel();
    crate::tests::picks::poll(&mut app, &ctx);
    saves.open();
    background::wait_all(&mut app);
    assert!(std::path::Path::new(&out).join("card Folder/second.vectorcraft").is_file(), "{}", app.ui.status);
}

/// Two packages of a modified document that wait behind a job of it are both written, when the save that the first one
/// makes compares the file.
#[test]
fn packages_queued_together_follow_one_comparing_save() {
    let dir = Folder::new("two-packages");
    let gate = Gate::default();
    let mut app = saved(&dir);
    let held = gate.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        held.wait();
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    let later = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(4_000_000_000);
    std::fs::File::options().write(true).open(dir.path("card.vectorcraft")).unwrap().set_modified(later).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    hold_document(&mut app, &gate);
    for out in ["a", "b"] {
        package_dialog(&mut app, &dir.path(out));
        assert!(press_ok(&mut app), "OK closes the dialog");
    }
    assert_eq!(app.background.queued_labels().count(), 2, "both packages wait");
    app.saves.hold_answers = true;
    gate.open();
    background::wait_all(&mut app);
    crate::io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    for out in ["a", "b"] {
        assert!(dir.0.join(out).join("card Folder/card.vectorcraft").is_file(), "{out}: {}", app.ui.status);
    }
}

/// Packages asked for behind a job of the document, while the save of the first one still compares the file, are not lost:
/// the write of that save goes before them in the queue, and then the packages are written in the order they were asked for, each with
/// the edits made before its OK.
#[test]
fn a_package_queued_during_the_comparison_follows_that_save() {
    let dir = Folder::new("queued-comparing");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let later = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(4_000_000_000);
    std::fs::File::options().write(true).open(dir.path("card.vectorcraft")).unwrap().set_modified(later).unwrap();
    let rect = json!({"x": 0, "y": 0, "width": 10, "height": 10});
    app.run("shape.rectangle", rect.clone()).unwrap();
    package_dialog(&mut app, &dir.path("a"));
    app.saves.hold_answers = true;
    assert!(press_ok(&mut app), "OK closes the dialog");
    hold_document(&mut app, &gate);
    for out in ["b", "c"] {
        app.run("shape.rectangle", rect.clone()).unwrap();
        package_dialog(&mut app, &dir.path(out));
        // OK without a pump, which would take the comparison's answer first.
        assert_eq!(reply(&mut app).unwrap()["queued"], true);
        close_all(&app);
    }
    let uid = app.session.active().unwrap().uid;
    assert!(crate::io::save::checking(&app, uid), "the first package's save still compares the file");
    crate::io::save::wait_for_checks(&mut app);
    let queued: Vec<String> = app.background.queued_labels().map(str::to_string).collect();
    assert_eq!(queued.len(), 3, "{queued:?}");
    assert_eq!(queued[0], "Saving card.vectorcraft", "the first package's save goes first");
    gate.open();
    background::wait_all(&mut app);
    crate::io::save::wait_for_checks(&mut app);
    background::wait_all(&mut app);
    let nodes = |out: &str| {
        let package = packaged_files(&files, &dir.path(out));
        let file = package.get("card.vectorcraft").unwrap_or_else(|| panic!("no package in {out}: {}", app.ui.status));
        vectorcraft_format::load(file).unwrap().node_count()
    };
    assert_eq!([nodes("b"), nodes("c")], [nodes("a") + 1, nodes("a") + 2], "{}", app.ui.status);
    let first_written = |out: &str| written(&files).iter().position(|path| std::path::Path::new(path).starts_with(dir.0.join(out)));
    let order = ["a", "b", "c"].map(first_written);
    assert!(order.is_sorted(), "the packages are written in order: {:?}", written(&files));
}

/// Package follows an earlier File › Save that still compares the file. When the write finds a location that refuses
/// writes and the save goes on with a save panel, the package follows the file picked there. It is not made once Cancel
/// Export dropped it, or once the panel is canceled, also when the document is saved later. A second package that waits in
/// the queue meanwhile is made after it.
#[test]
fn a_package_follows_the_save_panel_of_a_refused_location() {
    for (queued, end) in [(false, "pick"), (false, "cancel export"), (true, "pick"), (true, "pick for two"), (true, "cancel panel")] {
        check_refused_location(queued, end);
    }
}

/// With `queued`, the refused write waits in the queue behind a job of the document.
fn check_refused_location(queued: bool, end: &str) {
    let dir = Folder::new(&format!("refused-{queued}-{}", end.replace(' ', "-")));
    let mut app = saved(&dir);
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let (doc, out) = (dir.path("card.vectorcraft"), dir.path("out"));
    let packaged = std::path::Path::new(&out).join("card Folder/second.vectorcraft");
    let write = |p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string());
    let (gate, refuses) = (Gate::default(), Arc::new(std::sync::atomic::AtomicBool::new(true)));
    let (held, refusing) = (gate.clone(), refuses.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        held.wait();
        write(p, b)
    }));
    let refused = doc.clone();
    app.services.save_write = Some(Arc::new(move |p: &str, b: &[u8]| {
        if p == refused && refusing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(vectorcraft_engine::EngineError::ReadOnlyLocation(format!("{p}: refused")));
        }
        write(p, b).map_err(vectorcraft_engine::EngineError::Other)
    }));
    let later = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(4_000_000_000);
    std::fs::File::options().write(true).open(&doc).unwrap().set_modified(later).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.prefs.background_save = true;
    app.saves.hold_answers = true;
    app.run("file.save", json!({})).unwrap();
    package_dialog(&mut app, &out);
    // OK without a pump, which would take the comparison's answer first when it has come.
    assert_eq!(reply(&mut app).unwrap()["pending"], "checkingFile", "the package follows the save that compares the file");
    close_all(&app);
    if queued {
        hold_document(&mut app, &gate);
    }
    if end == "pick for two" {
        package_dialog(&mut app, &dir.path("later"));
        assert_eq!(reply(&mut app).unwrap()["queued"], true);
        close_all(&app);
    }
    crate::io::save::wait_for_checks(&mut app);
    if end == "cancel export" {
        assert_eq!(crate::io::cancel_exports(&mut app)["cancelled"], 1, "the package waits for the save");
    }
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(picker.requests().len(), 1, "{queued}, {end}: the refused save opens its panel: {}", app.ui.status);
    assert!(!packaged.exists(), "no package before the pick");
    if end == "cancel panel" {
        picker.cancel();
        crate::tests::picks::poll(&mut app, &ctx);
        assert!(!crate::io::save::followed(&app), "nothing waits for a save");
        refuses.store(false, std::sync::atomic::Ordering::SeqCst);
        app.run("file.save", json!({})).unwrap();
        crate::io::save::wait_for_checks(&mut app);
    } else {
        picker.answer_saved(&dir.path("second.vectorcraft"), None);
        crate::tests::picks::poll(&mut app, &ctx);
    }
    background::wait_all(&mut app);
    assert!(!app.session.active().unwrap().is_dirty(), "{queued}, {end}: the document is saved: {}", app.ui.status);
    let picks = end.starts_with("pick");
    assert_eq!(packaged.is_file(), picks, "{queued}, {end}: {}", app.ui.status);
    assert_eq!(std::path::Path::new(&out).join("card Folder").exists(), picks, "{queued}, {end}");
    let second = dir.0.join("later/card Folder/second.vectorcraft");
    assert_eq!(second.is_file(), end == "pick for two", "{queued}, {end}: {}", app.ui.status);
}

/// The save applies an SVG Source draft that is not applied yet: the package that waited for the changed-on-disk
/// question holds it as the document does.
#[test]
fn a_package_after_the_changed_file_question_holds_the_svg_source_draft() {
    let dir = Folder::new("changed-draft");
    let mut app = windowed();
    app.services.write_new = Some(crate::testing::new_file_writer());
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("path.create", json!({"d": "M10 10 L50 10"})).unwrap();
    app.run("document.save", json!({"path": dir.path("card.vectorcraft")})).unwrap();
    std::fs::write(dir.path("card.vectorcraft"), OTHER).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    crate::panels::svg_source::stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));
    let out = dir.path("out");
    package_dialog(&mut app, &out);
    assert!(press_ok(&mut app), "OK closes the dialog");
    crate::io::save::wait_for_checks(&mut app);
    answer_changed_file(&mut app, Some("proceed"));
    background::wait_all(&mut app);
    for file in [dir.path("card.vectorcraft"), dir.path("out/card Folder/card.vectorcraft")] {
        let bytes = std::fs::read(&file).unwrap_or_else(|e| panic!("{file}: {e}, {}", app.ui.status));
        app.session.add_document(vectorcraft_format::load(&bytes).unwrap(), None);
        let source = app.run("document.svgSource", json!({})).unwrap();
        assert!(source["source"].as_str().unwrap().contains("L70 10"), "{file}: {source}");
    }
}

/// The save of a mail attachment's temporary copy asks where to save it, and the package follows the pick.
#[test]
fn a_package_of_a_mail_attachments_copy_follows_the_pick() {
    let dir = Folder::new("mail");
    let mut app = saved(&dir);
    let picker = crate::tests::picks::scripted(&mut app);
    let cache = dir.0.join("INetCache/Content.Outlook/X1Y2");
    std::fs::create_dir_all(&cache).unwrap();
    let copy = cache.join("card.vectorcraft").to_string_lossy().into_owned();
    app.run("document.save", json!({"path": copy})).unwrap();
    let received = std::fs::read(&copy).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    let out = dir.path("out");
    let packaged = std::path::Path::new(&out).join("card Folder/kept.vectorcraft");
    package_dialog(&mut app, &out);
    assert!(press_ok(&mut app), "OK closes the dialog");
    background::wait_all(&mut app);
    assert!(!packaged.exists(), "no package while the panel is open");
    picker.answer_saved(&dir.path("kept.vectorcraft"), None);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::poll(&mut app, &ctx);
    background::wait_all(&mut app);
    assert_eq!(std::fs::read(&copy).unwrap(), received, "the attachment's copy stays");
    assert!(packaged.is_file(), "{}", app.ui.status);
}

/// While an action records, a package that waited for the changed-on-disk question is recorded after its save.
#[test]
fn a_package_after_the_changed_file_question_is_recorded() {
    let dir = Folder::new("changed-recorded");
    let mut app = saved(&dir);
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": false}})).unwrap();
    let start = app.session.journal.len();
    app.ui.recording = Some((0, "Take".into(), start));
    package_over_a_changed_file(&mut app, &dir, &dir.path("out"));
    answer_changed_file(&mut app, Some("proceed"));
    background::wait_all(&mut app);
    let steps: Vec<String> = app.session.journal.since(start).iter().map(|(id, _)| id.to_string()).collect();
    assert_eq!(steps, ["shape.rectangle", "document.save", "file.package"], "{}", app.ui.status);
}

/// A package that waited for the changed-on-disk question keeps to the automation roots of the request that asked for
/// it, though a person answers the question.
#[test]
fn a_package_after_the_changed_file_question_keeps_the_automation_roots() {
    let (dir, elsewhere) = (Folder::new("changed-scope"), Folder::new("changed-scope-elsewhere"));
    let (doc, out) = (dir.path("card.vectorcraft"), elsewhere.path("out"));
    let mut app = saved(&dir);
    let files = Files::default();
    let recorded = files.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        vectorcraft_engine::file_access::check_write(p)?;
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    let roots = AutomationRoots::new(&[dir.0.as_path()], &[dir.0.as_path()]).unwrap();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || package_over_a_changed_file(&mut app, &dir, &out));
    answer_changed_file(&mut app, Some("proceed"));
    background::wait_all(&mut app);
    assert_eq!(written(&files), [doc], "only the save, inside the roots");
    assert!(!std::path::Path::new(&out).join("card Folder").exists(), "no package folder outside the roots");
    assert!(app.ui.status.contains("failed"), "the package was refused: {}", app.ui.status);
}

/// A person's package that goes on after a Save As a request asked for keeps to the automation roots of that request, though
/// the Save As finishes in the background after the request.
#[test]
fn a_package_after_a_requests_save_as_keeps_the_requests_roots() {
    let (dir, elsewhere) = (Folder::new("save-as-scope"), Folder::new("save-as-scope-elsewhere"));
    let (second, out) = (dir.path("second.vectorcraft"), elsewhere.path("out"));
    let mut app = saved(&dir);
    let files = Files::default();
    let recorded = files.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        vectorcraft_engine::file_access::check_write(p)?;
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    package_over_a_changed_file(&mut app, &dir, &out);
    let roots = AutomationRoots::new(&[dir.0.as_path()], &[dir.0.as_path()]).unwrap();
    let r = vectorcraft_engine::file_access::confine(roots.as_ref(), || app.run("file.saveAs", json!({"path": second}))).unwrap();
    assert_eq!(r["background"], true, "{r}");
    background::wait_all(&mut app);
    assert_eq!(written(&files), [second], "the Save As, no file of the package");
    assert!(!std::path::Path::new(&out).join("card Folder").exists(), "no package folder outside the roots");
    assert!(app.ui.status.contains("failed"), "the package was refused: {}", app.ui.status);
}

/// The frames drawn while the question about the changed file is open add nothing to the package that waits for it: after
/// many of them, Replace still writes it.
#[test]
fn a_package_waits_through_many_frames_of_the_changed_file_question() {
    let dir = Folder::new("many-frames");
    let mut app = saved(&dir);
    let out = dir.path("out");
    package_over_a_changed_file(&mut app, &dir, &out);
    let ctx = app.ui_ctx.clone().unwrap();
    for _ in 0..20_000 {
        crate::io::save::pump(&mut app, &ctx);
    }
    answer_changed_file(&mut app, Some("proceed"));
    background::wait_all(&mut app);
    assert!(std::path::Path::new(&out).join("card Folder/card.vectorcraft").is_file(), "{}", app.ui.status);
}

/// A person's package keeps to the automation roots of a request that answers its changed-on-disk question, also when the
/// save that the answer goes on with waits in the queue behind a job of the document. With `comparing`, the package was
/// asked for before the comparison opened the question.
#[test]
fn a_package_after_a_requests_answer_keeps_the_requests_roots_in_the_queue() {
    for comparing in [false, true] {
        check_answered_roots(comparing);
    }
}

fn check_answered_roots(comparing: bool) {
    let (dir, elsewhere) = (Folder::new(&format!("answer-scope-{comparing}")), Folder::new(&format!("answer-scope-elsewhere-{comparing}")));
    let (doc, out) = (dir.path("card.vectorcraft"), elsewhere.path("out"));
    let gate = Gate::default();
    let mut app = saved(&dir);
    let files = Files::default();
    let (recorded, held) = (files.clone(), gate.clone());
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        held.wait();
        vectorcraft_engine::file_access::check_write(p)?;
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    app.saves.hold_answers = comparing;
    package_over_a_changed_file(&mut app, &dir, &out);
    hold_document(&mut app, &gate);
    let roots = AutomationRoots::new(&[dir.0.as_path()], &[dir.0.as_path()]).unwrap();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || answer_changed_file(&mut app, Some("proceed")));
    let queued: Vec<&str> = app.background.queued_labels().collect();
    assert_eq!(queued, ["Saving card.vectorcraft"], "the save waits behind the job: {}", app.ui.status);
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(written(&files), [doc], "the save, no file of the package");
    assert!(!std::path::Path::new(&out).join("card Folder").exists(), "no package folder outside the roots");
    assert!(app.ui.status.contains("failed"), "the package was refused: {}", app.ui.status);
}

/// A Save As that a control request started, confined to its roots, ends while the write of a package's save waits for it
/// in the queue. The package, which the user asked for, is not confined to those roots.
#[test]
fn a_requests_save_as_does_not_confine_a_waiting_package() {
    let (dir, elsewhere) = (Folder::new("other-save-scope"), Folder::new("other-save-scope-elsewhere"));
    let gate = Gate::default();
    let mut app = saved(&dir);
    let held = gate.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        held.wait();
        vectorcraft_engine::file_access::check_write(p)?;
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    let out = elsewhere.path("out");
    package_over_a_changed_file(&mut app, &dir, &out);
    let roots = AutomationRoots::new(&[dir.0.as_path()], &[dir.0.as_path()]).unwrap();
    let second = json!({"path": dir.path("second.vectorcraft")});
    let started = vectorcraft_engine::file_access::confine(roots.as_ref(), || app.run("file.saveAs", second)).unwrap();
    assert_eq!(started["background"], true);
    answer_changed_file(&mut app, Some("proceed"));
    assert_eq!(app.background.queued_labels().collect::<Vec<_>>(), ["Saving card.vectorcraft"]);
    gate.open();
    background::wait_all(&mut app);
    assert!(std::path::Path::new(&out).join("card Folder").is_dir(), "the package is made: {}", app.ui.status);
}

/// A package of a modified document that waits for an earlier save holds the document as it was at OK.
#[test]
fn a_package_behind_an_earlier_save_holds_the_document_as_it_was() {
    let dir = Folder::new("behind-save");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let out = dir.path("out");
    let rect = json!({"x": 0, "y": 0, "width": 10, "height": 10});
    app.run("shape.rectangle", rect.clone()).unwrap();
    app.run("file.save", json!({})).unwrap();
    app.run("shape.rectangle", rect.clone()).unwrap();
    package_dialog(&mut app, &out);
    assert_eq!(reply(&mut app).unwrap()["queued"], true);
    let nodes = app.session.active().unwrap().doc.node_count();
    app.run("shape.rectangle", rect).unwrap();
    gate.open();
    background::wait_all(&mut app);
    let packaged = &packaged_files(&files, &out)["card.vectorcraft"];
    assert_eq!(vectorcraft_format::load(packaged).unwrap().node_count(), nodes, "{}", app.ui.status);
}

/// A script linked outside the automation roots after OK is not in the package that waits for its save, so it does not
/// keep that package from being written.
#[test]
fn a_package_waiting_for_its_save_checks_the_artwork_at_ok() {
    let (dir, elsewhere) = (Folder::new("waiting-artwork"), Folder::new("waiting-artwork-elsewhere"));
    let mut app = saved(&dir);
    let (finish, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    let source = dir.path("card.vectorcraft");
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        if p == source {
            wait.lock().unwrap().recv().map_err(|e| e.to_string())?;
        }
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    let out = dir.path("out");
    let roots = AutomationRoots::new(&[dir.0.as_path()], &[dir.0.as_path()]).unwrap();
    vectorcraft_engine::file_access::confine(roots.as_ref(), || package_over_a_changed_file(&mut app, &dir, &out));
    let nodes = app.session.active().unwrap().doc.node_count();
    answer_changed_file(&mut app, Some("proceed"));
    assert!(!app.background.jobs.is_empty(), "the save is in progress");

    let script = elsewhere.path("menu.js");
    std::fs::write(&script, b"").unwrap();
    app.run("svgInteractivity.addFile", json!({ "file": script })).unwrap();
    finish.send(()).unwrap();
    background::wait_all(&mut app);
    let bytes = std::fs::read(dir.path("out/card Folder/card.vectorcraft")).unwrap_or_else(|e| panic!("{e}: {}", app.ui.status));
    let doc = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(doc.node_count(), nodes);
    assert!(doc.svg_scripts.is_empty());
}

/// The recorded files of the package `card Folder` in `out`, by name.
fn packaged_files(files: &Files, out: &str) -> std::collections::BTreeMap<String, Vec<u8>> {
    let root = std::path::Path::new(out).join("card Folder");
    let files = files.lock().unwrap();
    let inside = |path: &str| std::path::Path::new(path).strip_prefix(&root).ok().map(|name| name.to_string_lossy().replace('\\', "/"));
    files.iter().filter_map(|(path, bytes)| Some((inside(path)?, bytes.clone()))).collect()
}

/// A package asked for while a Save As is written is named by the file the document then has.
#[test]
fn a_package_behind_a_save_as_takes_the_new_file_name() {
    let dir = Folder::new("behind-save-as");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let out = dir.path("out");
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("file.saveAs", json!({"path": dir.path("second.vectorcraft")})).unwrap();
    package_dialog(&mut app, &out);
    assert_eq!(reply(&mut app).unwrap()["queued"], true);
    gate.open();
    background::wait_all(&mut app);
    let package = packaged_files(&files, &out);
    assert!(package.contains_key("second.vectorcraft") && !package.contains_key("card.vectorcraft"), "{}", app.ui.status);
    let report = String::from_utf8(package["second Report.txt"].clone()).unwrap();
    assert!(report.contains("Name: second.vectorcraft") && !report.contains("card.vectorcraft"), "{report}");
}

/// A package that an automation request confined to its roots asks for, started once the
/// document's background save is written, is still confined to those roots, though the save's
/// result arrives outside the request.
#[test]
fn a_package_started_after_its_save_keeps_the_automation_roots() {
    let (dir, elsewhere) = (Folder::new("scope"), Folder::new("scope-elsewhere"));
    let (doc, out) = (dir.path("card.vectorcraft"), elsewhere.path("out"));
    let root = std::path::Path::new(&out).join("card Folder");
    let mut app = saved(&dir);
    let files = Files::default();
    let recorded = files.clone();
    app.services.write_shared = Some(Arc::new(move |p: &str, b: &[u8]| {
        vectorcraft_engine::file_access::check_write(p)?;
        recorded.lock().unwrap().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    let roots = AutomationRoots::new(&[dir.0.as_path()], &[dir.0.as_path()]).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    package_dialog(&mut app, &out);
    let r = vectorcraft_engine::file_access::confine(roots.as_ref(), || reply(&mut app)).unwrap();
    assert_eq!(r["background"], true, "{r}");
    // The save's result is applied outside the request, as the next frame does.
    background::wait_all(&mut app);
    assert_eq!(written(&files), [doc], "only the save, inside the roots");
    assert!(!root.exists(), "no package folder outside the roots");
    assert!(!app.session.active().unwrap().is_dirty(), "the save was written");
    assert!(app.ui.status.contains("failed"), "the package was refused: {}", app.ui.status);
}

#[test]
fn a_package_made_at_once_waits_for_one_in_the_background() {
    let dir = Folder::new("twice");
    let gate = Gate::default();
    let (mut app, files) = saved_with_worker(&dir, &gate);
    let out = dir.path("out");
    package_dialog(&mut app, &out);
    assert_eq!(reply(&mut app).unwrap()["background"], true);
    // With Background Export turned off, the same package made again is written after the one in
    // the background.
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": false}})).unwrap();
    package_dialog(&mut app, &out);
    let waited = gate.open_on_wait();
    assert_eq!(reply(&mut app).unwrap(), json!({"background": true, "queued": true}));
    assert!(!waited.get(), "the interface waited for the package in the background");
    let packaged = std::path::Path::new(&out).join("card Folder/card.vectorcraft");
    assert!(!packaged.exists());
    // The package holds the document as it was at OK.
    let nodes = app.session.active().unwrap().doc.node_count();
    app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
    gate.open();
    background::wait_all(&mut app);
    assert_eq!(written(&files).len(), 3);
    assert_eq!(vectorcraft_format::load(&std::fs::read(packaged).unwrap()).unwrap().node_count(), nodes);
}

#[test]
fn the_web_downloads_a_zip() {
    let dir = Folder::new("web");
    let mut app = saved(&dir);
    let got: Rc<RefCell<Vec<(String, usize)>>> = Rc::default();
    let g = got.clone();
    app.services.download = Some(Box::new(move |name: &str, b: &[u8]| {
        g.borrow_mut().push((name.to_string(), b.len()));
        Ok(())
    }));
    app.run("ui.packageDialog", json!({})).unwrap();
    assert!(set(&app, "folder", json!("elsewhere")).is_err(), "no folder to choose");
    assert!(press_ok(&mut app));
    assert!(with_package(&app, |_| ()).is_none());
    assert!(app.ui.status.contains("Packaged") && app.ui.status.contains("files"), "{}", app.ui.status);
    let got = got.borrow();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, "card Folder.zip");
    assert!(got[0].1 > 100);
}

#[test]
fn fonts_left_out_of_the_package_are_named() {
    let dir = Folder::new("fonts");
    let mut app = saved(&dir);
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Kept"})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 80, "text": "Gone", "font": "No Such Font Family"})).unwrap();
    app.run("ui.packageDialog", json!({})).unwrap();
    let out = dir.path("out");
    std::fs::create_dir_all(&out).unwrap();
    set(&app, "folder", json!(out)).unwrap();
    let r = reply(&mut app).unwrap();
    assert_eq!(r["skippedFonts"], json!([{"font": "No Such Font Family Regular", "reason": "not available on this computer"}]));
    let gone = "fonts not copied: No Such Font Family Regular";
    assert!(app.ui.status.contains(gone), "{}", app.ui.status);
    let (_, detail, _) = confirm::open_question(&app).unwrap();
    assert!(detail.contains(gone) && !detail.contains("Source Sans 3"), "{detail}");
    // The web's download says so too.
    close_all(&app);
    app.services.download = Some(Box::new(|_: &str, _: &[u8]| Ok(())));
    app.run("ui.packageDialog", json!({})).unwrap();
    reply(&mut app).unwrap();
    assert!(app.ui.status.contains(gone), "{}", app.ui.status);
}

/// A package made while the interface is in another language keeps its status line in English,
/// note included, so the status bar can show it in the language of the moment. The dialog shown
/// at once is in the interface language.
#[test]
fn a_package_status_is_stored_in_english() {
    let dir = Folder::new("english");
    let mut app = saved(&dir);
    app.run("text.create", json!({"x": 10, "y": 80, "text": "Gone", "font": "No Such Font Family"})).unwrap();
    app.run("ui.packageDialog", json!({})).unwrap();
    let out = dir.path("out");
    std::fs::create_dir_all(&out).unwrap();
    set(&app, "folder", json!(out)).unwrap();
    crate::i18n::set_current(crate::i18n::Lang::from_code("cs").unwrap());
    let r = reply(&mut app);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    r.unwrap();
    let status = &app.ui.status;
    assert!(status.starts_with("Packaged "), "{status}");
    assert!(status.contains(&format!(" (fonts not copied: No Such Font Family Regular) in {out}")), "{status}");
    // The prompt is in the interface language: its note is not the English one, and it still names the font.
    let (_, detail, _) = confirm::open_question(&app).unwrap();
    assert!(!detail.contains("(fonts not copied: No Such Font Family Regular)"), "{detail}");
    assert!(detail.contains("No Such Font Family Regular"), "{detail}");
}

/// A long list of fonts left out is cut short in the desktop's status line, so the status bar can
/// still translate the line. The dialog names every font.
#[test]
fn a_long_list_of_fonts_left_out_is_cut_short_in_the_status() {
    let fonts = (0..200).map(|i| format!("Family {i} Regular")).collect::<Vec<_>>().join(", ");
    assert_eq!(package::status_fonts("Mono, Sans"), "Mono, Sans", "a short list is kept whole");
    let cut = package::status_fonts(&fonts);
    assert!(cut.ends_with(", …") && cut.len() <= package::STATUS_FONTS + ", …".len() && cut.len() < fonts.len(), "{cut}");
    let note = package::package_status_note(0, &cut);
    assert!(note.starts_with("(fonts not copied: Family 0 Regular, ") && note.ends_with(", …)"), "{note}");
    assert!(package::package_dialog_note(0, &fonts).contains("Family 199 Regular"));
}

/// A package written in the background while another dialog is open asks nothing, so its
/// status line names every font left out, however long the list.
#[test]
fn a_background_package_behind_another_dialog_names_every_font_in_the_status() {
    let dir = Folder::new("fonts-behind");
    let gate = Gate::default();
    let (mut app, _files) = saved_with_worker(&dir, &gate);
    for i in 0..30 {
        app.run("text.create", json!({"x": 10, "y": 40 + i, "text": "Gone", "font": format!("No Such Font Family {i}")})).unwrap();
    }
    package_dialog(&mut app, &dir.path("out"));
    assert!(press_ok(&mut app));
    // File Info stands in for the other dialog: the Package dialog's key holds one dialog.
    app.run("ui.fileInfoDialog", json!({})).unwrap();
    gate.open();
    background::wait_all(&mut app);
    assert!(app.any_dialog_open(), "the other dialog stays");
    assert!(confirm::open_question(&app).is_none(), "nothing is asked behind it");
    let status = &app.ui.status;
    assert!(status.contains("No Such Font Family 0 Regular") && status.contains("No Such Font Family 29 Regular"), "{status}");
    assert!(!status.contains('…'), "{status}");
}

/// A package written in the background while a panel shows in its icon column's flyout offers to show its folder: the
/// flyout is not a dialog, and the question asks over it.
#[test]
fn a_background_package_asks_while_a_panel_shows_in_its_flyout() {
    let dir = Folder::new("flyout");
    let gate = Gate::default();
    let (mut app, _files) = saved_with_worker(&dir, &gate);
    package_dialog(&mut app, &dir.path("out"));
    assert!(press_ok(&mut app));
    let (mut app, _frame) = crate::opening::tests::panel_in_flyout(app);
    gate.open();
    background::wait_all(&mut app);
    let (_, _, command) = confirm::open_question(&app).expect("the package asks");
    assert_eq!(command, "file.showPackage");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
}

/// A package status written in English, for one file or several, with or without a folder and a
/// note, is translated by every catalog when the status bar shows it after a language switch, in
/// the form the language's plural rule picks for the count, and a folder whose name has a space or
/// parentheses keeps its whole name, next to one note or two.
#[test]
fn an_english_package_status_is_translated_after_a_language_switch() {
    use crate::i18n::{Lang, message};
    let folders = [None, Some("/out/card Folder"), Some("/out/card (draft) v2")];
    let notes = ["", "(fonts not copied: Mono)", "(1 linked file not found) (fonts not copied: Mono)"];
    let mut statuses = vec![];
    for n in [1, 3] {
        for folder in folders {
            for note in notes {
                statuses.push((package::package_status(n, folder, note), folder, note));
            }
        }
    }
    let english: Vec<&str> = statuses.iter().map(|(s, ..)| s.as_str()).collect();
    assert!(english.contains(&"Packaged 1 file in /out/card Folder"), "{english:?}");
    assert!(english.contains(&"Packaged 1 file (fonts not copied: Mono) in /out/card (draft) v2"), "{english:?}");
    assert!(english.contains(&"Packaged 3 files"), "{english:?}");
    for lang in Lang::all().filter(|l| l.code() != "en") {
        for (s, folder, note) in &statuses {
            let shown = message(lang, s);
            assert!(!shown.starts_with("Packaged"), "{}: {shown}", lang.code());
            // The folder stays whole in the translated line, and the note's font is still named.
            assert!(folder.is_none_or(|f| shown.contains(f)), "{}: {shown}", lang.code());
            assert_eq!(note.contains("Mono"), shown.contains("Mono"), "{}: {shown}", lang.code());
            // The notes are translated too.
            assert!(!shown.contains("linked file") && !shown.contains("not copied"), "{}: {shown}", lang.code());
        }
    }
}

#[test]
fn swedish_package_status_keeps_a_folder_name_ending_in_an_error_phrase() {
    let lang = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    let font = "Cannot edit page item Regular";
    let status = package::package_status(1, None, &format!("(fonts not copied: {font})"));
    let shown = crate::i18n::message(lang, &status);
    let expected = crate::i18n::message(lang, "fonts not copied: Mono").replace("Mono", font);
    assert!(shown.contains(&format!("({expected})")), "{shown}");

    for folder in ["/out/card not found", "/out/card is not available", "/out/sample file(s) in draft"] {
        let status = package::package_status(1, Some(folder), "");
        let shown = crate::i18n::message(lang, &status);
        assert_ne!(shown, status);
        assert!(shown.contains(folder), "{shown}");

        let export_status = format!("Exported 1 file to {folder}");
        let shown = crate::i18n::message(lang, &export_status);
        assert_ne!(shown, export_status);
        assert!(shown.contains(folder), "{shown}");

        let export_status = format!("Exported {folder}");
        let shown = crate::i18n::message(lang, &export_status);
        assert_ne!(shown, export_status);
        assert!(shown.contains(folder), "{shown}");
    }
}

/// A file the writer refuses is named once in the status bar: a refusal from the automation-root
/// check already names the path, and an error without it gets the path in front.
#[test]
fn a_refused_file_is_named_once() {
    let dir = Folder::new("refused");
    let mut app = saved(&dir);
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": false}})).unwrap();
    let (out, elsewhere, other) = (dir.path("out"), dir.path("elsewhere"), dir.path("other"));
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let doc = std::path::Path::new(&out).join("card Folder").join("card.vectorcraft").to_string_lossy().into_owned();
    let (elsewhere, other) = (std::path::Path::new(&elsewhere), std::path::Path::new(&other));
    for write_roots in [vec![elsewhere], vec![elsewhere, other]] {
        let roots = AutomationRoots::new(&[], &write_roots).unwrap().unwrap();
        let refused = roots.check(&doc, Access::Write).unwrap_err();
        assert!(refused.ends_with(&doc), "{refused}");
        app.services.write = Some(Box::new(move |p: &str, _: &[u8]| roots.check(p, Access::Write)));
        package_dialog(&mut app, &out);
        assert_eq!(reply(&mut app), Err(refused.clone()));
        assert_eq!(app.ui.status, refused);
    }
    app.services.write = Some(Box::new(|_: &str, _: &[u8]| Err("Access is denied. (os error 5)".into())));
    package_dialog(&mut app, &out);
    assert!(reply(&mut app).is_err());
    assert_eq!(app.ui.status, format!("{doc}: Access is denied. (os error 5)"));
}

#[test]
fn package_without_a_location_says_so() {
    let dir = Folder::new("empty");
    let mut app = saved(&dir);
    app.run("ui.packageDialog", json!({})).unwrap();
    set(&app, "folder", json!(" ")).unwrap();
    assert!(!press_ok(&mut app));
    assert!(matches!(held_state(&app), Some(HeldOk::Refused(_))), "OK is refused with its reason");
    assert!(with_package(&app, |_| ()).is_some(), "stays open");
}

#[test]
fn package_save_first_does_not_save_a_different_drawing() {
    let mut app = windowed();
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("ui.packageDialog", json!({})).unwrap();
    assert_eq!(confirm::open_question(&app).unwrap().2, "file.saveAs");

    app.run("document.activate", json!({"index": 1})).unwrap();
    answer_question(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::poll(&mut app, &ctx);

    assert!(picker.requests().is_empty(), "Package in drawing A must never start Save As for drawing B");
    assert_eq!(app.ui.status, "This dialog was opened in a different document.");

    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("ui.packageDialog", json!({})).unwrap();
    answer_question(&mut app);
    crate::tests::picks::poll(&mut app, &ctx);
    assert_eq!(picker.requests().len(), 1, "approval in the opening drawing starts Save As");
}

#[test]
fn held_package_approval_does_not_write_output_after_revert() {
    let dir = Folder::new("package-revert");
    let mut app = saved(&dir);
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.session.execute("prefs.set", &json!({"values": {"backgroundExport": false, "backgroundSave": false}})).unwrap();
    let before = std::fs::read(dir.path("card.vectorcraft")).unwrap();
    let out = dir.path("out");
    let output = std::path::Path::new(&out).join("card Folder");
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30})).unwrap();
    package_dialog(&mut app, &out);
    let ctx = app.ui_ctx.clone().unwrap();
    let host = app.dialogs().unwrap();
    assert!(!host.with(|h| h.confirm_by_id(&ctx, package_id())));
    assert_eq!(held_state(&app), Some(HeldOk::Waiting));

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    crate::dialogs::host::pump(&mut app, &ctx);
    assert!(!output.exists(), "the old approval writes no output");
    assert_eq!(std::fs::read(dir.path("card.vectorcraft")).unwrap(), before);
    assert!(matches!(held_state(&app), Some(HeldOk::Refused(_))));

    close_all(&app);
    package_dialog(&mut app, &out);
    assert!(press_ok(&mut app));
    assert!(output.join("card.vectorcraft").exists());
}

/// Collection is retained across approval; a late report collision never rewrites completed files.
#[test]
fn package_confirmation_retains_links_and_resumes_only_remaining_entries() {
    for worker in [false, true] {
        for late in [false, true] {
            for outcome in ["accept", "cancel", "fail"] {
                let dir = Folder::new(&format!("retained-{worker}-{late}-{outcome}"));
                let mut app = saved(&dir);
                app.session.prefs.background_export = worker;
                app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
                app.services.write_shared = Some(Arc::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
                let out = dir.path("out");
                let root = std::path::Path::new(&out).join("card Folder");
                let document = root.join("card.vectorcraft");
                let image = root.join("Links/pic.png");
                let report = root.join("card Report.txt");
                let original = std::fs::read(dir.path("pic.png")).unwrap();
                if late {
                    let create = app.services.write_new.clone().unwrap();
                    app.services.write_new = Some(Arc::new(move |path, bytes| {
                        if path.ends_with(" Report.txt") {
                            std::fs::write(path, b"late report").map_err(|e| e.to_string())?;
                            return Ok(false);
                        }
                        create(path, bytes)
                    }));
                } else {
                    std::fs::create_dir_all(image.parent().unwrap()).unwrap();
                    std::fs::write(&image, b"other image").unwrap();
                }
                package_dialog(&mut app, &out);
                let before = app.session.journal.len();
                assert!(press_ok(&mut app));
                background::wait_all(&mut app);
                let ctx = app.ui_ctx.clone().unwrap();
                crate::tests::picks::draw_dialogs(&mut app, &ctx);
                assert!(app.session.journal.since(before).iter().all(|(id, _)| id != "file.package"));
                let target = if late { &report } else { &image };
                assert!(confirm::open_replace_files(&app).unwrap().iter().map(std::path::Path::new).eq([target.as_path()]));
                std::fs::write(dir.path("pic.png"), b"source changed after staging").unwrap();
                if late {
                    assert_eq!(std::fs::read(&image).unwrap(), original);
                    std::fs::write(&document, b"completed document changed").unwrap();
                } else {
                    assert!(!document.exists());
                }
                if outcome == "fail" {
                    std::fs::remove_file(target).unwrap();
                    std::fs::create_dir(target).unwrap();
                }
                crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
                background::wait_all(&mut app);
                let completed = app.session.journal.since(before).iter().filter(|(id, _)| id == "file.package").count();
                assert_eq!(completed, usize::from(outcome == "accept"));
                if late {
                    assert_eq!(std::fs::read(&document).unwrap(), b"completed document changed");
                }
                if outcome == "accept" {
                    assert_eq!(std::fs::read(&image).unwrap(), original);
                    assert!(std::fs::read_to_string(&report).unwrap().contains("Package:"));
                } else if outcome == "cancel" {
                    assert_eq!(std::fs::read(target).unwrap(), if late { b"late report".as_slice() } else { b"other image".as_slice() });
                } else {
                    assert!(target.is_dir());
                    assert!(app.ui.status.contains(target.file_name().unwrap().to_str().unwrap()), "{}", app.ui.status);
                }
            }
        }
    }
}

/// Retaining collected bytes must still recheck aliases that would overwrite an original source.
#[cfg(unix)]
#[test]
fn package_confirmation_rechecks_source_aliases_without_recollecting() {
    let dir = Folder::new("retained-source-alias");
    let mut app = saved(&dir);
    app.session.prefs.background_export = false;
    app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
    let source = dir.path("card.vectorcraft");
    let original = std::fs::read(&source).unwrap();
    let out = dir.path("out");
    let root = std::path::Path::new(&out).join("card Folder");
    let image = root.join("Links/pic.png");
    std::fs::create_dir_all(image.parent().unwrap()).unwrap();
    std::fs::write(&image, b"other image").unwrap();
    package_dialog(&mut app, &out);
    assert!(press_ok(&mut app));
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::draw_dialogs(&mut app, &ctx);
    assert!(confirm::open_replace_files(&app).is_some());
    std::fs::remove_file(&image).unwrap();
    std::os::unix::fs::symlink(&source, &image).unwrap();
    crate::tests::picks::answer_replace(&mut app, true);
    assert!(app.ui.status.contains("would be overwritten by the package"), "{}", app.ui.status);
    assert_eq!(std::fs::read(&source).unwrap(), original);
    assert!(!root.join("card.vectorcraft").exists());
}

/// A file the question allowed that becomes a hard link to the open document while the package is
/// written is not written over.
#[test]
fn package_checks_an_allowed_file_right_before_writing_over_it() {
    let dir = Folder::new("allowed-late-link");
    let mut app = saved(&dir);
    app.session.prefs.background_export = true;
    app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
    let source = dir.path("card.vectorcraft");
    let original = std::fs::read(&source).unwrap();
    let out = dir.path("out");
    let root = std::path::Path::new(&out).join("card Folder");
    let (document, image) = (root.join("card.vectorcraft"), root.join("Links/pic.png"));
    std::fs::create_dir_all(image.parent().unwrap()).unwrap();
    std::fs::write(&document, b"other document").unwrap();
    std::fs::write(&image, b"other image").unwrap();
    let (from, to) = (source.clone(), image.clone());
    app.services.write_shared = Some(Arc::new(move |path, bytes| {
        std::fs::write(path, bytes).map_err(|e| e.to_string())?;
        if path.ends_with("card.vectorcraft") {
            std::fs::remove_file(&to).map_err(|e| e.to_string())?;
            std::fs::hard_link(&from, &to).map_err(|e| e.to_string())?;
        }
        Ok(())
    }));
    package_dialog(&mut app, &out);
    assert!(press_ok(&mut app));
    background::wait_all(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests::picks::draw_dialogs(&mut app, &ctx);
    assert_eq!(confirm::open_replace_files(&app).map(|files| files.len()), Some(2));
    crate::tests::picks::answer_replace(&mut app, true);
    background::wait_all(&mut app);
    assert!(app.ui.status.contains("would be overwritten by the package"), "{}", app.ui.status);
    assert_ne!(std::fs::read(&document).unwrap(), b"other document", "the first file is written");
    assert_eq!(std::fs::read(&source).unwrap(), original);
}
