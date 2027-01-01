//! Exports whose files would replace the file the document was opened from, when opening it left
//! things out: the question about replacing files says what is lost, and only its OK writes. An export
//! with a read-only file among its files is refused.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_engine::{EngineError, READ_ONLY_LOCATION, Session};
use vectorcraft_testkit::TempDir;

use super::picks::{answer_dialog, answer_replace, open_dialogs, poll, scripted};
use crate::dialogs::confirm::{open_question, open_replace_files, open_replace_note};
use crate::io::export::{OutputBatch, stage_joint_assets};
use crate::io::export_files;
use crate::io::save::ReplaceAsk;
use crate::{Services, VectorcraftApp};

/// The Asset Export panel's export of picture and 3D assets at once.
const JOINT: &str = "joint";

/// An app that writes real files, on the background thread when `background`, with a document of
/// two artboards: a star, collected as a picture asset, and an extruded box, collected as a 3D
/// asset.
fn app(background: bool) -> VectorcraftApp {
    let write = |p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string());
    let services = Services {
        write: Some(Box::new(write)),
        write_new: Some(crate::testing::new_file_writer()),
        write_shared: background.then(|| Arc::new(write) as crate::background::SharedWriteFn),
        exists: Some(Arc::new(|p: &str| Path::new(p).exists())),
        ..Services::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.session.prefs.background_export = background;
    let mut run = |id: &str, p: Value| app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"));
    run("file.new", json!({"width": 200, "height": 100, "artboards": 2}));
    run("paint.setStroke", json!({"none": true}));
    let star = run("shape.star", json!({"cx": 50, "cy": 50, "radius1": 30, "radius2": 15}))["id"].clone();
    run("assets.add", json!({"ids": [star], "name": "Star"}));
    let solid = run("shape.rectangle", json!({"x": 120, "y": 20, "width": 40, "height": 30}))["id"].clone();
    run("select.set", json!({"ids": [solid]}));
    run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}}));
    run("layer.setProps", json!({"id": solid, "name": "Box"}));
    run("assets.add3D", json!({"ids": [solid]}));
    app
}

/// Starts the export `id`.
fn start(app: &mut VectorcraftApp, id: &str, p: &Value) -> Result<(), String> {
    match id {
        JOINT => stage_joint_assets(app, p.clone(), ("assets.export", p.clone())).and_then(|staged| {
            let asking = ReplaceAsk::new(app, "");
            staged.write(app, asking)
        }),
        "assets.export" | "assets.export3D" => export_files(app, id, p.clone()).map(drop),
        _ => app.run(id, p.clone()).map(drop),
    }
}

/// Runs the export `id` to its end: its files are written, or it asks.
fn export(app: &mut VectorcraftApp, id: &str, p: &Value) {
    start(app, id, p).unwrap_or_else(|e| panic!("{id} {p}: {e}"));
    crate::background::wait_all(app);
}

/// As if opening the document from `source` had left out its hidden layers.
fn opened_with_losses(app: &mut VectorcraftApp, source: &Path) {
    let st = app.session.doc_mut().unwrap();
    st.imported_from = Some(source.to_string_lossy().into_owned());
    st.import_losses = vec!["hidden layers".into()];
}

/// The files under `dir`, sorted.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { found.extend(files_under(&path)) } else { found.push(path) }
    }
    found.sort();
    found
}

/// Whether the question about replacing files is open and names `file` alone.
fn asks_about(app: &VectorcraftApp, file: &Path) -> bool {
    open_replace_files(app).is_some_and(|files| files.iter().map(Path::new).eq([file]))
}

/// Whether the open question says that replacing `file` loses the hidden layers.
fn names_the_loss(app: &VectorcraftApp, file: &Path) -> bool {
    let note = open_replace_note(app).expect("the question is open");
    let name = file.file_name().unwrap().to_string_lossy();
    note.contains("hidden layers") && note.contains(&format!("“{name}”"))
}

#[test]
fn replacing_a_file_opened_with_losses_asks_with_what_is_lost() {
    let rows = json!([{"format": "png", "scale": "1x", "suffix": ""}]);
    let cases = [
        ("file.exportForScreens", json!({"formats": rows}), None),
        ("file.exportForScreens", json!({"formats": rows, "zip": true}), None),
        ("assets.export", json!({"formats": rows}), None),
        ("assets.export3D", json!({}), None),
        (JOINT, json!({}), None),
        ("css.exportFile", json!({"scope": "all", "rasterize": true}), Some("a.css")),
        ("file.saveForWeb", json!({"format": "png24", "output": "html"}), Some("page.html")),
        ("file.exportAs", json!({"format": "png", "useArtboards": true}), Some("Art.png")),
    ];
    for background in [false, true] {
        for (id, p, file) in &cases {
            let case = format!("{id} {p}, in the background: {background}");
            let dir = TempDir::new("lossy-exports-ui");
            let out = dir.join("out");
            std::fs::create_dir(&out).unwrap();
            let mut p = p.clone();
            match file {
                Some(file) => p["path"] = json!(out.join(file).to_string_lossy()),
                None => p["folder"] = json!(out.to_string_lossy().replace('\\', "/")),
            }
            let mut app = app(background);
            export(&mut app, id, &p);
            let files = files_under(&out);
            let source = files.last().unwrap_or_else(|| panic!("{case}: {}", app.ui.status)).clone();

            // Only `source` is there. Replacing it asks; what it asks says nothing of a loss while
            // the document was opened from another file.
            let there = |bytes: &[u8]| {
                std::fs::remove_dir_all(&out).unwrap();
                std::fs::create_dir_all(source.parent().unwrap()).unwrap();
                std::fs::write(&source, bytes).unwrap();
            };
            there(b"other art");
            opened_with_losses(&mut app, &dir.join("elsewhere.eps"));
            export(&mut app, id, &p);
            assert!(asks_about(&app, &source), "{case}: {:?}", open_replace_files(&app));
            assert!(!names_the_loss(&app, &source), "{case}");
            answer_replace(&mut app, false);

            there(b"the original");
            opened_with_losses(&mut app, &source);
            for proceed in [false, true] {
                export(&mut app, id, &p);
                assert!(asks_about(&app, &source), "{case}: {:?}", open_replace_files(&app));
                assert!(names_the_loss(&app, &source), "{case}: {:?}", open_replace_note(&app));
                assert_eq!(files_under(&out), [source.as_path()], "{case}: nothing is written while it asks");
                answer_replace(&mut app, proceed);
                crate::background::wait_all(&mut app);
                let kept = std::fs::read(&source).unwrap() == b"the original";
                assert_eq!(kept, !proceed, "{case}, OK: {proceed}: {}", app.ui.status);
                assert!(open_replace_files(&app).is_none(), "{case}: asked once");
            }
            assert_eq!(files_under(&out), files, "{case}: OK writes every file");
        }
    }
}

