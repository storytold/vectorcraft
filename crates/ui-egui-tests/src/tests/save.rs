//! The File menu around saving, in the app: Revert's confirmation, Show in Folder and documents
//! reopening at their saved view.

use std::cell::RefCell;
use std::rc::Rc;

use craft_geom::Point;
use serde_json::json;
use vectorcraft_engine::Session;

use super::picks::{answer_dialog, cancel_dialog, open_dialogs};
use crate::dialogs::confirm;
use crate::{Services, VectorcraftApp, io, menus};

include!("../../../ui-egui/src/tests/support/tests/save.rs");

#[test]
fn new_from_template_takes_bytes_from_agents() {
    let mut app = app();
    app.run("file.new", json!({})).unwrap();
    let bytes = app.session.execute("document.serialize", &json!({"format": "template"})).unwrap();
    let r = app.run("file.newFromTemplate", json!({"name": "flyer.vctemplate", "dataBase64": bytes["dataBase64"]})).unwrap();
    assert!(r["title"].as_str().is_some_and(|t| t.starts_with("Untitled-")), "{r}");
    assert_eq!((app.session.documents().len(), app.views.len()), (2, 2));
    assert_eq!(app.session.active().unwrap().path, None);
}

#[test]
fn show_in_folder_needs_a_saved_document_and_a_file_manager() {
    let shown = Rc::new(RefCell::new(vec![]));
    let s = shown.clone();
    let mut app = app();
    app.run("file.new", json!({})).unwrap();
    assert!(!menus::enabled(&app, "file.reveal"));
    app.session.doc_mut().unwrap().path = Some("/art/a.vectorcraft".into());
    assert!(!menus::enabled(&app, "file.reveal"), "no file manager (web)");
    app.services.reveal = Some(Box::new(move |p: &str| {
        s.borrow_mut().push(p.to_string());
        Ok(())
    }));
    assert!(menus::enabled(&app, "file.reveal"));
    assert_eq!(app.run("file.reveal", json!({})).unwrap()["path"], "/art/a.vectorcraft");
    assert_eq!(*shown.borrow(), ["/art/a.vectorcraft"]);
}

#[test]
fn a_document_reopens_at_its_saved_view() {
    let d = dir("view");
    let path = d.join("v.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    {
        let v = app.view_mut().unwrap();
        (v.zoom, v.center, v.rotation, v.fitted) = (3.0, Point::new(70.0, 40.0), 30.0, true);
    }
    app.run("file.saveAs", json!({"path": path})).unwrap();
    // Moving around afterwards isn't an edit.
    app.view_mut().unwrap().zoom = 0.5;
    assert!(!app.session.active().unwrap().is_dirty());
    // Reopened: an open file would only come to the front (#3455).
    app.run("file.close", json!({})).unwrap();
    io::open_path(&mut app, &path).unwrap();
    let v = *app.view().unwrap();
    assert_eq!((v.zoom, v.center, v.rotation, v.fitted), (3.0, Point::new(70.0, 40.0), 30.0, true));
    // A document without a saved view is fitted on first display.
    app.run("file.new", json!({})).unwrap();
    assert!(!app.view().unwrap().fitted);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_saved_ai_file_reopens_on_the_artboard_active_when_saved() {
    let d = dir("ai-artboard");
    let path = d.join("a.ai").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100, "artboards": 3})).unwrap();
    app.sync_views();
    app.view_mut().unwrap().artboard = 1;
    app.run("file.saveAs", json!({"path": path})).unwrap();
    app.run("file.close", json!({})).unwrap();
    let r = io::open_path(&mut app, &path).unwrap();
    assert_eq!(r["restored"], json!(true), "{r}");
    assert_eq!(app.view().map(|v| v.artboard), Some(1), "{r}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn native_saves_stream_into_the_file() {
    let d = dir("stream");
    let streamed = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let log = streamed.clone();
    let mut app = app();
    app.services.stream_shared = Some(std::sync::Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        log.lock().unwrap().push(p.to_string());
        let mut f = std::fs::File::create(p).map_err(|e| e.to_string())?;
        fill(&mut f).map_err(|e| e.to_string())
    }));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    rect(&mut app);
    let native = d.join("a.vectorcraft").to_string_lossy().to_string();
    let r = app.run("file.saveAs", json!({"path": native, "compress": true})).unwrap();
    let bytes = std::fs::read(&native).unwrap();
    assert_eq!(r["bytes"], bytes.len(), "{r}");
    assert!(vectorcraft_format::is_compressed(&bytes));
    assert_eq!(vectorcraft_format::load(&bytes).unwrap().node_count(), objects(&app));
    assert!(!app.session.doc().unwrap().is_dirty(), "the file is the document's own");
    assert_eq!(*streamed.lock().unwrap(), [native]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn acknowledging_import_loss_does_not_overwrite_the_source_with_another_drawing() {
    let d = dir("lossy-drawing-switch");
    let path = d.join("source.vectorcraft").to_string_lossy().to_string();
    let mut app = app();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("file.saveAs", json!({"path": path})).unwrap();
    let saved = std::fs::read(&path).unwrap();
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(path.clone());
    st.import_losses = vec!["hidden type".into()];
    rect(&mut app);

    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    rect(&mut app);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let params = json!({"path": path, "options": {"compress": true}});
    assert_eq!(app.run("file.saveAs", params.clone()).unwrap()["pending"], confirm::KIND);
    app.run("document.activate", json!({"index": 1})).unwrap();
    answer_top(&mut app, true);
    crate::background::wait_all(&mut app);
    let after_switch = std::fs::read(&path).unwrap();

    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("file.saveAs", params).unwrap();
    answer_top(&mut app, true);
    crate::background::wait_all(&mut app);
    let after_original = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(d);
    assert!(after_switch == saved, "drawing B must never overwrite A's file");
    assert!(after_original != saved, "approval in drawing A must still save A");
}
