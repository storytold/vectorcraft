//! VectorCraft Options after Save As: each artboard to a separate file (All or a range), Include
//! Linked Files, Embed ICC Profiles, Create PDF-Compatible File, Use Compression and Preview; the
//! web's Save As dialog shows them too.

use craft::ui::dialog::OpenDialog;
use serde_json::{Value, json};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::dialogs::confirm::REPLACE_FILES;
use crate::tests_svg::app;
use crate::{VectorcraftApp, dialogs};

include!("../../../ui-egui/src/tests/support/tests/nativeoptions.rs");

/// Add artboards B and C, a rectangle on each.
fn three_boards(app: &mut VectorcraftApp) {
    for (x, name) in [(200, "B"), (400, "C")] {
        app.run("artboard.new", json!({"x": x, "y": 0, "width": 100, "height": 80, "name": name})).unwrap();
        app.run("shape.rectangle", json!({"x": x + 10, "y": 10, "width": 20, "height": 20})).unwrap();
    }
}

#[test]
fn save_as_native_asks_for_its_options_and_writes_every_artboard() {
    let (mut app, written) = app("/tmp/doc.vectorcraft");
    host(&mut app);
    three_boards(&mut app);
    let r = app.run("file.saveAs", Value::Null).unwrap();
    assert_eq!(r["pending"], "fileDialog");
    pass(&mut app);
    let open = open_dialogs(&app);
    assert_eq!(open.len(), 1);
    let f = open[0].fields.clone().unwrap();
    assert_eq!(
        (&f["format"], &f["separateArtboards"], &f["embedProfiles"], &f["pdfCompatible"]),
        (&json!("vectorcraft"), &json!(false), &json!(true), &json!(true))
    );
    assert!(written.borrow().is_empty(), "nothing is written before OK");
    answer(&mut app, &[("separateArtboards", json!(true)), ("all", json!("false")), ("range", json!("9"))], true);
    assert_eq!(open_dialogs(&app).len(), 1, "a bad range keeps the dialog open");
    assert!(written.borrow().is_empty());
    answer(&mut app, &[("range", json!("2-3"))], true);
    assert_eq!(names(&written), ["/tmp/doc.vectorcraft", "/tmp/doc-B.vectorcraft", "/tmp/doc-C.vectorcraft"]);
    let st = app.session.active().unwrap();
    assert_eq!((st.path.as_deref(), st.is_dirty()), (Some("/tmp/doc.vectorcraft"), false));
    // Save writes them again with the same options, without asking.
    app.run("shape.ellipse", json!({"x": 50, "y": 40, "width": 10, "height": 10})).unwrap();
    app.run("file.save", Value::Null).unwrap();
    assert!(open_dialogs(&app).is_empty());
    assert_eq!(written.borrow().len(), 6);
    // All: every artboard.
    app.run("file.saveAs", Value::Null).unwrap();
    pass(&mut app);
    assert_eq!(open_dialogs(&app)[0].fields.as_ref().unwrap()["separateArtboards"], json!(true), "the options as last saved");
    answer(&mut app, &[("all", json!("true"))], true);
    assert_eq!(written.borrow().len(), 10);
}

/// The paths written so far.
fn names(written: &crate::tests_svg::Written) -> Vec<String> {
    written.borrow().iter().map(|(p, _)| p.clone()).collect()
}