/// The refusal to replace the document's own file through a link with a name of another format.
const REPLACES_DRAWING: &str = "would replace the drawing with another format";

/// Runs `id` with `p` → the error of the command, or of the work it left to the background.
fn refusal(app: &mut VectorcraftApp, id: &str, p: &Value) -> String {
    let error = start(app, id, p).err().unwrap_or_default();
    crate::background::wait_all(app);
    if error.is_empty() { app.ui.status.clone() } else { error }
}

/// An export of one file, and one of several files with a read-only file among them, is refused before it writes
/// anything and without the question about replacing files.
#[test]
fn an_export_refuses_a_read_only_file_without_asking() {
    let rows = json!([{"format": "png", "scale": "1x", "suffix": ""}]);
    let cases = [
        ("file.exportAs", json!({"format": "png"}), Some("Art.png")),
        ("file.exportAs", json!({"format": "png", "useArtboards": true}), Some("Art.png")),
        ("file.exportForScreens", json!({"formats": rows, "artboards": [1]}), None),
        ("file.exportForScreens", json!({"formats": rows}), None),
        ("assets.export3D", json!({}), None),
        (JOINT, json!({}), None),
        ("file.saveForWeb", json!({"format": "png24", "output": "html"}), Some("page.html")),
    ];
    for background in [false, true] {
        for (id, p, file) in &cases {
            let case = format!("{id} {p}, in the background: {background}");
            let dir = TempDir::new("read-only-exports-ui");
            let out = dir.join("out");
            std::fs::create_dir(&out).unwrap();
            let mut p = p.clone();
            match file {
                Some(file) => p["path"] = json!(out.join(file).to_string_lossy()),
                None => p["folder"] = json!(out.to_string_lossy().replace('\\', "/")),
            }
            let mut app = app(background);
            export(&mut app, id, &p);
            let files = files_under(&out);
            let kept = files.last().unwrap_or_else(|| panic!("{case}: {}", app.ui.status)).clone();

            // Only `kept` is there.
            std::fs::remove_dir_all(&out).unwrap();
            std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
            std::fs::write(&kept, b"kept").unwrap();
            let writable = std::fs::metadata(&kept).unwrap().permissions();
            let mut read_only = writable.clone();
            read_only.set_readonly(true);
            std::fs::set_permissions(&kept, read_only).unwrap();
            let error = refusal(&mut app, id, &p);
            std::fs::set_permissions(&kept, writable).unwrap();
            let name = kept.file_name().unwrap().to_string_lossy();
            assert!(error.contains(READ_ONLY_LOCATION) && error.contains(&*name), "{case}: {error}");
            assert!(open_replace_files(&app).is_none() && open_question(&app).is_none(), "{case}");
            assert_eq!(files_under(&out), [kept.as_path()], "{case}: nothing is written before the check");
            assert_eq!(std::fs::read(&kept).unwrap(), b"kept", "{case}");
        }
    }
}

/// Puts a read-only file at `path`.
fn put_read_only(path: &Path) -> std::io::Result<()> {
    std::fs::write(path, b"kept")?;
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions)
}

/// A save or an export to a name that was free when it was picked is refused when a read-only file is there by the
/// time of the write, or comes once the writing has started (`late`). Nothing asks whether to replace that file.
#[test]
fn a_picked_name_with_a_read_only_file_by_now_is_refused_without_asking() {
    let cases = [
        ("file.exportAs", "Art.vectorcraft", false),
        ("file.exportAs", "Art.vectorcraft", true),
        ("file.saveAs", "Art.vectorcraft", false),
        ("file.saveAs", "Art.svg", false),
    ];
    for background in [false, true] {
        for (id, name, late) in cases {
            let case = format!("{id} {name}, late: {late}, in the background: {background}");
            let dir = TempDir::new("read-only-picked");
            let target = dir.join(name);
            let path = target.to_string_lossy().into_owned();
            let mut app = app(background);
            app.session.prefs.background_save = background;
            let comes = target.clone();
            app.services.stream_shared = Some(Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
                if late && !comes.exists() {
                    put_read_only(&comes).map_err(|e| e.to_string())?;
                }
                vectorcraft_engine::cmd::fileio::write_file_with(p, fill).map_err(|e| e.to_string())
            }));
            vectorcraft_engine::cmd::fileio::expect_new(&path);
            if !late {
                put_read_only(&target).unwrap();
            }
            let p = if id == "file.exportAs" { json!({"format": "vectorcraft", "path": path}) } else { json!({"path": path, "options": {}}) };
            let error = refusal(&mut app, id, &p);
            let (asked, kept) = (open_replace_files(&app), std::fs::read(&target).unwrap());
            let read_only = std::fs::metadata(&target).unwrap().permissions().readonly();
            let refused = vectorcraft_engine::cmd::fileio::refuse_read_only(&path);
            // The folder is removed with its files, which have to be writable on Windows.
            let writable = dir.join("writable");
            std::fs::write(&writable, b"").unwrap();
            std::fs::set_permissions(&target, std::fs::metadata(&writable).unwrap().permissions()).unwrap();
            vectorcraft_engine::cmd::fileio::settle_new(&path);
            let Err(EngineError::ReadOnlyLocation(reason)) = refused else { panic!("{case}: {refused:?}") };
            assert_eq!(asked, None, "{case}");
            assert!(error.contains(&reason), "{case}: {error}");
            assert!(read_only && kept == b"kept", "{case}: the file stays as it is");
        }
    }
}

