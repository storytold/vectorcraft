//! Native exports that use the host's streaming writer.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_testkit::TempDir;

use super::background::{Gate, threaded};
use super::picks::{answer_replace, open_dialogs, poll, scripted};
use crate::background::SharedStreamFn;
use crate::{Services, VectorcraftApp, background, io};

/// An app with two rectangles, the second one selected, whose writers of whole files fail and whose
/// native files go through `stream`.
fn app(stream: SharedStreamFn) -> VectorcraftApp {
    let whole = |p: &str, _: &[u8]| Err(format!("{p} was held whole"));
    let services = Services { write: Some(Box::new(whole)), write_shared: Some(Arc::new(whole)), stream_shared: Some(stream), ..Services::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    for x in [10, 50] {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
    }
    app
}

/// The engine's streamed writer, as the desktop host gives it.
fn to_disk() -> SharedStreamFn {
    Arc::new(|p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        fileio::write_file_with(p, fill).map_err(|e| e.to_string())
    })
}

/// How many objects the native file at `path` holds.
fn objects_in(path: &str) -> usize {
    let doc = vectorcraft_format::load(&std::fs::read(path).unwrap()).unwrap();
    let mut objects = 0;
    doc.walk(|n| objects += usize::from(!n.is_layer()));
    objects
}

#[test]
fn a_native_export_uses_the_streaming_writer() {
    let cases = [
        ("file.exportAs", json!({"format": "vectorcraft"}), "document.export", 2),
        ("file.exportAs", json!({"format": "template"}), "document.export", 2),
        ("file.exportAs", json!({"format": "vectorcraft", "exportSelection": true}), "document.exportSelection", 1),
        ("document.exportSelection", json!({"format": "vectorcraft"}), "document.exportSelection", 1),
        ("document.exportSelection", json!({}), "document.exportSelection", 1),
    ];
    for in_background in [false, true] {
        for (id, params, step, objects) in &cases {
            let case = format!("{id} {params}, in the background: {in_background}");
            let dir = TempDir::new("native-exports");
            let ext = if params["format"] == "template" { "vctemplate" } else { "vectorcraft" };
            let path = dir.join(format!("Art.{ext}")).to_string_lossy().into_owned();
            let mut app = app(to_disk());
            app.session.prefs.background_export = in_background;
            let mut params = params.clone();
            params["path"] = json!(path);
            app.run(id, params).unwrap_or_else(|e| panic!("{case}: {e}"));
            background::wait_all(&mut app);
            assert!(app.ui.status.ends_with(&path), "{case}: {}", app.ui.status);
            assert_eq!(objects_in(&path), *objects, "{case}");
            let (recorded, with) = app.session.journal.last().expect("the export is a step");
            assert_eq!((recorded.as_str(), with["path"].as_str()), (*step, Some(path.as_str())), "{case}");
        }
    }
}

/// The notes on the options come with a native selection's file as they do with any other format.
#[test]
fn a_native_selection_export_names_the_options_it_does_not_read() {
    let dir = TempDir::new("native-exports-notes");
    let mut app = app(to_disk());
    let path = dir.join("Art.vectorcraft").to_string_lossy().into_owned();
    app.run("document.exportSelection", json!({"format": "vectorcraft", "path": path, "quality": 80})).unwrap();
    let (_, notes) = app.ui.status_notes.as_ref().expect("the export has a note");
    assert!(notes.iter().any(|note| note.contains("quality")), "{notes:?}");
}