/// Save As with a file per artboard: a file there with an artboard file's name, which the save
/// panel did not ask about, is asked about before anything is written. Cancel writes nothing; OK
/// writes every file, and Save to the document's own file then writes them again without asking.
#[test]
fn save_as_asks_before_replacing_an_artboard_file_that_is_there() {
    let (mut app, written) = app("/tmp/doc.vectorcraft");
    host(&mut app);
    three_boards(&mut app);
    let there = ["/tmp/doc-B.vectorcraft", "/tmp/doc-D.vectorcraft", "/tmp/doc-E.vectorcraft"];
    app.services.exists = Some(std::sync::Arc::new(move |p: &str| there.contains(&p)));
    let pick = |app: &mut VectorcraftApp| {
        app.run("file.saveAs", Value::Null).unwrap();
        answer(app, &[("separateArtboards", json!(true)), ("all", json!("true"))], true);
    };
    pick(&mut app);
    assert_eq!(replace_files(&app), Some(vec!["/tmp/doc-B.vectorcraft".to_string()]));
    assert!(written.borrow().is_empty(), "nothing is written while it asks");
    answer(&mut app, &[], false);
    assert!(written.borrow().is_empty(), "Cancel writes nothing");
    assert!(app.session.active().unwrap().path.is_none());
    pick(&mut app);
    answer(&mut app, &[], true);
    assert_eq!(names(&written), ["/tmp/doc.vectorcraft", "/tmp/doc-Artboard-1.vectorcraft", "/tmp/doc-B.vectorcraft", "/tmp/doc-C.vectorcraft"]);
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some("/tmp/doc.vectorcraft"));
    app.run("file.save", Value::Null).unwrap();
    assert!(open_dialogs(&app).is_empty());
    assert_eq!(written.borrow().len(), 8);
    // A new artboard's file is not one the last save wrote: Save asks about it alone.
    app.run("artboard.new", json!({"x": 600, "y": 0, "width": 100, "height": 80, "name": "D"})).unwrap();
    let r = app.run("file.save", Value::Null).unwrap();
    assert_eq!(r["pending"], REPLACE_FILES, "{r}");
    pass(&mut app);
    assert_eq!(replace_files(&app), Some(vec!["/tmp/doc-D.vectorcraft".to_string()]));
    assert_eq!(written.borrow().len(), 8);
    // An artboard added while it asks writes a file the question did not name: OK asks about it.
    app.run("artboard.new", json!({"x": 800, "y": 0, "width": 100, "height": 80, "name": "E"})).unwrap();
    answer(&mut app, &[], true);
    assert_eq!(replace_files(&app), Some(vec!["/tmp/doc-E.vectorcraft".to_string()]));
    assert_eq!(written.borrow().len(), 8);
    answer(&mut app, &[], true);
    assert_eq!(written.borrow().len(), 14);
    assert!(!app.session.active().unwrap().is_dirty());
}

/// Export with a file per artboard asks the same way, naming every file that is there; OK writes
/// them.
#[test]
fn export_asks_before_replacing_artboard_files_that_are_there() {
    let (mut app, written) = app("/tmp/art.png");
    host(&mut app);
    three_boards(&mut app);
    let there = ["/tmp/art-B.png", "/tmp/art-C.png"];
    app.services.exists = Some(std::sync::Arc::new(move |p: &str| there.contains(&p)));
    let r = crate::io::export(&mut app, Some("png"), Some("/tmp/art.png".into()), &json!({"useArtboards": true})).unwrap();
    assert_eq!(r["pending"], REPLACE_FILES, "{r}");
    pass(&mut app);
    assert_eq!(replace_files(&app), Some(vec!["/tmp/art-B.png".to_string(), "/tmp/art-C.png".to_string()]));
    assert!(written.borrow().is_empty());
    // Another document made active meanwhile: OK exports the one that asked.
    let uid = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    answer(&mut app, &[], true);
    assert_eq!(names(&written), ["/tmp/art-Artboard-1.png", "/tmp/art-B.png", "/tmp/art-C.png"]);
    assert_eq!(app.session.active().map(|d| d.uid), Some(uid));
}

/// In the document portal, which takes only the name its save panel answered, Export As with a
/// file per artboard is refused before the replace question and before anything is written; the
/// same export to one file writes the answered name.
#[test]
fn export_with_a_file_per_artboard_into_the_document_portal_is_refused() {
    let portal = "/run/user/1000/doc/a1b2c3d4/art.png";
    let (mut app, written) = app(portal);
    host(&mut app);
    three_boards(&mut app);
    app.services.exists = Some(std::sync::Arc::new(|p: &str| p == "/run/user/1000/doc/a1b2c3d4/art-B.png"));
    let e = crate::io::export(&mut app, Some("png"), Some(portal.into()), &json!({"useArtboards": true})).unwrap_err();
    assert!(e.contains("“art.png”") && e.contains("3 other files"), "{e}");
    pass(&mut app);
    assert_eq!(replace_files(&app), None, "no replace question for a refused export");
    assert!(written.borrow().is_empty());
    crate::io::export(&mut app, Some("png"), Some(portal.into()), &json!({})).unwrap();
    assert_eq!(names(&written), [portal]);
}

/// The replace and confirm questions' fields in docs/control-protocol.md.
const CONTROL_QUESTIONS: [&str; 2] = [
    "opens a `replaceFiles` dialog (one field, `choice`: `proceed`, the default, or `cancel`;",
    "opens a `confirm` dialog (one field, `choice`: `proceed`, the default, or `cancel`);",
];