/// A file of an export that is a link to the open drawing under a name of another format is
/// refused before anything is written, without a question, also when the loss is acknowledged.
#[test]
fn an_export_refuses_a_link_to_the_open_drawing_without_asking() {
    for background in [false, true] {
        for (id, name) in [("file.exportAs", "Art.png"), ("file.export.pdf", "Art.pdf")] {
            let dir = TempDir::new("exports-drawing");
            let (out, drawing) = (dir.join("out"), dir.join("drawing.svg"));
            std::fs::create_dir(&out).unwrap();
            std::fs::write(&drawing, b"the original").unwrap();
            let mut p = json!({"path": out.join(name).to_string_lossy()});
            if id == "file.exportAs" {
                p["useArtboards"] = json!(true);
            }
            let mut app = app(background);
            export(&mut app, id, &p);
            let files = files_under(&out);
            let link = files.last().expect("the export wrote a file");
            files.iter().for_each(|file| std::fs::remove_file(file).unwrap());
            std::fs::hard_link(&drawing, link).unwrap();
            app.session.doc_mut().unwrap().imported_from = Some(drawing.to_string_lossy().into_owned());
            for acknowledged in [false, true] {
                p["acknowledgeLoss"] = json!(acknowledged);
                let error = refusal(&mut app, id, &p);
                let case = format!("{id}, background: {background}, acknowledged: {acknowledged}");
                assert!(error.contains(REPLACES_DRAWING), "{case}: {error}");
                assert!(open_replace_files(&app).is_none() && open_question(&app).is_none(), "{case}");
                assert_eq!(files_under(&out), [link.as_path()], "{case}: nothing is written before the check");
                assert_eq!(std::fs::read(&drawing).unwrap(), b"the original", "{case}");
            }
        }
    }
}

/// A native file whose path comes to lead to the open drawing while it is written doesn't replace it.
#[test]
fn a_native_export_refuses_a_late_link_to_the_open_drawing() {
    for at_start in [true, false] {
        let dir = TempDir::new("exports-drawing-streamed");
        let (drawing, target) = (dir.join("drawing.svg"), dir.join("Art.vectorcraft"));
        std::fs::write(&drawing, b"the original").unwrap();
        let mut app = app(false);
        app.session.doc_mut().unwrap().imported_from = Some(drawing.to_string_lossy().into_owned());
        streaming_over(&mut app, &drawing, &target, at_start);
        let error = refusal(&mut app, "file.exportAs", &json!({"format": "vectorcraft", "path": target.to_string_lossy()}));
        assert!(error.contains(REPLACES_DRAWING), "at the start: {at_start}: {error}");
        assert_eq!(std::fs::read(&target).unwrap(), b"the original", "at the start: {at_start}");
    }
}

/// A staged native export checks the drawing again when the replacement answer writes it.
#[test]
fn a_staged_native_export_refuses_a_link_to_the_open_drawing_after_consent() {
    const ORIGINAL: &[u8] = b"the original";

    let dir = TempDir::new("exports-drawing-staged");
    let (drawing, source, target) = (dir.join("drawing.svg"), dir.join("source.eps"), dir.join("Art.vectorcraft"));
    std::fs::write(&drawing, ORIGINAL).unwrap();
    std::fs::write(&source, ORIGINAL).unwrap();
    let mut app = app(false);
    let st = app.session.doc_mut().unwrap();
    st.path = Some(drawing.to_string_lossy().into_owned());
    st.format = "svg";
    opened_with_losses(&mut app, &source);

    streaming_over(&mut app, &source, &target, true);
    export(&mut app, "file.exportAs", &json!({"format": "vectorcraft", "path": target}));
    assert!(asks_about(&app, &target) && names_the_loss(&app, &target));
    std::fs::remove_file(&target).unwrap();
    std::fs::hard_link(&drawing, &target).unwrap();
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    assert!(app.ui.status.contains(REPLACES_DRAWING), "{}", app.ui.status);
    assert!(open_replace_files(&app).is_none());
    assert_eq!(std::fs::read(&drawing).unwrap(), ORIGINAL);
    assert_eq!(std::fs::read(&target).unwrap(), ORIGINAL);
}

/// The question about several files the document was read from says what replacing each one loses.
#[test]
fn replacing_two_files_read_with_losses_says_what_each_loses() {
    let dir = TempDir::new("lossy-exports-two");
    let out = dir.join("out");
    std::fs::create_dir(&out).unwrap();
    let p = json!({"format": "png", "useArtboards": true, "path": out.join("Art.png").to_string_lossy()});
    let mut app = app(false);
    export(&mut app, "file.exportAs", &p);
    let files = files_under(&out);
    let [first, second] = files.as_slice() else { panic!("a file per artboard: {files:?}") };
    for file in &files {
        std::fs::write(file, b"the original").unwrap();
    }
    opened_with_losses(&mut app, first);
    app.session.doc_mut().unwrap().other_losses =
        serde_json::from_value(json!({"files": [{"file": second.to_string_lossy(), "losses": ["hidden type"]}]})).unwrap();

    export(&mut app, "file.exportAs", &p);
    let asked = open_replace_files(&app).expect("the export asks");
    assert_eq!(asked.len(), 2, "{asked:?}");
    let note = open_replace_note(&app).expect("the question is open");
    let lines: Vec<&str> = note.lines().collect();
    assert_eq!(lines.len(), 2, "{note}");
    for (file, loss) in [(first, "hidden layers"), (second, "hidden type")] {
        let name = format!("“{}”", file.file_name().unwrap().to_string_lossy());
        assert!(lines.iter().any(|line| line.contains(&name) && line.contains(loss)), "{name}: {note}");
        assert_eq!(std::fs::read(file).unwrap(), b"the original", "{name}: nothing is written while it asks");
    }
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    assert!(open_replace_files(&app).is_none(), "asked once");
    for file in &files {
        assert_ne!(std::fs::read(file).unwrap(), b"the original", "{}: {}", file.display(), app.ui.status);
    }
}

