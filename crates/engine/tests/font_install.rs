//! `document.installFont` and `document.removeInstalledFont` with a font store in a temporary folder: a drawn font is
//! installed, set in type, updated and removed. One test in its own process, so the process-wide font database and
//! font folders start fresh, as when the app starts.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fontfiles::uses_font;
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_engine::font_export::{KEY, UNREADABLE_SETTINGS};
use vectorcraft_engine::font_install::{Caller, Cancel, INSTALL, OwnFonts, REMOVE};
use vectorcraft_text::FontDb;

/// A session with a drawing of the letter A, the settings of `family` saved in it, and a store in `dir`.
fn drawing(dir: &Path, family: &str) -> Session {
    let mut s = Session::new();
    s.own_fonts = Some(Arc::new(OwnFonts::in_dir(dir.to_path_buf())));
    s.execute("file.new", &json!({"width": 300, "height": 500})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 60, "width": 160, "height": 240})).unwrap();
    s.execute("document.setFontSettings", &json!({"family": family, "sequence": "A", "autoSpace": true})).unwrap();
    s
}

fn error(s: &mut Session, id: &str, params: &Value) -> String {
    s.execute(id, params).unwrap_err().to_string()
}

/// Every file under `dir` with its bytes.
fn files(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
    found.sort();
    found
}

/// The families the type object `id` is laid out in and the width of its first glyph.
fn laid_out(s: &Session, id: u64) -> (String, f64) {
    let NodeKind::Text(text) = &s.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("no type object {id}") };
    let db = FontDb::global();
    let layout = vectorcraft_text::layout(db, text);
    (db.face_by_id(layout.glyphs[0].font_id).unwrap().family.clone(), layout.glyphs[0].advance)
}

#[test]
fn a_drawn_font_is_installed_used_updated_and_removed() {
    // A new folder has no saved font list, so the scan reads every installed font.
    let list = vectorcraft_testkit::TempDir::new("font-install-list");
    vectorcraft_text::set_saved_font_list_dir(list.clone());
    let root = vectorcraft_testkit::TempDir::new("font-install");
    vectorcraft_text::set_user_font_dirs(vec![root.clone()]);
    life_of_a_font(&root);
    refusals(&root);
}

fn life_of_a_font(dir: &Path) {
    // Type that was set before the font was there, by its family, full and PostScript names.
    let typed = [("Drawn Proof", "Regular"), ("Drawn Proof Regular", "Regular"), ("DrawnProof-Regular", "Bold"), ("Drawn Proof", "Bold")];
    let typed = typed.map(|(font, style)| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
        s.execute("text.create", &json!({"x": 20, "y": 40, "text": "A", "font": font, "style": style})).unwrap();
        s
    });
    let uses = |s: &Session| uses_font(&s.doc().unwrap().doc, "Drawn Proof", &["Regular"]);
    assert_eq!(typed.each_ref().map(uses), [true, false, false, false], "no font has the other names yet");

    let mut s = drawing(dir, "Drawn Proof");
    let installed = s.execute(INSTALL, &json!({})).unwrap();
    assert_eq!((&installed["changed"], &installed["format"], &installed["glyphs"]), (&json!(true), &json!("ttf"), &json!(1)), "{installed}");
    assert_eq!(typed.each_ref().map(uses), [true, true, true, false], "Bold is another style that the font stands in for");

    // Type is set in it at once. The type is outside the artboard of the A, whose artwork has to be paths.
    let id = s.execute("text.create", &json!({"x": 400, "y": 40, "text": "A", "font": "Drawn Proof"})).unwrap()["id"].as_u64().unwrap();
    let (family, width) = laid_out(&s, id);
    assert_eq!(family, "Drawn Proof");

    // The same font again writes nothing.
    let before = files(dir);
    let same = s.execute(INSTALL, &json!({"sequence": "A"})).unwrap();
    assert_eq!(same["changed"], false, "{same}");
    assert_eq!(files(dir), before);

    // An update lays the type out again, without an undo step and without marking the document as changed.
    s.doc_mut().unwrap().mark_saved();
    let undo = s.doc().unwrap().history.undo.len();
    let updated = s.execute(INSTALL, &json!({"margin": 200})).unwrap();
    assert_eq!(updated["changed"], true, "{updated}");
    let (family, wider) = laid_out(&s, id);
    assert_eq!(family, "Drawn Proof");
    assert!(wider > width, "{wider} is wider than {width}");
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);

    // Another process puts the first build back, which no font scan has seen. An install of that build writes nothing and
    // still takes it up.
    for (path, _) in files(dir) {
        std::fs::remove_file(path).unwrap();
    }
    for (path, bytes) in &before {
        std::fs::write(path, bytes).unwrap();
    }
    assert_eq!(s.execute(INSTALL, &json!({})).unwrap()["changed"], false);
    assert_eq!(laid_out(&s, id), ("Drawn Proof".to_owned(), width));

    // Another style of the family is kept by an update and by the removal of the first style.
    s.execute(INSTALL, &json!({"features": {"style": "bold"}})).unwrap();
    s.execute(INSTALL, &json!({"margin": 100})).unwrap();
    let fonts = s.own_fonts.clone().unwrap();
    use vectorcraft_engine::font_export::Style;
    assert!(fonts.installed("Drawn Proof", Style::Regular) && fonts.installed("Drawn Proof", Style::Bold));
    // A removal that was canceled before it began takes nothing out.
    let canceled = Cancel::new();
    canceled.cancel();
    assert_eq!(fonts.remove_with_cancel(Caller::User, "Drawn Proof", Style::Regular, &canceled), Ok(false));
    assert!(fonts.installed("Drawn Proof", Style::Regular));
    s.execute(REMOVE, &json!({"style": "regular"})).unwrap();
    assert!(!fonts.installed("Drawn Proof", Style::Regular) && fonts.installed("Drawn Proof", Style::Bold));
    s.execute(REMOVE, &json!({"style": "bold"})).unwrap();
    assert_ne!(laid_out(&s, id).0, "Drawn Proof");
    assert!(!s.doc().unwrap().is_dirty());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(error(&mut s, REMOVE, &json!({"style": "bold"})).contains("not installed"));
}

