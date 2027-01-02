//! A name typed in a save panel without an extension gets the chosen format's: Save, Save As,
//! Save a Copy, Export, Export Selection and other writes through a save panel. When the name
//! then names a file that is there, which the panel did not ask about, the app asks first.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::picks::{self, Picker, answer_dialog, answer_replace, cancel_dialog, open_dialogs, replace_asked, scripted};
use crate::dialogs::confirm;
use crate::{Services, VectorcraftApp, io};

include!("../../../ui-egui/src/tests/support/tests/saveext.rs");

#[test]
fn export_selection_picker_refuses_changed_artwork_before_format_options() {
    assert_selection_picker_keeps_its_opening_artwork(json!({}), true);
}

#[test]
fn export_selection_picked_format_refuses_changed_artwork_before_writing() {
    assert_selection_picker_keeps_its_opening_artwork(json!({"scale": 1}), false);
}

fn assert_selection_picker_keeps_its_opening_artwork(params: Value, opens_options: bool) {
    let (mut app, picker, written) = saving_app();
    let first = app.session.active().unwrap().selection.objects[0];
    app.run("shape.rectangle", json!({"x": 45, "y": 40, "width": 10, "height": 15})).unwrap();
    let second = app.session.active().unwrap().selection.objects[0];
    assert_ne!(first, second);
    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.run("document.exportSelection", params.clone()).unwrap();
    app.run("select.set", json!({"ids": [second]})).unwrap();
    picker.answer_saved("/tmp/stale.png", None);
    poll(&mut app);
    assert!(open_dialogs(&app).is_empty(), "the old picker must not open options for the new selection");
    assert!(written.borrow().is_empty(), "the old picker must not write the new selection");
    assert!(app.ui.status.contains("The selection changed"), "{}", app.ui.status);

    app.run("document.exportSelection", params).unwrap();
    picker.answer_saved("/tmp/fresh.png", None);
    poll(&mut app);
    if opens_options {
        answer_top(&mut app, &[], true);
    }
    assert_eq!(written.borrow().as_slice(), ["/tmp/fresh.png"]);
}

#[test]
fn saves_add_the_format_extension_to_a_bare_name() {
    for (cmd, params, typed, expected) in [
        ("file.save", json!({}), "/tmp/Untitled-1", "/tmp/Untitled-1.vectorcraft"),
        ("file.saveCopy", json!({"format": "svg", "svg": {}}), "/tmp/copy", "/tmp/copy.svg"),
        ("file.saveAs", json!({"format": "pdf", "options": {}}), "/tmp/as", "/tmp/as.pdf"),
    ] {
        let (mut app, picker, w) = saving_app();
        save_with(&mut app, &picker, cmd, params, (typed, None));
        assert_eq!(last(&w), expected, "{cmd}");
        if cmd == "file.save" {
            assert_eq!(app.session.active().unwrap().path.as_deref(), Some(expected));
        }
    }
}

/// The name the app gave (the extension replaced, or the picked type's added) names a file that is
/// there, which the dialog did not ask about: the save asks first, and the question's OK writes that
/// file in the picked format.
#[test]
fn a_replaced_extension_asks_before_replacing_a_file_there() {
    for (typed, ext, there, format) in
        [("/art/card.png", None, "/art/card.vectorcraft", None), ("/art/poster", Some("ai"), "/art/poster.ai", Some("ai"))]
    {
        let (mut app, picker, w) = saving_app();
        app.services.exists = Some(Arc::new(move |p: &str| p == there));
        save_with(&mut app, &picker, "file.save", json!({}), (typed, ext));
        assert_eq!(replace_asked(&app).as_deref(), Some(name_of(there)), "{typed}");
        assert!(w.borrow().is_empty());
        answer_replace(&mut app, true);
        assert_eq!(*w.borrow(), [there]);
        if let Some(format) = format {
            assert_eq!(app.session.active().unwrap().format, format);
        }
    }
}