/// The OK about the path of an export doesn't answer for a file per artboard beside it, which the
/// document was read from too: that one is asked about next, with what it loses.
#[test]
fn the_answer_about_the_path_of_an_export_does_not_cover_its_other_files() {
    let dir = TempDir::new("lossy-exports-beside");
    let out = dir.join("out");
    std::fs::create_dir(&out).unwrap();
    let path = out.join("Art.png");
    let p = json!({"format": "png", "useArtboards": true, "path": path.to_string_lossy()});
    let mut app = app(false);
    export(&mut app, "file.exportAs", &p);
    let files = files_under(&out);
    let sibling = files.iter().find(|file| **file != path).unwrap_or_else(|| panic!("a file per artboard: {files:?}")).clone();
    std::fs::write(&path, b"the original").unwrap();
    std::fs::write(&sibling, b"the original").unwrap();
    opened_with_losses(&mut app, &path);
    app.session.doc_mut().unwrap().other_losses =
        serde_json::from_value(json!({"files": [{"file": sibling.to_string_lossy(), "losses": ["hidden type"]}]})).unwrap();

    export(&mut app, "file.exportAs", &p);
    let (_, detail, _) = open_question(&app).expect("the export asks about its path");
    assert!(detail.contains("hidden layers"), "{detail}");
    let id = open_dialogs(&app).pop().map(|d| d.id).expect("the question is open");
    answer_dialog(&mut app, id, &[], true);
    crate::background::wait_all(&mut app);
    let note = open_replace_note(&app).expect("the export asks about the other file");
    let name = sibling.file_name().unwrap().to_string_lossy();
    assert!(note.contains("hidden type") && note.contains(&format!("“{name}”")), "{note}");
    assert_eq!(std::fs::read(&sibling).unwrap(), b"the original");
}

/// OK of a question about another file doesn't allow the loss: when the path has come to lead to
/// the source file by then, the export asks again and says what is lost.
#[test]
fn a_file_that_became_the_source_while_asked_about_asks_again() {
    let cases = [
        ("file.exportForScreens", json!({"formats": [{"format": "svg"}]}), None),
        (JOINT, json!({}), None),
        ("css.exportFile", json!({"scope": "all", "rasterize": true}), Some("a.css")),
        ("file.exportAs", json!({"format": "png", "useArtboards": true}), Some("Art.png")),
    ];
    for (id, mut p, file) in cases {
        let dir = TempDir::new("lossy-exports-late");
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        match file {
            Some(file) => p["path"] = json!(out.join(file).to_string_lossy()),
            None => p["folder"] = json!(out.to_string_lossy().replace('\\', "/")),
        }
        let mut app = app(false);
        export(&mut app, id, &p);
        let there = files_under(&out).pop().unwrap_or_else(|| panic!("{id}: {}", app.ui.status));
        let source = dir.join("source.eps");
        std::fs::write(&source, b"the original").unwrap();
        opened_with_losses(&mut app, &source);
        export(&mut app, id, &p);
        assert!(!names_the_loss(&app, &there), "{id}");
        std::fs::remove_file(&there).unwrap();
        std::fs::hard_link(&source, &there).unwrap();
        answer_replace(&mut app, true);
        assert!(names_the_loss(&app, &there), "{id}: {:?}", open_replace_note(&app));
        assert_eq!(std::fs::read(&there).unwrap(), b"the original", "{id}");
        answer_replace(&mut app, true);
        assert!(open_replace_files(&app).is_none(), "{id}: {:?}", open_replace_files(&app));
        assert_ne!(std::fs::read(&there).unwrap(), b"the original", "{id}: {}", app.ui.status);
    }
}

/// A file per artboard that comes to lead to the source file while the ones before it are written is
/// asked about when its turn comes: Cancel keeps it, and OK writes the files that are left.
#[test]
fn an_artboard_file_that_became_the_source_while_writing_asks_first() {
    for background in [false, true] {
        let dir = TempDir::new("lossy-exports-artboards");
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        let p = json!({"format": "png", "useArtboards": true, "path": out.join("Art.png").to_string_lossy()});
        let mut app = app(background);
        export(&mut app, "file.exportAs", &p);
        let files = files_under(&out);
        let [first, second] = files.as_slice() else { panic!("a file per artboard: {files:?}") };
        let source = dir.join("source.eps");
        std::fs::write(&source, b"the original").unwrap();
        opened_with_losses(&mut app, &source);

        // Writing the first file makes the second a link to the source.
        let (at, link, original) = (first.clone(), second.clone(), source.clone());
        let write = move |p: &str, b: &[u8]| {
            std::fs::write(p, b).map_err(|e| e.to_string())?;
            if Path::new(p) == at && !link.exists() { std::fs::hard_link(&original, &link).map_err(|e| e.to_string()) } else { Ok(()) }
        };
        app.services.write_shared = background.then(|| Arc::new(write.clone()) as crate::background::SharedWriteFn);
        app.services.write = Some(Box::new(write));
        for proceed in [false, true] {
            files.iter().for_each(|file| std::fs::remove_file(file).unwrap());
            app.status("");
            export(&mut app, "file.exportAs", &p);
            assert!(asks_about(&app, second) && names_the_loss(&app, second), "{:?}", open_replace_note(&app));
            assert!(open_replace_note(&app).is_some_and(|note| note.contains("already been exported")), "{:?}", open_replace_note(&app));
            assert!(first.exists());
            assert_eq!(std::fs::read(second).unwrap(), b"the original", "nothing is written over it while it asks");
            assert_eq!(app.ui.status, "", "it waits for the answer");
            std::fs::write(first, b"edited since").unwrap();
            answer_replace(&mut app, proceed);
            crate::background::wait_all(&mut app);
            assert!(open_replace_files(&app).is_none(), "asked once: {:?}", open_replace_files(&app));
            let kept = std::fs::read(second).unwrap() == b"the original";
            assert_eq!(kept, !proceed, "in the background: {background}, OK: {proceed}: {}", app.ui.status);
            assert_eq!(std::fs::read(first).unwrap(), b"edited since", "a file that was written is not written again");
            assert_eq!(app.ui.status == "Exported 2 files", proceed, "{}", app.ui.status);
        }
    }
}