/// Export Selection with a format encodes before asking for a path. The completed file can be
/// written after the document closes.
#[test]
fn a_native_selection_export_is_encoded_before_the_panel_and_written_after_it() {
    let dir = TempDir::new("native-exports-panel");
    let stream = to_disk();
    let mut app = app(Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        // A host can call the filler again. Both calls need to start at the beginning.
        fill(&mut std::io::sink()).map_err(|e| e.to_string())?;
        stream(p, fill)
    }));
    let picker = scripted(&mut app);
    let bad = json!({"format": "vectorcraft", "precision": 99});
    assert!(app.run("document.exportSelection", bad).is_err_and(|e| e.contains("precision")));
    // An infinite canvas needs a newer version than 5.
    app.run("document.setup", json!({"canvas": "infinite"})).unwrap();
    let old = json!({"format": "vectorcraft", "version": 5});
    assert!(app.run("document.exportSelection", old).is_err_and(|e| e.contains("infinite canvas")));
    assert!(picker.requests().is_empty(), "a refused option opens no save panel");

    let asked = app.run("document.exportSelection", json!({"format": "vectorcraft"})).unwrap();
    assert_eq!(asked, json!({"pending": "fileDialog"}));
    assert!(app.session.close_document(0));
    let path = dir.join("Art.vectorcraft").to_string_lossy().into_owned();
    picker.answer_saved(&path, None);
    let ctx = app.ui_ctx.clone().expect("a window context");
    poll(&mut app, &ctx);
    assert!(std::path::Path::new(&path).exists(), "nothing was written: {}", app.ui.status);
    assert_eq!(objects_in(&path), 1);
    assert!(picker.written().is_empty(), "the export used the whole-file writer");
}

/// With a known path, Export Selection encodes into that file's writer. An option the encoder refuses
/// fails the writer, which keeps the file, and no dialog says that the file can't be saved.
#[test]
fn a_native_selection_export_to_a_known_path_is_encoded_into_its_writer() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = TempDir::new("native-exports-known");
    let path = dir.join("Art.vectorcraft").to_string_lossy().into_owned();
    std::fs::write(&path, b"before").unwrap();
    let (stream, writers) = (to_disk(), Arc::new(AtomicUsize::new(0)));
    let count = writers.clone();
    let mut app = app(Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        count.fetch_add(1, Ordering::Relaxed);
        stream(p, fill)
    }));
    // An infinite canvas needs a newer version than 5.
    app.run("document.setup", json!({"canvas": "infinite"})).unwrap();
    let steps = app.session.journal.len();
    let old = json!({"format": "vectorcraft", "version": 5, "path": path});
    assert!(app.run("document.exportSelection", old).is_err_and(|e| e.contains("infinite canvas")));
    assert_eq!(writers.load(Ordering::Relaxed), 1, "the encoder ran before the file's writer was open");
    assert_eq!(std::fs::read(&path).unwrap(), b"before");
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 1, "a temporary file was left behind");
    assert!(crate::dialogs::confirm::open_message(&app).is_none(), "the refused option was reported as a failed save");
    assert_eq!(app.session.journal.len(), steps, "an export that wrote nothing is no step");

    app.run("document.exportSelection", json!({"format": "vectorcraft", "path": path})).unwrap();
    assert_eq!(objects_in(&path), 1, "{}", app.ui.status);
}

/// A link whose file is removed, and which comes to name another missing file while the export is
/// written, fails the export and creates neither file, also when the export is copied from a temporary
/// file.
#[cfg(unix)]
#[test]
fn a_native_export_through_a_link_changed_to_a_missing_file_creates_no_file() {
    use std::os::unix::fs::symlink;

    for way in ["file.exportAs", "document.exportSelection", "copied"] {
        let dir = TempDir::new("native-exports-link");
        let (first, link) = (dir.join("first.vectorcraft"), dir.join("Art.vectorcraft"));
        std::fs::write(&first, b"first").unwrap();
        symlink("first.vectorcraft", &link).unwrap();
        let path = link.to_string_lossy().into_owned();
        let stream = to_disk();
        let mut app = app(Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
            stream(p, &mut |w| {
                fill(w)?;
                std::fs::remove_file(&first)?;
                std::fs::remove_file(&link)?;
                symlink("absent.vectorcraft", &link)
            })
        }));
        app.session.prefs.background_export = false;
        let written = if way == "copied" {
            let mut batch = io::export::OutputBatch::streaming(app.services.stream_shared.clone().unwrap());
            batch.push_with(&path, |w| w.write_all(b"staged art").map_err(|e| e.to_string())).unwrap();
            let asking = io::save::ReplaceAsk::new(&mut app, &path);
            batch.write(&mut app, asking, Box::new(|_: &mut VectorcraftApp| Ok(Value::Null)))
        } else {
            app.run(way, json!({"format": "vectorcraft", "path": path}))
        };
        assert!(written.as_ref().is_err_and(|e| e.contains("the link changed")), "{way}: {written:?}");
        let left: Vec<_> = std::fs::read_dir(&*dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(left, ["Art.vectorcraft"], "{way}: only the link is left");
    }
}

