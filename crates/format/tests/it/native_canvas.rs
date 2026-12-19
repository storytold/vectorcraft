//! `.vectorcraft` and the document's canvas: an infinite canvas keeps art past a standard
//! canvas's limit through a save and a read, and is not written for versions that would remove it.

use craft_geom::{PathData, Point, SubPath};
use serde_json::Value;
use vectorcraft_doc::{Appearance, CanvasKind, Document, MAX_COORD, Node, NodeKind};
use vectorcraft_format::{FormatError, INFINITE_CANVAS_SINCE, SaveOptions, VERSION, load_file, save_with};

/// An infinite-canvas document holding a short line from `(x, -x)`, with its ruler origin there.
fn far_doc(x: f64) -> (Document, vectorcraft_doc::NodeId) {
    let mut d = Document::new(100.0, 100.0);
    d.canvas = CanvasKind::Infinite;
    let line = PathData::single(SubPath::polyline(&[Point::new(x, -x), Point::new(x + 0.125, -x)], false));
    let id = d.alloc_id();
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, Node::path(id, line, Appearance::default_art())).unwrap();
    d.ruler_origin = Point::new(x, -x);
    (d, id)
}

#[test]
fn an_infinite_canvas_keeps_far_art_through_a_save_and_a_read() {
    let (d, id) = far_doc(9.0e8);
    assert!(9.0e8 > MAX_COORD, "the art lies past a standard canvas");
    for compress in [false, true] {
        let bytes = save_with(&d, &SaveOptions { compress, ..SaveOptions::default() }).unwrap();
        let back = load_file(&bytes).unwrap();
        assert!(back.depth_notes.is_empty(), "nothing was removed: {:?}", back.depth_notes);
        assert_eq!(back.info.version, VERSION);
        assert_eq!(back.doc.canvas, CanvasKind::Infinite);
        let NodeKind::Path { path, .. } = &back.doc.node(id).unwrap().kind else { panic!("not a path") };
        assert_eq!(path.subpaths[0].anchors[1].p, Point::new(9.0e8 + 0.125, -9.0e8), "far coordinates keep their precision");
        assert_eq!(back.doc.ruler_origin, Point::new(9.0e8, -9.0e8));
    }
}

#[test]
fn a_standard_canvas_writes_no_canvas_key_and_still_drops_far_art() {
    let (mut d, id) = far_doc(9.0e8);
    let infinite = save_with(&d, &SaveOptions::default()).unwrap();
    let json: Value = serde_json::from_slice(vectorcraft_format::json_part(&infinite)).unwrap();
    assert_eq!(json["document"]["canvas"], "infinite");
    d.canvas = CanvasKind::Standard;
    let standard = save_with(&d, &SaveOptions::default()).unwrap();
    let json: Value = serde_json::from_slice(vectorcraft_format::json_part(&standard)).unwrap();
    assert!(json["document"].get("canvas").is_none(), "a standard canvas's file is as before");
    let back = load_file(&standard).unwrap();
    assert!(back.doc.node(id).is_none(), "a standard canvas removes the far line");
    assert_eq!(back.depth_notes.len(), 1, "{:?}", back.depth_notes);
    assert!(back.depth_notes[0].contains(&format!("more than {MAX_COORD} pt")), "{:?}", back.depth_notes);
}

#[test]
fn an_infinite_canvas_is_not_saved_for_versions_that_would_remove_its_far_art() {
    let (d, _) = far_doc(10.0);
    for version in 1..INFINITE_CANVAS_SINCE {
        let saved = save_with(&d, &SaveOptions { version, ..SaveOptions::default() });
        assert!(matches!(saved, Err(FormatError::InfiniteCanvasTooOld(v)) if v == version), "v{version}: {saved:?}");
    }
    let mut standard = d.clone();
    standard.canvas = CanvasKind::Standard;
    assert!(save_with(&standard, &SaveOptions { version: INFINITE_CANVAS_SINCE - 1, ..SaveOptions::default() }).is_ok());
    assert!(save_with(&d, &SaveOptions { version: INFINITE_CANVAS_SINCE, ..SaveOptions::default() }).is_ok());
}