/// A file that fails to write after the OK of that question is reported as any failed export is.
#[test]
fn a_failed_write_after_the_question_is_reported() {
    let dir = TempDir::new("lossy-exports-failed");
    let p = json!({"format": "png", "useArtboards": true, "path": dir.join("Art.png").to_string_lossy()});
    let mut app = app(false);
    export(&mut app, "file.exportAs", &p);
    let files = files_under(&dir);
    let [_, second] = files.as_slice() else { panic!("a file per artboard: {files:?}") };
    files.iter().for_each(|file| std::fs::remove_file(file).unwrap());
    let source = dir.join("source.eps");
    std::fs::write(&source, b"the original").unwrap();
    opened_with_losses(&mut app, &source);
    let (link, original) = (second.clone(), source.clone());
    app.services.write = Some(Box::new(move |p, b| {
        if Path::new(p) == link {
            return Err("the disk is full".into());
        }
        std::fs::hard_link(&original, &link).and_then(|()| std::fs::write(p, b)).map_err(|e| e.to_string())
    }));
    export(&mut app, "file.exportAs", &p);
    assert!(names_the_loss(&app, second), "{:?}", open_replace_note(&app));
    answer_replace(&mut app, true);
    let (_, detail) = crate::dialogs::confirm::open_message(&app).expect("the failure is shown");
    assert!(detail.contains("the disk is full"), "{detail}");
}

/// The file an export was asked to write comes to lead to the source while the export waits for the
/// one before it: the question that says what is lost is the only one.
#[test]
fn a_file_that_became_the_source_while_the_export_waited_asks_once() {
    let dir = TempDir::new("lossy-exports-waiting");
    let mut app = app(true);
    let (source, busy, target) = (dir.join("source.eps"), dir.join("Busy.png"), dir.join("Art.png"));
    std::fs::write(&source, b"the original").unwrap();
    opened_with_losses(&mut app, &source);
    let (resume, waiting) = std::sync::mpsc::channel::<()>();
    let (first, waiting) = (busy.clone(), std::sync::Mutex::new(waiting));
    app.services.write_shared = Some(Arc::new(move |p, b| {
        if Path::new(p) == first {
            waiting.lock().unwrap().recv().map_err(|e| e.to_string())?;
        }
        std::fs::write(p, b).map_err(|e| e.to_string())
    }));
    for path in [&busy, &target] {
        app.run("file.exportAs", json!({"format": "png", "path": path.to_string_lossy()})).unwrap();
    }
    std::fs::hard_link(&source, &target).unwrap();
    resume.send(()).unwrap();
    crate::background::wait_all(&mut app);
    assert!(asks_about(&app, &target) && names_the_loss(&app, &target), "{:?}", open_replace_note(&app));
    assert_eq!(std::fs::read(&target).unwrap(), b"the original");
    answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    assert!(crate::dialogs::confirm::open_question(&app).is_none() && open_replace_files(&app).is_none(), "{}", app.ui.status);
    assert_ne!(std::fs::read(&target).unwrap(), b"the original", "{}", app.ui.status);
}

/// Cancel while the first artboard's file is written ends the export: it doesn't write the second,
/// or ask about it when it leads to the source file by then.
#[test]
fn a_canceled_artboard_export_stops_before_the_next_file() {
    for linked in [false, true] {
        let dir = TempDir::new("lossy-exports-canceled");
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        let p = json!({"format": "png", "useArtboards": true, "path": out.join("Art.png").to_string_lossy()});
        let mut app = app(true);
        export(&mut app, "file.exportAs", &p);
        let files = files_under(&out);
        let [_, second] = files.as_slice() else { panic!("a file per artboard: {files:?}") };
        let source = dir.join("source.eps");
        std::fs::write(&source, b"the original").unwrap();
        opened_with_losses(&mut app, &source);
        files.iter().for_each(|file| std::fs::remove_file(file).unwrap());

        let (writing, started) = std::sync::mpsc::channel();
        let (resume, canceled) = std::sync::mpsc::channel::<()>();
        let (link, original, canceled) = (second.clone(), source.clone(), std::sync::Mutex::new(canceled));
        app.services.write_shared = Some(Arc::new(move |p, b| {
            std::fs::write(p, b).map_err(|e| e.to_string())?;
            if linked {
                std::fs::hard_link(&original, &link).map_err(|e| e.to_string())?;
            }
            // Closed once the test has let the first file go on.
            let _ = writing.send(());
            let _ = canceled.lock().unwrap().recv();
            Ok(())
        }));
        app.run("file.exportAs", p).unwrap();
        started.recv().expect("the first file is written");
        assert_eq!(crate::io::cancel_exports(&mut app)["cancelled"], 1);
        drop(resume);
        crate::background::wait_all(&mut app);
        assert!(open_replace_files(&app).is_none(), "{:?}", open_replace_files(&app));
        assert_eq!(app.ui.status, crate::io::EXPORT_CANCELLED);
        let left = std::fs::read(second).ok();
        assert_eq!(left, linked.then(|| b"the original".to_vec()), "the second file is not written");
    }
}