/// A native export asks about a file that only its writer finds, with no error beside the question.
/// Cancel keeps that file, and OK replaces it.
#[test]
fn a_native_export_asks_about_a_file_that_only_its_writer_finds() {
    let other = b"another program's file";
    for id in ["file.exportAs", "document.exportSelection"] {
        for proceed in [false, true] {
            let case = format!("{id}, proceed: {proceed}");
            let dir = TempDir::new("native-exports-late");
            let path = dir.join("Art.vectorcraft").to_string_lossy().into_owned();
            let stream = to_disk();
            let mut app = app(Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
                if !std::path::Path::new(p).exists() {
                    std::fs::write(p, other).unwrap();
                }
                stream(p, fill)
            }));
            app.session.prefs.background_export = false;
            app.services.write_new = Some(crate::testing::new_file_writer());
            app.services.write = Some(Box::new(|p: &str, b: &[u8]| fileio::write_file_with(p, &mut |w| w.write_all(b)).map_err(|e| e.to_string())));
            fileio::expect_new(&path);
            app.run(id, json!({"format": "vectorcraft", "path": path})).unwrap_or_else(|e| panic!("{case}: {e}"));
            assert_eq!(open_dialogs(&app).len(), 1, "{case}: only the question is open");
            assert_eq!(std::fs::read(&path).unwrap(), other, "{case}: nothing replaces it while it asks");
            answer_replace(&mut app, proceed);
            assert!(!app.any_dialog_open(), "{case}: the answer asks nothing more");
            assert_eq!(std::fs::read(&path).unwrap() != other, proceed, "{case}");
            if proceed {
                assert!(objects_in(&path) > 0, "{case}");
            }
            fileio::settle_new(&path);
        }
    }
}

#[test]
fn a_native_export_that_fails_to_write_is_reported() {
    for (id, params) in [("file.exportAs", json!({"exportSelection": true})), ("document.exportSelection", json!({}))] {
        let mut app = app(Arc::new(|p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
            fill(&mut Vec::new()).map_err(|e| e.to_string())?;
            Err(format!("{p}: disk full"))
        }));
        app.session.prefs.background_export = false;
        let mut params: Value = params;
        params["path"] = json!("/out/Art.vectorcraft");
        assert!(app.run(id, params).is_err_and(|e| e.contains("disk full")), "{id}");
        let (_, detail) = crate::dialogs::confirm::open_message(&app).expect("the failure is shown");
        assert!(detail.contains("disk full"), "{id}: {detail}");
    }
}

/// A Cancel that comes while the host still flushes the streamed file ends the export as canceled.
#[test]
fn a_cancel_after_a_native_export_is_filled_cancels_it() {
    let (gate, filled) = (Gate::default(), Gate::default());
    let (g, f) = (gate.clone(), filled.clone());
    let mut app = app(Arc::new(move |_: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        fill(&mut Vec::new()).map_err(|e| e.to_string())?;
        f.open();
        g.wait();
        // The atomic writer's last check before the file is put in place.
        vectorcraft_engine::cancel::check().map_err(|e| e.to_string())
    }));
    threaded(&mut app);
    app.session.prefs.background_export = true;
    let r = app.run("file.exportAs", json!({"path": "/out/Art.vectorcraft"})).unwrap();
    assert_eq!(r["background"], true, "{r}");
    filled.wait();
    assert_eq!(app.run("file.cancelExport", json!({})).unwrap()["cancelled"], 1);
    gate.open();
    background::wait_all(&mut app);
    assert!(app.told.0.is_empty(), "no error is shown");
    assert_eq!(app.ui.status, io::export::EXPORT_CANCELLED);
}
