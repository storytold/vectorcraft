//! Open documents whose own file another app changes ([`crate::doc_watch`]): a clean document
//! reloads in place, one with unsaved changes asks first, and neither VectorCraft's own saves nor a
//! rewrite of the same bytes count as a change.

use std::path::PathBuf;

use serde_json::json;
use vectorcraft_engine::Session;

use super::picks::{answer_dialog, cancel_dialog, open_dialogs};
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

/// Another app writes `file`: its modification time moves on by two seconds, so its stamp
/// changes on every file system, whatever the bytes and however soon after the last write.
fn write_elsewhere(file: &str, bytes: impl AsRef<[u8]>) {
    let before = std::fs::metadata(file).unwrap().modified().unwrap();
    std::fs::write(file, bytes).unwrap();
    let written = std::fs::File::options().write(true).open(file).unwrap();
    written.set_modified(before + std::time::Duration::from_secs(2)).unwrap();
}

/// An app that reads and writes real files, with `file` open; its watcher looks once a frame.
fn app_with(file: &str) -> VectorcraftApp {
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.saves.watch_inline();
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

// While a dialog holds reloads back, the watcher's queue is emptied each frame and only the newest
// version of the document is kept: a file written over and over costs one buffer, not one each.
#[test]
fn versions_found_while_busy_keep_only_the_newest() {
    let d = dir("busy");
    let file = d.join("art.svg").to_string_lossy().into_owned();
    std::fs::write(&file, svg(1)).unwrap();
    let mut app = app_with(&file);
    let one = objects(&app);
    rect(&mut app);
    write_elsewhere(&file, svg(2));
    frames(&mut app);
    assert!(asking(&app), "the question holds the next versions back");
    for n in 3..=7 {
        write_elsewhere(&file, svg(n));
        frames(&mut app);
        assert_eq!(app.doc_watch.held(), 1, "version {n} replaces the one kept before it");
        assert!(app.saves.watch.take_changes().is_empty(), "nothing is left in the watcher's queue");
    }
    // Cancel keeps the changes; the newest version is then asked about, and OK reads it.
    let id = open_dialogs(&app).pop().unwrap().id;
    cancel_dialog(&mut app, id);
    frames(&mut app);
    assert_eq!(app.doc_watch.held(), 0);
    assert!(asking(&app), "the newest version is asked about");
    let id = open_dialogs(&app).pop().unwrap().id;
    answer_dialog(&mut app, id, &[], true);
    assert!(objects(&app) >= one + 6, "the file's last version is read: {} objects, {one} with one rectangle", objects(&app));
    frames(&mut app);
    assert!(!asking(&app) && app.doc_watch.held() == 0);
}

// A document opened by a command that doesn't go through File › Open (Edit Original of a placed
// document, a script) is watched as any other.
#[test]
fn a_document_opened_by_a_command_reloads_too() {
    let d = dir("command");
    let first = d.join("first.svg").to_string_lossy().into_owned();
    let file = d.join("art.svg").to_string_lossy().into_owned();
    std::fs::write(&first, svg(1)).unwrap();
    std::fs::write(&file, svg(1)).unwrap();
    let mut app = app_with(&first);
    app.run("document.open", json!({ "path": file })).unwrap();
    frames(&mut app);
    let one = objects(&app);
    assert_eq!(app.session.doc().unwrap().path.as_deref(), Some(file.as_str()));
    write_elsewhere(&file, svg(3));
    frames(&mut app);
    assert!(objects(&app) > one, "the new version is shown");
    assert!(app.ui.status.contains("changed on disk"), "{}", app.ui.status);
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
    assert!(whole(&format!("{doc}<?app text <?nested?>")), "an instruction whose content holds `<?`");
    let open = r#"<svg xmlns="http://www.w3.org/2000/svg">"#;
    assert!(
        whole(&format!(
            "<?xml version=\"1.0\"?>{open}<!-- <?in-comment --></svg>
<?app done?>"
        )),
        "a comment that holds `<?`"
    );
    assert!(!whole(&format!(r#"{open}<svg width="1" height="1"/>"#)), "a nested svg ended, the root hasn't");
    assert!(!whole(&format!("{open}<svg><rect/></svg>")), "a nested svg closed, the root hasn't");
    assert!(!whole(&format!("{open}<style><![CDATA[ a > b </svg> ")), "a closing tag inside an unfinished CDATA section");
    assert!(whole(&format!("{open}<style><![CDATA[ a > b </svg> ]]></style></svg>")));
    assert!(whole(&format!(r#"{open}<text data-note="a > b, </svg>">x</text></svg>"#)), "markup inside a quoted value");
    let doctype = r#"<!DOCTYPE svg [ <!-- it's > here --> <!ENTITY ns "http://www.w3.org/2000/svg"> ]>"#;
    assert!(whole(&format!("{doctype}{doc}")) && !whole(doctype), "a DOCTYPE with an internal subset");
}

// A PDF is whole once `%%EOF` is near its end. An EPS isn't held to that: its editing data or
// preview may follow `%%EOF`, and only editing data that began without ending is unfinished.
#[test]
fn an_eps_with_data_after_its_eof_is_whole_and_a_cut_pdf_is_not() {
    let whole = |name: &str, bytes: &[u8]| crate::doc_watch::is_whole(name, bytes);
    let pdf = b"%PDF-1.7
1 0 obj
<<>>
endobj
trailer
<<>>
startxref
9
%%EOF
";
    assert!(whole("a.pdf", pdf) && whole("a.ai", pdf));
    assert!(!whole("a.pdf", &pdf[..pdf.len() - 12]), "cut before its end");

    let private = "%".repeat(4000);
    let eps = format!(
        "%!PS-Adobe-3.0 EPSF-3.0
0 0 10 10 rectfill
%%EOF
%AI9_PrivateDataBegin
{private}
%AI9_PrivateDataEnd
"
    );
    assert!(whole("a.eps", eps.as_bytes()), "editing data longer than a KiB follows %%EOF");
    assert!(!whole("a.eps", &eps.as_bytes()[..eps.len() - 30]), "the editing data hasn't ended");
    assert!(
        whole(
            "a.eps",
            b"%!PS-Adobe-3.0 EPSF-3.0
0 0 10 10 rectfill
"
        ),
        "no %%EOF at all"
    );
}

// A background save canceled past its last check still writes its file. Until its result is
// applied, the watcher holds: the save's own version is not taken for another app's.
#[test]
fn a_canceled_background_save_that_still_writes_is_not_a_change() {
    use super::background::{Gate, threaded};
    let d = dir("canceled-save");
    let file = d.join("art.svg").to_string_lossy().into_owned();
    std::fs::write(&file, svg(1)).unwrap();
    let (writing, written, done) = (Gate::default(), Gate::default(), Gate::default());
    let (w, n, e) = (writing.clone(), written.clone(), done.clone());
    let services = Services {
        read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
        write_shared: Some(std::sync::Arc::new(move |p: &str, b: &[u8]| {
            w.open();
            write_elsewhere(p, b);
            n.open();
            e.wait();
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    threaded(&mut app);
    app.saves.watch_inline();
    crate::io::open_reporting(&mut app, &file).unwrap();
    frames(&mut app);
    rect(&mut app);
    let r = app.run("file.save", json!({ "path": file })).unwrap();
    assert_eq!(r["background"], true, "{r}");
    writing.wait();
    assert_eq!(app.run("file.cancelSave", json!({})).unwrap()["cancelled"], 1);
    written.wait();
    frames(&mut app);
    assert!(app.session.doc().unwrap().is_dirty(), "the save's result is still on its way");
    assert!(!asking(&app) && !app.ui.status.contains("changed on disk"), "its file is not another app's version: {}", app.ui.status);
    done.open();
    crate::background::wait_all(&mut app);
    frames(&mut app);
    assert!(can_undo(&app), "the saved document is not read again");
    assert!(!asking(&app) && !app.ui.status.contains("changed on disk"), "{}", app.ui.status);
}