/// A request that acknowledges the loss is asked only about the other files that are there, and the
/// OK of that question writes the source file too.
#[test]
fn an_acknowledged_loss_stays_acknowledged_through_the_question() {
    for (id, mut p, file) in [
        ("file.exportForScreens", json!({"formats": [{"format": "svg"}]}), None),
        ("css.exportFile", json!({"scope": "all", "rasterize": true}), Some("a.css")),
        ("file.exportAs", json!({"format": "png", "useArtboards": true}), Some("Art.png")),
    ] {
        let dir = TempDir::new("lossy-exports-acknowledged");
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        match file {
            Some(file) => p["path"] = json!(out.join(file).to_string_lossy()),
            None => p["folder"] = json!(out.to_string_lossy().replace('\\', "/")),
        }
        let mut app = app(false);
        export(&mut app, id, &p);
        let source = files_under(&out).pop().unwrap_or_else(|| panic!("{id}: {}", app.ui.status));
        std::fs::write(&source, b"the original").unwrap();
        opened_with_losses(&mut app, &source);
        p["acknowledgeLoss"] = json!(true);
        export(&mut app, id, &p);
        assert!(!names_the_loss(&app, &source), "{id}");
        answer_replace(&mut app, true);
        assert!(open_replace_files(&app).is_none(), "{id}: {:?}", open_replace_note(&app));
        assert_ne!(std::fs::read(&source).unwrap(), b"the original", "{id}: {}", app.ui.status);
    }
}

/// An export that waits for an earlier job asks about the source file once its turn comes, and says what is lost unless
/// the request acknowledged that.
#[test]
fn an_export_that_waited_asks_about_the_source() {
    for (id, p) in [("document.exportForScreens", json!({"formats": [{"format": "svg"}]})), ("assets.export3D", json!({}))] {
        for acknowledged in [false, true] {
            let case = format!("{id}, acknowledged: {acknowledged}");
            let dir = TempDir::new("lossy-exports-waited");
            let out = dir.join("out");
            std::fs::create_dir(&out).unwrap();
            let mut p = p.clone();
            p["folder"] = json!(out.to_string_lossy().replace('\\', "/"));
            let mut app = app(true);
            super::background::threaded(&mut app);
            app.session.prefs.background_export = false;
            export(&mut app, id, &p);
            let source = files_under(&out).pop().unwrap_or_else(|| panic!("{case}: {}", app.ui.status));
            std::fs::write(&source, b"the original").unwrap();
            opened_with_losses(&mut app, &source);
            if acknowledged {
                p["acknowledgeLoss"] = json!(true);
            }

            let gate = super::background::Gate::default();
            let held = gate.clone();
            let work = move |_: crate::background::Writer| {
                held.wait();
                Ok(Value::Null)
            };
            crate::background::run(&mut app, true, "Working".into(), None, work, |_, r| r).unwrap();
            let r = export_files(&mut app, id, p).unwrap();
            assert_eq!(r["queued"], true, "{case}: {r}");
            assert!(open_replace_files(&app).is_none(), "{case}: it asks when its turn comes");
            gate.open();
            crate::background::wait_all(&mut app);
            assert!(open_replace_files(&app).is_some_and(|files| files.iter().any(|f| Path::new(f) == source)), "{case}");
            assert_eq!(names_the_loss(&app, &source), !acknowledged, "{case}: {:?}", open_replace_note(&app));
            assert_eq!(std::fs::read(&source).unwrap(), b"the original", "{case}: nothing is written while it asks");
            answer_replace(&mut app, true);
            crate::background::wait_all(&mut app);
            assert!(open_replace_files(&app).is_none(), "{case}: asked once");
            assert_ne!(std::fs::read(&source).unwrap(), b"the original", "{case}: {}", app.ui.status);
        }
    }
}

/// A host that can't say which files are there asks about the source file.
#[test]
fn a_host_without_a_file_check_asks_about_the_source() {
    for (id, p) in [
        ("css.exportFile", json!({"path": "a.css", "scope": "all"})),
        ("file.exportAs", json!({"path": "Art.png", "format": "png", "useArtboards": true})),
    ] {
        let dir = TempDir::new("lossy-exports-unchecked");
        let mut p = p;
        p["path"] = json!(dir.join(p["path"].as_str().unwrap()).to_string_lossy());
        let mut app = app(false);
        export(&mut app, id, &p);
        let source = files_under(&dir).pop().unwrap_or_else(|| panic!("{id}: {}", app.ui.status));
        std::fs::write(&source, b"the original").unwrap();
        app.services.exists = None;
        app.services.write_new = None;
        // An export elsewhere needs nothing of the host but its writer.
        opened_with_losses(&mut app, &dir.join("elsewhere.eps"));
        export(&mut app, id, &p);
        assert!(open_replace_files(&app).is_none(), "{id}: {:?}", open_replace_files(&app));
        assert_ne!(std::fs::read(&source).unwrap(), b"the original", "{id}: {}", app.ui.status);

        std::fs::write(&source, b"the original").unwrap();
        opened_with_losses(&mut app, &source);
        export(&mut app, id, &p);
        assert!(asks_about(&app, &source) && names_the_loss(&app, &source), "{id}: {:?}", open_replace_note(&app));
        assert_eq!(std::fs::read(&source).unwrap(), b"the original", "{id}");
        answer_replace(&mut app, true);
        assert_ne!(std::fs::read(&source).unwrap(), b"the original", "{id}: {}", app.ui.status);
    }
}

