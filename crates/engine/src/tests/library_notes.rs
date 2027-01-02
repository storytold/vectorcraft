//! The import notes of a document loaded as a swatch, brush, symbol or graphic style library are in
//! the load command's reply, as they are in `document.open`'s.

use serde_json::{Value, json};

use crate::cmd::fileio::load;
use crate::*;

include!("support/library_notes.rs");

#[test]
fn notes_of_what_was_left_out_come_first() {
    let plain = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect width="10" height="10"/></svg>"##;
    let mut loaded = load("Kit.svg", plain).unwrap();
    let damaged = "the file was read up to an error (undefined): what follows it was left out";
    let left_out = vectorcraft_pdf::OFF_ARTBOARD_NOTE;
    let preview = "this file's PostScript couldn't be read (undefined): its preview is shown";
    let unread = "this file's editing data can't be read: it opened as plain artwork";
    let stale = "this file was changed in another app after it was saved with its editing data: it opened as plain artwork";
    let given = ["a font", damaged, "a color profile", left_out, preview, unread, stale];
    for format in ["eps", "ai", "ait"] {
        loaded.warnings = given.map(String::from).to_vec();
        loaded.format = crate::cmd::fileio::format(format).unwrap();
        assert_eq!(loaded.take_library_notes(), [damaged, left_out, preview, unread, stale, "a font", "a color profile"], "{format}");
    }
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
