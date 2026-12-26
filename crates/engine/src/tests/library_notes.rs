//! The import notes of a document loaded as a swatch, brush, symbol or graphic style library are in
//! the load command's reply, as they are in `document.open`'s.

use serde_json::{Value, json};

use crate::cmd::fileio::load;
use crate::*;

const LOADS: [&str; 4] = ["swatch.library.load", "brush.loadLibrary", "symbol.loadLibrary", "graphicStyle.loadLibrary"];

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn encoded(text: &str) -> String {
    vectorcraft_format::base64_encode(text.as_bytes())
}

#[test]
fn a_document_loaded_as_a_library_reports_its_import_notes() {
    let html = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect width="10" height="10"/><foreignObject width="50" height="50"><p xmlns="http://www.w3.org/1999/xhtml">Hi</p></foreignObject></svg>"##;
    let plain = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect width="10" height="10"/></svg>"##;
    let note = json!(["1 object with HTML content (foreignObject) was left out"]);
    let mut s = Session::new();
    for load in LOADS {
        let r = run(&mut s, load, json!({"dataBase64": encoded(html), "name": "Kit.svg"}));
        assert_eq!(r["warnings"], note, "{load}: {r}");
        // The library is listed with its notes given: they do not stop the load.
        assert_eq!(r["library"], "loaded/Kit.svg", "{load}: {r}");
        let r = run(&mut s, load, json!({"dataBase64": encoded(plain), "name": "Plain.svg"}));
        assert_eq!(r["warnings"], json!([]), "{load}: {r}");
    }
    let opened = run(&mut s, "document.open", json!({"dataBase64": encoded(html), "name": "Kit.svg"}));
    assert_eq!(opened["warnings"], note, "the notes File › Open gives");
}

#[test]
fn a_library_file_has_no_import_notes() {
    let mut s = Session::new();
    let palette = "GIMP Palette\nName: Brand\n#\n255   0   0\tRed\n";
    let r = run(&mut s, "swatch.library.load", json!({"data": palette, "name": "Brand.gpl"}));
    assert_eq!((&r["count"], &r["warnings"]), (&json!(1), &json!([])), "{r}");
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let styles = run(&mut s, "graphicStyle.saveLibrary", json!({}));
    let r = run(&mut s, "graphicStyle.loadLibrary", json!({"data": styles["data"], "name": "Looks.vcstyles"}));
    assert_eq!((&r["count"], &r["warnings"]), (&styles["count"], &json!([])), "{r}");
}

#[test]
fn notes_of_what_was_left_out_come_first() {
    let plain = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect width="10" height="10"/></svg>"##;
    let mut loaded = load("Kit.svg", plain).unwrap();
    let damaged = "the file was read up to an error (undefined): what follows it was left out";
    let left_out = vectorcraft_pdf::OFF_ARTBOARD_NOTE;
    let given = ["a font", damaged, "a color profile", left_out];
    loaded.warnings = given.map(String::from).to_vec();
    loaded.format = crate::cmd::fileio::format("eps").unwrap();
    assert_eq!(loaded.take_library_notes(), [damaged, left_out, "a font", "a color profile"]);
}

#[test]
fn a_library_documents_linked_files_are_found_from_its_folder() {
    let dir = std::env::temp_dir().join(format!("vc-library-links-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let detail = dir.join("detail.svg");
    let kit = dir.join("Kit.svg");
    std::fs::write(&detail, r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"##).unwrap();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><image href="detail.svg" width="10" height="10"/></svg>"##;
    std::fs::write(&kit, svg).unwrap();
    let mut s = Session::new();
    for load in LOADS {
        let r = run(&mut s, load, json!({"path": kit}));
        assert_eq!(r["warnings"], json!([]), "{load}, with the linked file: {r}");
    }
    std::fs::remove_file(&detail).unwrap();
    for load in LOADS {
        let r = run(&mut s, load, json!({"path": kit}));
        let notes = r["warnings"].as_array().unwrap();
        assert_eq!(notes.len(), 1, "{load}, without it: {r}");
        assert!(notes[0].as_str().unwrap().starts_with("linked image 'detail.svg'"), "{load}: {r}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The note of a linked image that is past the limit.
fn too_large(name: &str) -> String {
    format!("linked image '{name}' is too large to read: a placeholder keeps its place until it is relinked")
}

#[test]
fn a_library_documents_linked_image_past_the_limit_is_a_placeholder() {
    let dir = vectorcraft_testkit::TempDir::new("library-large-link");
    // Only the length is set, so nothing is written.
    let big = std::fs::File::create(dir.join("big.tif")).unwrap();
    big.set_len(crate::cmd::place::document::MAX_FILE as u64 + 1).unwrap();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><image href="big.tif" width="10" height="10"/></svg>"##;
    let kit = dir.join("Kit.svg");
    std::fs::write(&kit, svg).unwrap();
    let mut s = Session::new();
    for load in LOADS {
        let r = run(&mut s, load, json!({"path": kit}));
        assert_eq!(r["warnings"], json!([too_large("big.tif")]), "{load}: {r}");
    }
}

#[test]
fn an_svgs_linked_files_are_read_within_the_callers_limit() {
    let dir = vectorcraft_testkit::TempDir::new("svg-link-limit");
    let detail = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="5" height="5"/></svg>"##;
    std::fs::write(dir.join("detail.svg"), detail).unwrap();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><image href="detail.svg" width="10" height="10"/></svg>"##;
    let kit = dir.join("Kit.svg");
    let warnings = |max: usize| crate::cmd::fileio::with_read_limit(max, || load(kit.to_str().unwrap(), svg.as_bytes())).unwrap().warnings;
    assert_eq!(warnings(detail.len()), Vec::<String>::new(), "a file of exactly the limit is read");
    assert_eq!(warnings(detail.len() - 1), [too_large("detail.svg")]);
}