fn refusals(dir: &Path) {
    let mut s = drawing(dir, "Kept Proof");
    s.execute(INSTALL, &json!({})).unwrap();
    let before = files(dir);

    // A font that cannot be built leaves the installed one.
    assert!(s.execute(INSTALL, &json!({"sequence": "AB"})).is_err(), "there is no artboard for B");
    // The family name of a font the app has already.
    let taken = error(&mut s, INSTALL, &json!({"family": "source sans 3"}));
    assert!(taken.contains("Another installed font uses this family name"), "{taken}");
    let unknown = error(&mut s, INSTALL, &json!({"format": "otf"}));
    assert!(unknown.contains("format"), "{unknown}");
    // Saved settings that cannot be read give no style, so a removal that needs it takes nothing out.
    let mut unread = drawing(dir, "Kept Proof");
    let doc = Arc::make_mut(&mut unread.doc_mut().unwrap().doc);
    doc.unknown.insert(KEY.into(), json!({"family": "Kept Proof", "margin": "wide", "features": {"style": "bold"}}));
    for params in [json!({}), json!({"family": "kept proof"})] {
        let refused = error(&mut unread, REMOVE, &params);
        assert!(refused.contains(UNREADABLE_SETTINGS), "{refused}");
    }
    let other_style = error(&mut unread, REMOVE, &json!({"family": "Kept Proof", "style": "bold"}));
    assert!(other_style.contains("not installed"), "{other_style}");
    let other = error(&mut unread, REMOVE, &json!({"family": "Other Proof"}));
    assert!(other.contains("not installed"), "{other}");
    let doc = Arc::make_mut(&mut unread.doc_mut().unwrap().doc);
    doc.unknown.insert(KEY.into(), json!({"family": 5}));
    let other = error(&mut unread, REMOVE, &json!({"family": "Other Proof"}));
    assert!(other.contains("not installed"), "{other}");
    // The store is outside the automation roots.
    for (id, params) in [(INSTALL, json!({"margin": 90})), (REMOVE, json!({}))] {
        let refused = confine(Some(&AutomationRoots::none()), || error(&mut s, id, &params));
        assert!(refused.contains("automation roots"), "{refused}");
    }
    // A script that fails is undone, and the store has no undo.
    for id in [INSTALL, REMOVE] {
        assert!(vectorcraft_engine::script::refused_to_scripts(id), "{id}");
    }
    // What a dialog previews may still be canceled, and is not installed.
    s.begin_interaction("Move").unwrap();
    s.preview("object.move", &json!({"dx": 0, "dy": 30})).unwrap();
    assert_eq!(s.execute(INSTALL, &json!({})).unwrap()["changed"], false);
    if s.in_interaction() {
        s.cancel_interaction().unwrap();
    }
    assert_eq!(files(dir), before);

    // Another style whose file was changed outside the app is not dropped by an install.
    let (file, bytes) = before.iter().find(|(path, _)| path.extension().is_some_and(|extension| extension == "ttf")).unwrap();
    std::fs::write(file, [bytes.as_slice(), b"\0"].concat()).unwrap();
    let changed = error(&mut s, INSTALL, &json!({"features": {"style": "bold"}}));
    assert!(changed.contains("another installed style"), "{changed}");
    // The style itself can be installed over its changed file.
    assert_eq!(s.execute(INSTALL, &json!({})).unwrap()["changed"], true);

    // The earlier steps of a batch are in the font it installs.
    s.execute("select.all", &json!({})).unwrap();
    let steps = json!([{"command": "object.move", "params": {"dx": 0, "dy": 30}}, {"command": INSTALL, "params": {}}]);
    let batch = s.execute("command.batch", &json!({"commands": steps})).unwrap();
    assert_eq!(batch["results"][1]["changed"], true, "{batch}");
    assert_eq!(s.execute(INSTALL, &json!({})).unwrap()["changed"], false, "the batch installed the drawing as it left it");

    // A batch that is discarded removes the font of the saved settings, not of the settings its steps try.
    let tried = json!({"family": "Tried Proof", "sequence": "A", "autoSpace": true});
    let steps = json!([{"command": "document.setFontSettings", "params": tried}, {"command": REMOVE, "params": {}}]);
    let batch = s.execute("command.batch", &json!({"commands": steps, "discard": true})).unwrap();
    assert_eq!(batch["results"][1]["family"], "Kept Proof", "{batch}");

    s.own_fonts = None;
    let none = error(&mut s, INSTALL, &json!({}));
    assert!(none.contains("no font store folder"), "{none}");
}