/// The save panel asks whether to replace the picked file without saying what that loses, so the
/// question comes after it.
#[test]
fn a_file_picked_in_the_save_panel_asks_with_what_is_lost() {
    for (id, p, name) in [("css.exportFile", json!({"scope": "all"}), "a.css"), ("file.saveForWeb", json!({"format": "png24"}), "a.png")] {
        let dir = TempDir::new("lossy-exports-picked");
        let source = dir.join(name);
        std::fs::write(&source, b"the original").unwrap();
        let mut app = app(false);
        let picker = scripted(&mut app);
        app.services.write = Some(Box::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
        app.services.exists = Some(Arc::new(|p: &str| Path::new(p).exists()));
        let pick = |app: &mut VectorcraftApp| {
            if id == "file.saveForWeb" {
                crate::dialogs::save_for_web::save(app, p.clone()).unwrap();
            } else {
                app.run(id, p.clone()).unwrap();
            }
            picker.answer_saved(&source.to_string_lossy(), None);
            let ctx = app.ui_ctx.clone().unwrap();
            poll(app, &ctx);
        };
        opened_with_losses(&mut app, &source);
        for proceed in [false, true] {
            pick(&mut app);
            assert!(asks_about(&app, &source) && names_the_loss(&app, &source), "{id}: {:?}", open_replace_note(&app));
            assert_eq!(std::fs::read(&source).unwrap(), b"the original", "{id}: nothing is written while it asks");
            answer_replace(&mut app, proceed);
            assert_eq!(std::fs::read(&source).unwrap() == b"the original", !proceed, "{id}, OK: {proceed}: {}", app.ui.status);
        }
        // The panel's answer is enough for a file that isn't the one opened.
        opened_with_losses(&mut app, &dir.join("elsewhere.eps"));
        std::fs::write(&source, b"other art").unwrap();
        pick(&mut app);
        assert!(open_replace_files(&app).is_none(), "{id}");
        assert_ne!(std::fs::read(&source).unwrap(), b"other art", "{id}: {}", app.ui.status);
    }
}

/// Makes `link` lead to `file` with the first write that finds nothing at `link`.
struct LinksFirst<'a> {
    inner: &'a mut dyn std::io::Write,
    file: &'a Path,
    link: &'a Path,
}

impl std::io::Write for LinksFirst<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if !self.link.exists() {
            std::fs::hard_link(self.file, self.link)?;
        }
        self.inner.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// `app` with a host that streams native files and whose writers of whole files fail, where `target`
/// comes to lead to `source` as the writing starts (`at_start`), or else with the first bytes.
fn streaming_over(app: &mut VectorcraftApp, source: &Path, target: &Path, at_start: bool) {
    let whole = |p: &str, _: &[u8]| Err(format!("{p} was held whole"));
    app.services.write = Some(Box::new(whole));
    if app.services.write_shared.is_some() {
        app.services.write_shared = Some(Arc::new(whole));
    }
    let (source, target) = (source.to_path_buf(), target.to_path_buf());
    app.services.stream_shared = Some(Arc::new(move |p: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
        vectorcraft_engine::cmd::fileio::write_file_with(p, &mut |w| {
            if at_start && !target.exists() {
                std::fs::hard_link(&source, &target)?;
            }
            fill(&mut LinksFirst { inner: w, file: &source, link: &target })
        })
        .map_err(|e| e.to_string())
    }));
}

/// How many objects and layers `doc` holds.
fn objects(doc: &vectorcraft_doc::Document) -> usize {
    let mut n = 0;
    doc.walk(|_| n += 1);
    n
}

/// The file of a native export comes to lead to the source file while it is written: the question
/// comes before anything replaces it, Cancel keeps it, and OK writes it.
#[test]
fn a_native_file_that_became_the_source_while_streaming_asks_first() {
    for (background, at_start) in [(false, true), (false, false), (true, true), (true, false)] {
        let case = format!("in the background: {background}, at the start: {at_start}");
        let dir = TempDir::new("lossy-exports-streamed");
        let (source, target) = (dir.join("source.eps"), dir.join("Art.vectorcraft"));
        std::fs::write(&source, b"the original").unwrap();
        let mut app = app(background);
        opened_with_losses(&mut app, &source);
        streaming_over(&mut app, &source, &target, at_start);
        let p = json!({"format": "vectorcraft", "path": target.to_string_lossy()});
        for proceed in [false, true] {
            let _ = std::fs::remove_file(&target);
            app.status("");
            let exported = objects(&app.session.doc().unwrap().doc);
            export(&mut app, "file.exportAs", &p);
            assert!(asks_about(&app, &target) && names_the_loss(&app, &target), "{case}: {:?}", open_replace_note(&app));
            app.session.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 5, "height": 5})).unwrap();
            assert_eq!(std::fs::read(&target).unwrap(), b"the original", "{case}: nothing is written over it while it asks");
            assert_eq!(app.ui.status, "", "{case}: it waits for the answer");
            answer_replace(&mut app, proceed);
            crate::background::wait_all(&mut app);
            assert!(open_replace_files(&app).is_none(), "{case}: asked once");
            let now = std::fs::read(&target).unwrap();
            assert_eq!(now == b"the original", !proceed, "{case}, OK: {proceed}: {}", app.ui.status);
            if proceed {
                let written = vectorcraft_format::load(&now).unwrap();
                assert_eq!(objects(&written), exported, "{case}: OK writes the document as it was exported");
            }
        }
    }
}

/// The path of a staged file comes to lead to the source file while the file is copied there: the
/// question comes before anything replaces it, Cancel keeps it, and OK copies the staged file.
#[test]
fn a_staged_file_whose_path_became_the_source_while_copying_asks_first() {
    for at_start in [true, false] {
        let dir = TempDir::new("lossy-exports-staged");
        let (source, target) = (dir.join("source.eps"), dir.join("Art.vectorcraft"));
        std::fs::write(&source, b"the original").unwrap();
        let mut app = app(false);
        opened_with_losses(&mut app, &source);
        streaming_over(&mut app, &source, &target, at_start);
        let path = target.to_string_lossy().into_owned();
        for proceed in [false, true] {
            let _ = std::fs::remove_file(&target);
            app.status("");
            let mut batch = OutputBatch::streaming(app.services.stream_shared.clone().unwrap());
            batch.push_with(&path, |w| w.write_all(b"staged art").map_err(|e| e.to_string())).unwrap();
            let asking = ReplaceAsk::new(&mut app, &path);
            let done = |app: &mut VectorcraftApp| {
                app.status("copied");
                Ok(Value::Null)
            };
            batch.write(&mut app, asking, Box::new(done)).unwrap();
            let case = format!("at the start: {at_start}, OK: {proceed}");
            assert!(asks_about(&app, &target) && names_the_loss(&app, &target), "{case}: {:?}", open_replace_note(&app));
            assert_eq!(std::fs::read(&target).unwrap(), b"the original", "{case}: nothing is written over it while it asks");
            answer_replace(&mut app, proceed);
            assert!(open_replace_files(&app).is_none(), "{case}: asked once");
            let expected: &[u8] = if proceed { b"staged art" } else { b"the original" };
            assert_eq!(std::fs::read(&target).unwrap(), expected, "{case}: {}", app.ui.status);
            assert_eq!(app.ui.status == "copied", proceed, "{case}: {}", app.ui.status);
        }
    }
}