/// An open `.svg` saved with SVG Compressed picked, and an open `.svgz` saved with SVG picked, get the picked type's
/// extension and are written in that format (only a `.svgz` file starts with the gzip mark), by Save As and Save a Copy.
#[test]
fn svg_and_svg_compressed_save_as_each_other() {
    for (cmd, opened, picked) in
        [("file.saveAs", "svg", "svgz"), ("file.saveAs", "svgz", "svg"), ("file.saveCopy", "svg", "svgz"), ("file.saveCopy", "svgz", "svg")]
    {
        let what = format!("{cmd}: {opened} to {picked}");
        let (mut app, picker, dir) = on_disk(&format!("svg-{}-{opened}", &cmd[5..]));
        app.run("file.saveAs", json!({"path": in_dir(&dir, &format!("art.{opened}")), "svg": {}})).unwrap();
        save_with(&mut app, &picker, cmd, json!({}), (&in_dir(&dir, &format!("poster.{opened}")), Some(picked)));
        answer_top(&mut app, &[], true);
        let written = std::fs::read(dir.join(format!("poster.{picked}"))).unwrap_or_default();
        assert!(!written.is_empty(), "{what}");
        assert_eq!(written.starts_with(&[0x1f, 0x8b]), picked == "svgz", "{what}");
        assert!(!dir.join(format!("poster.{opened}")).exists(), "{what}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `card` typed in the save panel becomes `card.vectorcraft`, a file the panel did not ask about:
/// Save asks before replacing it, Cancel leaves it as it was, and OK replaces it.
#[test]
fn a_name_given_its_extension_asks_before_replacing_a_file_there() {
    let (mut app, picker, dir) = on_disk("ask");
    let card = dir.join("card.vectorcraft");
    let path = card.to_string_lossy().into_owned();
    let typed = in_dir(&dir, "card");
    std::fs::write(&card, b"the old card").unwrap();
    save_with(&mut app, &picker, "file.save", json!({}), (&typed, None));
    assert!(replace_asked(&app).is_some(), "Save asks before replacing card.vectorcraft");
    answer_replace(&mut app, false);
    assert!(!app.any_dialog_open());
    assert_eq!(std::fs::read(&card).unwrap(), b"the old card", "Cancel leaves the file as it was");
    assert_eq!(app.session.active().unwrap().path, None);
    save_with(&mut app, &picker, "file.save", json!({}), (&typed, None));
    answer_replace(&mut app, true);
    assert!(!app.any_dialog_open());
    assert_ne!(std::fs::read(&card).unwrap(), b"the old card", "OK replaces it");
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some(path.as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two documents with files of their own, the first one (`own`) in front, for a Save As to the second one's file
/// → (the app, its save panel, the folder, the second one's file).
fn beside_another_open(tag: &str) -> (VectorcraftApp, Picker, PathBuf, String) {
    let (mut app, picker, dir) = on_disk(tag);
    app.run("file.saveAs", json!({"path": in_dir(&dir, "own.vectorcraft")})).unwrap();
    let other = in_dir(&dir, "other.vectorcraft");
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    app.run("file.saveAs", json!({"path": other})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    (app, picker, dir, other)
}

/// The files of the open documents.
fn files(app: &VectorcraftApp) -> Vec<Option<String>> {
    app.session.documents().iter().map(|st| st.path.clone()).collect()
}

/// Save As to the file of another open document writes nothing and says that the file is open. The question's button
/// opens the save panel again in that folder, and the name picked there is written. Cancel leaves everything as it was.
#[test]
fn save_as_to_the_file_of_another_open_document_asks_for_another_name() {
    let (mut app, picker, dir, other) = beside_another_open("open-elsewhere");
    let before = std::fs::read(&other).unwrap();
    let was = files(&app);
    for ok in [false, true] {
        save_with(&mut app, &picker, "file.saveAs", json!({"format": "vectorcraft", "options": {"compress": false}}), (&other, None));
        let (message, _, _) = confirm::open_question(&app).expect("the question is open");
        assert!(message.contains("other.vectorcraft"), "{message}");
        let panels = picker.requests().len();
        answer_top(&mut app, &[], ok);
        poll(&mut app);
        assert!(!app.any_dialog_open());
        assert_eq!(picker.requests().len(), panels + usize::from(ok), "the button opens the save panel, Cancel does not");
        assert_eq!((std::fs::read(&other).unwrap(), files(&app)), (before.clone(), was.clone()));
    }
    assert_eq!(suggested_name(&picker).as_deref(), Some("own.vectorcraft"));
    assert_eq!(panel_folder(&picker).as_deref(), Some(dir.as_path()));
    let new = in_dir(&dir, "new.vectorcraft");
    picker.answer_saved(&new, None);
    poll(&mut app);
    assert_eq!(files(&app), [Some(new), Some(other)]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A name typed without its extension that names the file of another open document is refused before the question whether to
/// replace that file.
#[test]
fn a_name_given_its_extension_that_another_open_document_has_asks_for_another_name() {
    let (mut app, picker, dir, _other) = beside_another_open("open-elsewhere-bare");
    save_with(&mut app, &picker, "file.saveAs", json!({}), (&in_dir(&dir, "other"), None));
    assert!(replace_asked(&app).is_none());
    assert!(confirm::open_question(&app).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A client's Save As to the file of another open document fails with the reason, and no question stays open.
#[test]
fn a_clients_save_as_to_the_file_of_another_open_document_fails() {
    let (mut app, _picker, dir, other) = beside_another_open("open-elsewhere-client");
    let (before, was) = (std::fs::read(&other).unwrap(), files(&app));
    // As the control channel runs a client's request.
    app.ui.answering_control = true;
    let r = crate::testing::control_reply(&mut app, "engine.execute", json!({"command": "file.saveAs", "params": {"path": other}}));
    app.ui.answering_control = false;
    assert_eq!(r["ok"], false, "{r}");
    assert!(r["error"].to_string().contains("open in another document"), "{r}");
    assert!(!app.any_dialog_open());
    assert_eq!((std::fs::read(&other).unwrap(), files(&app)), (before, was));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file that the Save As of one document is still writing is not saved to from another document meanwhile.
#[test]
fn save_as_to_a_file_that_another_document_is_being_saved_to_asks_for_another_name() {
    let (mut app, _picker, dir) = on_disk("saving-elsewhere");
    app.services.write_shared = Some(Arc::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    crate::testing::background::with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let path = in_dir(&dir, "same.vectorcraft");
    assert_eq!(app.run("file.saveAs", json!({"path": path})).unwrap()["background"], true);
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(files(&app), [None, None], "the first save has not ended");
    app.run("file.saveAs", json!({"path": path})).unwrap();
    assert!(confirm::open_question(&app).is_some());
    answer_top(&mut app, &[], false);
    let refused = app.run("document.save", json!({"path": path})).unwrap_err();
    assert!(refused.contains("open in another document"), "{refused}");
    let step = json!({"command": "document.save", "params": {"path": path}});
    let refused = app.run("command.batch", json!({"commands": [step]})).unwrap_err();
    assert!(refused.contains("open in another document"), "a step of a batch: {refused}");
    // File › Open waits for the save and brings the document to the front.
    io::open_path(&mut app, &path).unwrap();
    assert_eq!((app.session.active_index(), app.session.documents().len()), (Some(1), 2));
    assert_eq!(files(&app), [None, Some(path)]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A name given its extension writes at once when no file is there, and a name typed with its
/// extension writes at once too (the save panel checked that file itself).
#[test]
fn a_name_given_its_extension_writes_at_once_when_no_file_is_there() {
    let (mut app, picker, dir) = on_disk("fresh");
    save_with(&mut app, &picker, "file.save", json!({}), (&in_dir(&dir, "fresh"), None));
    assert!(replace_asked(&app).is_none());
    assert!(dir.join("fresh.vectorcraft").exists());
    let _ = std::fs::remove_dir_all(&dir);
    let (mut app, picker, dir) = on_disk("typed");
    std::fs::write(dir.join("card.vectorcraft"), b"the old card").unwrap();
    save_with(&mut app, &picker, "file.save", json!({}), (&in_dir(&dir, "card.vectorcraft"), None));
    assert!(replace_asked(&app).is_none());
    assert_ne!(std::fs::read(dir.join("card.vectorcraft")).unwrap(), b"the old card");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An export of several files asks about one that another program creates while the ones before it
/// are written. OK replaces that one and leaves the finished files alone.
#[test]
fn an_export_asks_about_a_later_file_created_while_the_first_is_written() {
    let (mut app, _, dir) = on_disk("meanwhile-later");
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "B"})).unwrap();
    let writes = Rc::new(RefCell::new(0));
    let count = writes.clone();
    app.services.write_new = Some(crate::testing::new_file_writer());
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        *count.borrow_mut() += 1;
        if p.ends_with("Art-Artboard-1.png") {
            std::fs::write(p.replace("Art-Artboard-1.png", "Art-B.png"), b"another program's file").map_err(|e| e.to_string())?;
        }
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    let (first, second) = (in_dir(&dir, "Art-Artboard-1.png"), in_dir(&dir, "Art-B.png"));
    app.run("file.exportAs", json!({"format": "png", "useArtboards": true, "path": in_dir(&dir, "Art.png")})).unwrap();
    assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![second.clone()]));
    assert_eq!(std::fs::read(&second).unwrap(), b"another program's file");
    let written = std::fs::read(&first).unwrap();
    assert_eq!(written[1..4], *b"PNG");
    answer_replace(&mut app, true);
    assert_eq!(std::fs::read(&second).unwrap()[1..4], *b"PNG", "OK replaces it");
    assert_eq!(std::fs::read(&first).unwrap(), written);
    assert_eq!(*writes.borrow(), 2, "the finished file is not written again");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The OK of the question about a file there exports the document that asked, also when another one was made active
/// while the question was open.
#[test]
fn the_replace_question_exports_the_document_that_asked() {
    let (mut app, dir, art) = web_export_asking("export-front");
    let asked = app.session.active().unwrap().uid;
    app.run("document.activate", json!({"index": 1})).unwrap();
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    let written = std::fs::read(&art).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(written.starts_with(b"\x89PNG"), "OK replaces the file: {}", app.ui.status);
    // The width and height of a PNG's header.
    let size = |at: usize| u32::from_be_bytes(written[at..at + 4].try_into().unwrap());
    assert_eq!((size(16), size(20)), (100, 100), "the first document is exported");
    assert_eq!(app.session.active().unwrap().uid, asked, "the exported document is in front");
}

/// Export for Office draws its picture before the save panel opens. The replace question's OK writes it also after
/// the document closed, but not over the file that document was read from with losses.
#[test]
fn the_replace_question_checks_the_file_a_closed_document_was_read_from() {
    for own in [false, true] {
        let (mut app, picker, dir) = on_disk(if own { "office-source" } else { "office-other" });
        let art = dir.join("art.png");
        std::fs::write(&art, b"the old art").unwrap();
        let st = app.session.doc_mut().unwrap();
        st.imported_from = Some(in_dir(&dir, if own { "art.png" } else { "elsewhere.eps" }));
        st.import_losses = vec!["hidden layers".into()];
        save_with(&mut app, &picker, "document.exportForOffice", json!({"ppi": 72}), (&in_dir(&dir, "art"), None));
        assert_eq!(replace_asked(&app).as_deref(), Some("art.png"), "own file: {own}");
        assert!(app.session.close_document(0));
        answer_replace(&mut app, true);
        let kept = std::fs::read(&art).unwrap() == b"the old art";
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept, own, "own file: {own}: {}", app.ui.status);
        assert_eq!(app.ui.status.contains("hidden layers"), own, "{}", app.ui.status);
    }
}

/// Export As to a format without Use Artboards (a template holds the whole document) gives the
/// export no artboard option, so an export that automation confirms gets no note that one was
/// not used.
#[test]
fn export_as_a_template_is_given_no_artboard_option() {
    for use_artboards in [false, true] {
        let (mut app, picker, w) = saving_app();
        app.ui.answering_control = true;
        let params = json!({"format": "template", "useArtboards": use_artboards});
        save_via(&mut app, &picker, |a| export_as(a, params), ("/tmp/out", None));
        assert_eq!(last(&w), "/tmp/out.vctemplate");
        assert!(!app.ui.status.contains("was not used"), "{}", app.ui.status);
    }
}

#[test]
fn typed_extensions_are_kept() {
    for (typed, format, expected) in [
        ("/tmp/art.svg", "svg", "/tmp/art.svg"),
        ("/tmp/My.Poster.SVG", "svg", "/tmp/My.Poster.SVG"),
        // A dot in the name isn't an extension.
        ("/tmp/v1.2", "png", "/tmp/v1.2.png"),
    ] {
        let (mut app, picker, w) = saving_app();
        save_via(&mut app, &picker, |a| io::export(a, Some(format), None, &json!({})), (typed, None));
        assert_eq!(last(&w), expected);
    }
}

/// In a Flatpak sandbox the save panel answers with a path in the document portal, which puts only
/// that name into the folder picked. A name the export has to change (`poster` for a PDF) is not
/// written: the save panel opens again suggesting `poster.pdf`, and its answer is written. A
/// look-alike path outside the portal gets the extension at once.
#[test]
fn an_export_asks_again_for_a_name_the_document_portal_did_not_grant() {
    for portal in ["/run/user/1000/doc/a1b2c3d4", "/run/flatpak/doc/a1b2c3d4"] {
        let (mut app, picker, w) = saving_app();
        save_via(&mut app, &picker, |a| io::export_pdf(a, json!({})), (&format!("{portal}/poster"), None));
        assert!(w.borrow().is_empty(), "nothing is written under a name the portal did not grant: {:?}", w.borrow());
        assert_eq!(picker.requests().len(), 2, "the save panel opens again");
        assert_eq!(suggested_name(&picker).as_deref(), Some("poster.pdf"));
        assert_eq!(panel_folder(&picker).as_deref(), Some(Path::new(portal)), "the folder of the last answer");
        assert!(app.ui.status.contains("poster.pdf"), "{}", app.ui.status);
        picker.answer_saved(&format!("{portal}/poster.pdf"), None);
        poll(&mut app);
        assert_eq!(w.borrow().as_slice(), [format!("{portal}/poster.pdf")]);
        assert_eq!(picker.requests().len(), 2, "a granted name is written without asking again");
    }
    let (mut app, picker, w) = saving_app();
    save_via(&mut app, &picker, |a| io::export_pdf(a, json!({})), ("/home/me/run/user/1000/doc/a1b2/poster", None));
    assert_eq!(w.borrow().as_slice(), ["/home/me/run/user/1000/doc/a1b2/poster.pdf"]);
    assert_eq!(picker.requests().len(), 1);
}
