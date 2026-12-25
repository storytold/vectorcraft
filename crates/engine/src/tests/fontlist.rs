//! The fonts available (`text.fontList`), the installed ones listed without asking for them (#36),
//! and Refresh Font List (`text.rescanFonts`).

use serde_json::{Value, json};
use vectorcraft_text::test_fonts::steady_fonts;
use vectorcraft_text::{FontDb, system_font_dirs};

use crate::*;

fn names(v: &Value) -> Vec<String> {
    serde_json::from_value(v.clone()).unwrap()
}

#[test]
fn the_font_list_names_every_available_family_with_its_styles() {
    let mut s = Session::new();
    let db = FontDb::global();
    // Tests running alongside add fonts and composite fonts to the process-wide database; their
    // changes wait until this test ends, so both lists are read from the same fonts. The session has
    // no document, so neither list holds the composite fonts of other tests.
    let _steady = steady_fonts(db);
    let _fonts = db.lend_document_composite_fonts(&[]);
    let fams = names(&s.execute("text.fontList", &json!({})).unwrap()["families"]);
    assert_eq!(fams, db.menu_family_list().to_vec());
    for f in ["Source Sans 3", "Source Serif 4", "Inter", "JetBrains Mono"] {
        assert!(fams.iter().any(|x| x == f), "{f}");
    }
    // Every installed family, though nothing asked for system fonts.
    let installed = FontDb::with_font_dirs(system_font_dirs());
    installed.load_system_fonts();
    let missing: Vec<String> = installed.menu_family_list().iter().filter(|f| !fams.contains(f)).cloned().collect();
    assert!(missing.is_empty(), "{missing:?}");
    let r = s.execute("text.fontList", &json!({"family": "source sans 3"})).unwrap();
    assert_eq!(r["family"], "Source Sans 3");
    let styles = names(&r["styles"]);
    assert!(["Regular", "Semibold", "Bold", "Italic"].iter().all(|x| styles.iter().any(|s| s == x)), "{styles:?}");
    assert!(s.execute("text.fontList", &json!({"family": "No Such Font"})).is_err());
}

/// Show Similar Fonts (`text.similarFonts`): every listed family, the asked one first, in the
/// order the font menus show; bad params are refused.
#[test]
fn similar_fonts_lists_every_family_by_likeness() {
    let mut s = Session::new();
    let db = FontDb::global();
    // Tests running alongside add fonts and composite fonts to the process-wide database; their
    // changes wait until this test ends, so every answer is made from the same fonts. The session
    // has no document, so no list holds the composite fonts of other tests.
    let _steady = steady_fonts(db);
    let _fonts = db.lend_document_composite_fonts(&[]);
    let r = s.execute("text.similarFonts", &json!({"family": "source sans 3"})).unwrap();
    assert_eq!(r["family"], "Source Sans 3");
    let order = names(&r["families"]);
    assert_eq!(order.first().map(String::as_str), Some("Source Sans 3"));
    let mut sorted = order.clone();
    sorted.sort();
    let mut listed = db.menu_family_list().to_vec();
    listed.sort();
    assert_eq!(sorted, listed, "every family once");
    let all = names(&s.execute("text.similarFonts", &json!({"family": "Source Sans 3"})).unwrap()["families"]);
    let two = names(&s.execute("text.similarFonts", &json!({"family": "Source Sans 3", "limit": 2})).unwrap()["families"]);
    assert_eq!(two, all[..2], "the first families, in order");
    for (params, error) in [
        (json!({}), "`family` is required"),
        (json!({"family": " "}), "`family` is required"),
        (json!({"family": 3}), "`family` must be a string"),
        (json!({"family": "No Such Font"}), "font family `No Such Font` is not available"),
        (json!({"family": "Inter", "limit": 0}), "`limit` must be a whole number from 1 to 100000"),
        (json!({"family": "Inter", "limit": 2.5}), "`limit` must be a whole number from 1 to 100000"),
        (json!({"family": "Inter", "limit": "2"}), "`limit` must be a whole number from 1 to 100000"),
    ] {
        let e = s.execute("text.similarFonts", &params).unwrap_err().to_string();
        assert!(e.contains(error), "{params}: {e}");
    }
}

