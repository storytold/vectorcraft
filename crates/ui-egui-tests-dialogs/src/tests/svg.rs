//! SVGZ in the app: Place takes it, and a .svgz name (Export As SVG, Save As) writes it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use craft::host::{Host, Picked, ScriptedFiles};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::nativeoptions::answer;
use super::picks::{open_dialogs, poll};
use crate::{Services, VectorcraftApp, io};

include!("../../../ui-egui/src/tests/support/tests/svg.rs");

/// Answers each step a save or an export leaves open, in whatever order it asks: the save panel
/// with the path [`app`] picks and each options dialog with OK.
pub(crate) fn finish(app: &mut VectorcraftApp) {
    for _ in 0..4 {
        picked(app);
        if open_dialogs(app).is_empty() {
            return;
        }
        answer(app, &[], true);
    }
}

#[test]
fn svgz_places_like_svg() {
    let (mut app, _) = app("/tmp/unused.svg");
    let svg = app.session.execute("document.serialize", &json!({"format": "svg"})).unwrap()["text"].as_str().unwrap().to_string();
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    io::place_bytes(&mut app, "art.svgz", &vectorcraft_svg::compress(&svg)).unwrap();
    assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1, "the rectangle was placed");
}

#[test]
fn a_svgz_name_writes_compressed_svg() {
    let (mut app, written) = app("/tmp/art.svgz");
    // Export As SVG, named .svgz in the save panel.
    app.run("file.export.svg", Value::Null).unwrap();
    finish(&mut app);
    let (path, bytes) = written.borrow()[0].clone();
    assert_eq!(path, "/tmp/art.svgz");
    assert!(vectorcraft_svg::text_of(&bytes).unwrap().contains("<style>"), "the SVG Options apply");
    assert!(vectorcraft_svg::is_svgz(&bytes));
    // Save As .svgz asks for SVG Options, then saves compressed and keeps the path.
    assert_eq!(app.run("file.saveAs", Value::Null).unwrap()["pending"], "fileDialog");
    picked(&mut app);
    assert_eq!(open_dialogs(&app).len(), 1, "SVG Options");
    answer(&mut app, &[], true);
    assert!(vectorcraft_svg::is_svgz(&written.borrow()[1].1));
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some("/tmp/art.svgz"));
}
