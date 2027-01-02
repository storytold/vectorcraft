//! File → Package…: the dialog, saving first, the folder or the downloaded zip, Show Package.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::ui::dialog::{DialogId, HeldOk, dialog_id};
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::file_access::{Access, AutomationRoots};

use super::*;
use crate::i18n::LangExt as _;
use crate::tests_background::{Files, Gate, written};
use crate::{VectorcraftApp, background};

include!("../../../ui-egui/src/tests/support/dialogs/tests_package.rs");

fn held_state(app: &VectorcraftApp) -> Option<HeldOk> {
    app.dialogs().unwrap().with(|host| host.held_state(package_id()))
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
            let ctx = app.ui_ctx().clone().unwrap();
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

/// The status bar says what earlier versions can drop from the packaged document, for a folder and for
/// the web's download, and says nothing of it for a document without such settings.
#[test]
fn a_package_shows_the_warnings_of_its_document() {
    use vectorcraft_engine::cmd::fileio::BLEND_STROKES;
    for rings in [true, false] {
        let dir = Folder::new(if rings { "warned" } else { "unwarned" });
        let mut app = saved(&dir);
        let mut square = |x: u32| app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        let ids = [square(0), square(60)];
        app.run("object.blend.make", json!({"ids": ids, "rings": rings})).unwrap();
        app.run("ui.packageDialog", json!({})).unwrap();
        let out = dir.path("out");
        std::fs::create_dir_all(&out).unwrap();
        set(&app, "folder", json!(out)).unwrap();
        reply(&mut app).unwrap();
        assert!(app.ui.status.starts_with("Packaged "), "{}", app.ui.status);
        assert_eq!(app.ui.status.contains(BLEND_STROKES), rings, "{}", app.ui.status);
        close_all(&app);
        app.services.download = Some(Box::new(|_: &str, _: &[u8]| Ok(())));
        app.run("ui.packageDialog", json!({})).unwrap();
        reply(&mut app).unwrap();
        assert_eq!(app.ui.status.contains(BLEND_STROKES), rings, "the web: {}", app.ui.status);
    }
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
    let ctx = app.ui_ctx().clone().unwrap();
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
    let ctx = app.ui_ctx().clone().unwrap();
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
                let ctx = app.ui_ctx().clone().unwrap();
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
    let ctx = app.ui_ctx().clone().unwrap();
    crate::tests::picks::draw_dialogs(&mut app, &ctx);
    assert!(confirm::open_replace_files(&app).is_some());
    std::fs::remove_file(&image).unwrap();
    std::os::unix::fs::symlink(&source, &image).unwrap();
    crate::tests::picks::answer_replace(&mut app, true);
    assert!(app.ui.status.contains("would be overwritten by the package"), "{}", app.ui.status);
    assert_eq!(std::fs::read(&source).unwrap(), original);
    assert!(!root.join("card.vectorcraft").exists());
}

/// A file the question allowed that becomes a hard link to the open document, or to the picture the
/// document links to, while the package is written is not written over. A picture's name that leads to
/// the document is refused as for every export, the linked picture by the package's own check.
#[test]
fn package_checks_an_allowed_file_right_before_writing_over_it() {
    for (linked, refusal) in
        [("card.vectorcraft", "leads to the file this document was opened from or saved to"), ("pic.png", "would be overwritten by the package")]
    {
        let dir = Folder::new("allowed-late-link");
        let mut app = saved(&dir);
        app.session.prefs.background_export = true;
        app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
        let source = dir.path(linked);
        let original = std::fs::read(&source).unwrap();
        let out = dir.path("out");
        let root = std::path::Path::new(&out).join("card Folder");
        let (document, image) = (root.join("card.vectorcraft"), root.join("Links").join("pic.png"));
        std::fs::create_dir_all(image.parent().unwrap()).unwrap();
        std::fs::write(&document, b"other document").unwrap();
        std::fs::write(&image, b"other image").unwrap();
        let (from, to) = (source.clone(), image.clone());
        let writes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let started = writes.clone();
        app.services.write_shared = Some(Arc::new(move |path, bytes| {
            started.lock().unwrap().push(path.to_string());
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
        let ctx = app.ui_ctx().clone().unwrap();
        crate::tests::picks::draw_dialogs(&mut app, &ctx);
        assert_eq!(confirm::open_replace_files(&app).map(|files| files.len()), Some(2), "{linked}");
        crate::tests::picks::answer_replace(&mut app, true);
        background::wait_all(&mut app);
        let status = &app.ui.status;
        assert!(status.contains(refusal) && status.contains(&*image.to_string_lossy()), "{linked}: {status}");
        // The packaged picture has the bytes of the linked one, so only the list of writes shows that none started.
        assert_eq!(*writes.lock().unwrap(), [document.to_string_lossy()], "{linked}");
        assert_ne!(std::fs::read(&document).unwrap(), b"other document", "{linked}: the first file is written");
        assert_eq!(std::fs::read(&source).unwrap(), original, "{linked}");
    }
}