/// The questions a save or export and a command ask, as docs/control-protocol.md lists them: the one field
/// `choice`, which `ui.dialog.set` takes.
#[test]
fn the_documented_replace_and_confirm_questions_list_only_choice() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_QUESTIONS);
    let (mut app, written) = app("/tmp/art.png");
    host(&mut app);
    let ctx = app.ui_ctx().clone().expect("an app with a window");
    three_boards(&mut app);
    app.services.exists = Some(std::sync::Arc::new(|p: &str| p == "/tmp/art-B.png"));
    let r = crate::io::export(&mut app, Some("png"), Some("/tmp/art.png".into()), &json!({"useArtboards": true})).unwrap();
    assert_eq!(r["pending"], REPLACE_FILES, "{r}");
    let nodes = app.session.active().unwrap().doc.layers[0].children().unwrap().len();
    let rectangle = json!({"x": 10, "y": 10, "width": 20, "height": 20});
    for key in [REPLACE_FILES, dialogs::confirm::KIND] {
        if key == dialogs::confirm::KIND {
            dialogs::confirm::ask(&mut app, "Draw the rectangle?", "", "shape.rectangle", rectangle.clone());
        }
        pass(&mut app);
        let top = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("the question is listed");
        assert_eq!((top["key"].clone(), top["fields"].clone()), (json!(key), json!({"choice": "proceed"})), "{key}: {top}");
        for (method, params) in [("ui.dialog.set", json!({"field": "choice", "value": "cancel"})), ("ui.dialog.confirm", json!({}))] {
            let r = crate::testing::control_reply(&mut app, method, params.clone());
            assert_eq!(r["ok"], true, "{key}: {method} {params} is refused: {r}");
        }
        assert!(open_dialogs(&app).is_empty(), "{key} closes");
        assert!(written.borrow().is_empty(), "OK with choice cancel writes nothing for {key}");
        assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), nodes, "OK with choice cancel draws nothing for {key}");
    }
    let r = crate::io::export(&mut app, Some("png"), Some("/tmp/art.png".into()), &json!({"useArtboards": true})).unwrap();
    assert_eq!(r["pending"], REPLACE_FILES, "{r}");
    pass(&mut app);
    let r = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], true, "plain OK for the replace question is refused: {r}");
    assert!(open_dialogs(&app).is_empty(), "plain OK closes the replace question");
    let names: Vec<String> = written.borrow().iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(names, ["/tmp/art-Artboard-1.png", "/tmp/art-B.png", "/tmp/art-C.png"]);
    dialogs::confirm::ask(&mut app, "Draw the rectangle?", "", "shape.rectangle", rectangle);
    pass(&mut app);
    let r = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], true, "plain OK for the confirm question is refused: {r}");
    assert!(open_dialogs(&app).is_empty(), "plain OK closes the confirm question");
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), nodes + 1, "plain OK draws the rectangle");
}

#[test]
fn save_a_copy_and_save_dont_ask_and_options_reach_the_file() {
    let (mut app, written) = app("/tmp/plain.vectorcraft");
    host(&mut app);
    // Save of an untitled document goes straight to the file, as before.
    app.run("file.save", Value::Null).unwrap();
    // The save panel's answer arrives as a frame's tick takes it.
    pass(&mut app);
    assert!(open_dialogs(&app).is_empty());
    assert_eq!(written.borrow().len(), 1);
    app.run("file.saveAs", Value::Null).unwrap();
    answer(&mut app, &[("pdfCompatible", json!(true)), ("compress", json!(false))], true);
    let bytes = written.borrow()[1].1.clone();
    assert!(vectorcraft_format::pdf_content(&bytes).is_some_and(|p| p.starts_with(b"%PDF")));
    assert!(!vectorcraft_format::is_compressed(&bytes));
}

#[test]
fn the_web_save_as_dialog_shows_the_native_options() {
    let written = crate::tests_svg::Written::default();
    let w = written.clone();
    let services = crate::Services {
        download: Some(Box::new(move |name: &str, b: &[u8]| {
            w.borrow_mut().push((name.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    host(&mut app);
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    three_boards(&mut app);
    app.run("file.saveAs", Value::Null).unwrap();
    pass(&mut app);
    let f = open_dialogs(&app)[0].fields.clone().unwrap();
    assert!(f.get("__pick").is_some() && f.get("separateArtboards").is_some());
    answer(&mut app, &[("separateArtboards", json!(true))], true);
    let names: Vec<String> = written.borrow().iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(names, ["Untitled-1.vectorcraft", "Untitled-1-Artboard-1.vectorcraft", "Untitled-1-B.vectorcraft", "Untitled-1-C.vectorcraft"]);
}