#[test]
fn refreshing_the_font_list_redraws_type_without_editing_the_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Type", "font": "No Such Font"})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let revision = s.doc().unwrap().revision;
    // Fonts that tests running alongside add wait until this test ends, so the count is of the
    // fonts the rescan left.
    let _steady = steady_fonts(FontDb::global());
    let r = s.execute("text.rescanFonts", &json!({})).unwrap();
    // The document has no composite fonts; the database can hold those of other tests.
    let _fonts = FontDb::global().lend_document_composite_fonts(&[]);
    assert_eq!(r["families"], json!(FontDb::global().menu_family_list().len()));
    assert!(r["faces"].is_u64());
    let d = s.doc().unwrap();
    assert!(d.revision > revision, "the canvas redraws");
    assert!(!d.is_dirty(), "nothing to save");
}

/// `text.glyphCategories` lists the kinds of glyph a font's OpenType features give, with a
/// stylistic set's name, and refuses a font that isn't available and params that aren't strings.
#[test]
fn glyph_categories_list_the_glyphs_of_each_kind_of_feature() {
    use vectorcraft_text::test_fonts::{CATEGORIES_FAMILY, categories_font, source_sans_gid};
    FontDb::global().add_font(categories_font().expect("the test font builds"));
    let mut s = Session::new();
    let g = |c| u32::from(source_sans_gid(c).expect("a glyph"));
    let mut figures = vec![g('7'), g('8')];
    figures.sort_unstable();
    let r = s.execute("text.glyphCategories", &json!({"family": CATEGORIES_FAMILY})).unwrap();
    assert_eq!(r["family"], CATEGORIES_FAMILY);
    assert_eq!(r["style"], "Regular");
    assert_eq!(
        r["categories"],
        json!([
            {"id": "ligatures", "glyphs": [g('L')]},
            {"id": "ss02", "name": "Round Dots", "glyphs": [g('G')]},
            {"id": "smallCaps", "glyphs": [g('B')]},
            {"id": "figures", "glyphs": figures},
        ])
    );
    assert_eq!(s.execute("text.glyphCategories", &json!({"family": CATEGORIES_FAMILY, "style": "regular"})).unwrap(), r);
    for (p, says) in [
        (json!({}), "missing `family`"),
        (json!({"family": 3}), "`family` must be a string"),
        (json!({"family": "No Such Font"}), "is not available"),
        (json!({"family": CATEGORIES_FAMILY, "style": "Black"}), "is not available"),
        (json!({"family": CATEGORIES_FAMILY, "style": true}), "`style` must be a string"),
    ] {
        let e = s.execute("text.glyphCategories", &p).unwrap_err().to_string();
        assert!(e.contains(says), "{p}: {e}");
    }
}

/// Refreshing the font list while a background save writes the file leaves the document saved
/// once the file is written.
#[test]
fn refreshing_the_font_list_during_a_save_leaves_the_document_saved() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Type", "font": "No Such Font"})).unwrap();
    let uid = s.doc().unwrap().uid;
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": "/x/type.vectorcraft", "modified": 777})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    s.execute("text.rescanFonts", &json!({})).unwrap();
    job.write(|_, _| Ok(())).unwrap();
    job.complete(&mut s, uid);
    let d = s.doc().unwrap();
    assert_eq!(d.doc.metadata.modified, Some(777));
    assert!(!d.is_dirty());
}

/// A copy the fonts change under while it is laid out to be written is not marked as laid out in the
/// new ones, so it is laid out again.
#[test]
fn a_copy_the_fonts_change_under_is_not_marked_as_laid_out_in_them() {
    use crate::cmd::fonts::{fonts_changed, generation};
    let mut doc = Arc::new(Document::new(200.0, 200.0));
    Session::lay_out_copy(&mut doc, |doc| {
        Arc::make_mut(doc).title = "laid out".into();
        fonts_changed();
        Ok(None)
    });
    assert_eq!(doc.title, "laid out");
    assert_ne!(doc.type_measured.get(), 0, "it was laid out in the fonts before");
    assert_ne!(doc.type_measured.get(), generation());
}

/// A background save taken before the fonts change, Undo and Redo after the change: the document is
/// saved once the file is written, though measuring replaced the states it went through.
#[test]
fn a_save_taken_before_the_fonts_changed_stays_saved_after_undo_and_redo() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan};
    const FAMILY: &str = "Relayout Saved Sans";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Type", "font": FAMILY})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let uid = s.doc().unwrap().uid;
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": "/x/saved.vectorcraft", "modified": 777})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let face = vectorcraft_text::test_fonts::named_copy(true, (FAMILY, "Regular", "Version 1.000", "RelayoutSavedSans-Regular"));
    FontDb::global().add_font(face.expect("the test font builds"));
    s.execute("text.rescanFonts", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    job.write(|_, _| Ok(())).unwrap();
    job.complete(&mut s, uid);
    assert!(!s.doc().unwrap().is_dirty());
}