/// The app's saves and exports refuse an `acknowledgeLoss` that is neither true, false nor a list of
/// absolute paths, also for a new file. The OK of the question what replacing the source loses still
/// writes it.
#[test]
fn a_wrong_acknowledge_loss_is_refused_and_the_answer_to_the_question_is_not() {
    let dir = TempDir::new("lossy-exports-wrong");
    for (id, name) in [("file.saveAs", "new.svg"), ("file.saveCopy", "new.svg"), ("file.exportAs", "new.svg"), ("file.export.pdf", "new.pdf")] {
        let mut app = app(false);
        let new = dir.join(name);
        for answer in [json!("true"), json!([name])] {
            let e = app.run(id, json!({"path": new.to_string_lossy(), "acknowledgeLoss": answer})).unwrap_err();
            assert!(e.contains("`acknowledgeLoss` must be true, false or a list"), "{id} {answer}: {e}");
            assert!(!new.exists(), "{id} {answer}: nothing is written");
        }
    }
    // Without a path each of these would open a dialog or a save panel first.
    for id in ["file.exportAs", "file.export.png", "document.exportSelection"] {
        let e = app(false).run(id, json!({"acknowledgeLoss": "true"})).unwrap_err();
        assert!(e.contains("`acknowledgeLoss` must be true"), "{id}: {e}");
    }
    for (id, name) in [("file.exportAs", "source.svg"), ("file.export.pdf", "source.pdf")] {
        let mut app = app(false);
        let source = dir.join(name);
        std::fs::write(&source, b"the original").unwrap();
        opened_with_losses(&mut app, &source);
        export(&mut app, id, &json!({"path": source.to_string_lossy()}));
        let (_, detail, _) = open_question(&app).unwrap_or_else(|| panic!("{id} asks: {}", app.ui.status));
        assert!(detail.contains("hidden layers"), "{id}: {detail}");
        assert_eq!(std::fs::read(&source).unwrap(), b"the original", "{id}: nothing is written while it asks");
        let question = open_dialogs(&app).pop().map(|d| d.id).expect("the question is open");
        answer_dialog(&mut app, question, &[], true);
        crate::background::wait_all(&mut app);
        assert_ne!(std::fs::read(&source).unwrap(), b"the original", "{id}: {}", app.ui.status);
    }
}

/// A print job saved to the source file is refused unless the request acknowledges the loss.
#[test]
fn a_print_job_saved_to_the_source_needs_acknowledge_loss() {
    let dir = TempDir::new("lossy-exports-print");
    let source = dir.join("job.pdf");
    std::fs::write(&source, b"the original").unwrap();
    let mut app = app(false);
    opened_with_losses(&mut app, &source);
    let mut p = json!({"path": source.to_string_lossy()});
    let e = app.run("file.print", p.clone()).unwrap_err();
    assert!(e.contains("hidden layers"), "{e}");
    p["acknowledgeLoss"] = json!("true");
    let e = app.run("file.print", p.clone()).unwrap_err();
    assert!(e.contains("`acknowledgeLoss` must be true or false"), "{e}");
    assert_eq!(std::fs::read(&source).unwrap(), b"the original", "nothing is written");
    p["acknowledgeLoss"] = json!(true);
    app.run("file.print", p).unwrap();
    assert_ne!(std::fs::read(&source).unwrap(), b"the original", "{}", app.ui.status);
}

/// `document.exportSelection` to a path refuses the source file in every format, also when the path
/// comes to lead to it while a native file is written, unless the request acknowledges the loss.
#[test]
fn a_selection_export_to_the_source_is_refused() {
    let refused = |app: &mut VectorcraftApp, p: &Value| app.run("document.exportSelection", p.clone()).is_err_and(|e| e.contains("hidden layers"));
    for name in ["Art.png", "Art.vectorcraft"] {
        let dir = TempDir::new("lossy-exports-selection");
        let source = dir.join(name);
        std::fs::write(&source, b"the original").unwrap();
        let mut app = app(false);
        opened_with_losses(&mut app, &source);
        let mut p = json!({"path": source.to_string_lossy()});
        assert!(refused(&mut app, &p), "{name}: {}", app.ui.status);
        assert_eq!(std::fs::read(&source).unwrap(), b"the original", "{name}");
        p["acknowledgeLoss"] = json!(true);
        app.run("document.exportSelection", p).unwrap();
        assert_ne!(std::fs::read(&source).unwrap(), b"the original", "{name}");
    }
    for at_start in [true, false] {
        let dir = TempDir::new("lossy-exports-selection-streamed");
        let (source, target) = (dir.join("source.eps"), dir.join("Art.vectorcraft"));
        std::fs::write(&source, b"the original").unwrap();
        let mut app = app(false);
        opened_with_losses(&mut app, &source);
        streaming_over(&mut app, &source, &target, at_start);
        assert!(refused(&mut app, &json!({"path": target.to_string_lossy()})), "at the start: {at_start}");
        assert_eq!(std::fs::read(&target).unwrap(), b"the original", "at the start: {at_start}");
    }
}
