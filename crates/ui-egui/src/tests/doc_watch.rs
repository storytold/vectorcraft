//! Open documents whose own file another app changes ([`crate::doc_watch`]): a clean document
//! reloads in place, one with unsaved changes asks first, and neither VectorCraft's own saves nor a
//! rewrite of the same bytes count as a change.

use std::path::PathBuf;

use serde_json::json;
use vectorcraft_engine::Session;

use super::picks::{answer_dialog, open_dialogs};
use crate::{Services, VectorcraftApp};

/// A fresh folder for one test.
fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vc-doc-watch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// An SVG with `n` rectangles.
fn svg(n: usize) -> String {
    let rects: String = (0..n).map(|i| format!(r#"<rect x="{}" y="10" width="5" height="5"/>"#, 10 + 10 * i)).collect();
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">{rects}</svg>"#)
}

/// Another app writes `file`, late enough that its stamp moves even on coarse file systems.
fn write_elsewhere(file: &str, bytes: impl AsRef<[u8]>) {
    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(file, bytes).unwrap();
}

/// An app that reads and writes real files, with `file` open; its watcher looks once a frame.
fn app_with(file: &str) -> VectorcraftApp {
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    crate::io::open_reporting(&mut app, file).unwrap();
    frames(&mut app);
    app
}

/// Enough frames for a change to be seen, seen unchanged again, and read.
fn frames(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    for _ in 0..3 {
        app.tick_doc_watch(&ctx);
    }
}

fn objects(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.node_count()
}

fn can_undo(app: &VectorcraftApp) -> bool {
    !app.session.doc().unwrap().history.undo.is_empty()
}

fn asking(app: &VectorcraftApp) -> bool {
    open_dialogs(app).iter().any(|d| d.key.as_deref() == Some(crate::dialogs::confirm::KIND))
}

fn rect(app: &mut VectorcraftApp) {
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
}

#[test]
fn a_clean_document_reloads_in_place() {
    let d = dir("clean");
    let file = d.join("art.svg").to_string_lossy().into_owned();
    std::fs::write(&file, svg(1)).unwrap();
    let mut app = app_with(&file);
    let (uid, one) = (app.session.doc().unwrap().uid, objects(&app));
    write_elsewhere(&file, svg(3));
    frames(&mut app);
    let st = app.session.doc().unwrap();
    assert!(objects(&app) > one, "the new version is shown");
    assert_eq!((st.uid, st.path.as_deref()), (uid, Some(file.as_str())), "in the same tab");
    assert!(!st.is_dirty() && !asking(&app));
    assert!(app.ui.status.contains("changed on disk"), "the status bar says why: {}", app.ui.status);
}

#[test]
fn unsaved_changes_ask_first_and_ok_reads_the_new_version() {
    let d = dir("dirty");
    let file = d.join("art.svg").to_string_lossy().into_owned();
    std::fs::write(&file, svg(1)).unwrap();
    let mut app = app_with(&file);
    rect(&mut app);
    let edited = objects(&app);
    write_elsewhere(&file, svg(4));
    frames(&mut app);
    assert_eq!(objects(&app), edited, "nothing is replaced before the answer");
    assert!(asking(&app));
    let id = open_dialogs(&app).pop().unwrap().id;
    answer_dialog(&mut app, id, &[], true);
    assert!(!app.session.doc().unwrap().is_dirty());
    assert_ne!(objects(&app), edited, "OK reads the file again");
    // Read by VectorCraft: no question about that version afterwards.
    frames(&mut app);
    assert!(!asking(&app));
}

#[test]
fn own_saves_and_the_same_bytes_rewritten_are_not_changes() {
    let d = dir("own");
    let file = d.join("art.svg").to_string_lossy().into_owned();
    std::fs::write(&file, svg(1)).unwrap();
    let mut app = app_with(&file);
    rect(&mut app);
    app.run("file.save", json!({})).unwrap();
    frames(&mut app);
    assert!(can_undo(&app), "an own save doesn't reload (the history stays)");

    // A sync tool or `touch` writes the same bytes again: the stamp moves, the contents don't.
    let bytes = std::fs::read(&file).unwrap();
    write_elsewhere(&file, &bytes);
    frames(&mut app);
    assert!(can_undo(&app), "the same contents don't reload");
    assert!(!asking(&app));
}

#[test]
fn a_half_written_svg_waits_for_the_whole_file() {
    let d = dir("half");
    let file = d.join("art.svg").to_string_lossy().into_owned();
    std::fs::write(&file, svg(1)).unwrap();
    let mut app = app_with(&file);
    let one = objects(&app);
    let whole = svg(3);
    write_elsewhere(&file, &whole[..whole.len() - 10]);
    frames(&mut app);
    assert_eq!(objects(&app), one, "an unfinished file isn't read");
    write_elsewhere(&file, &whole);
    frames(&mut app);
    assert!(objects(&app) > one, "the finished file is");
}

// An SVG is whole once its root element ends, whatever whitespace, comments and processing
// instructions follow it, and a truncated one isn't.
#[test]
fn an_svg_is_whole_once_its_root_ends() {
    let whole = |s: &str| crate::doc_watch::is_whole("a.svg", s.as_bytes());
    let doc = svg(2);
    assert!(whole(&doc));
    assert!(whole(&format!("{doc}\n<!-- saved by a script -->\n<?app done?>\n")));
    assert!(whole(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#));
    assert!(whole(r#"<s:svg xmlns:s="http://www.w3.org/2000/svg"><s:rect width="1" height="1"/></s:svg>"#));
    assert!(!whole(&doc[..doc.len() - 6]), "cut inside the closing tag");
    assert!(!whole(&doc[..doc.find("<rect").unwrap() + 40]), "cut after a child");
    assert!(!whole(&format!("{doc}<!-- unfinished")), "an unfinished comment after it");
}
