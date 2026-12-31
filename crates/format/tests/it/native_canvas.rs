//! `.vectorcraft` and the document's canvas: an infinite canvas keeps art past a standard
//! canvas's limit through a save and a read, and is not written for versions that would remove it.

use craft_geom::{PathData, Point, SubPath};
use serde_json::Value;
use vectorcraft_doc::{Appearance, CanvasKind, Document, MAX_COORD, Node, NodeKind};
use vectorcraft_format::{FormatError, INFINITE_CANVAS_SINCE, LIVE_STAR_SINCE, SaveOptions, VERSION, load_file, save, save_with};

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
    let limit = format!("(more than {MAX_COORD} pt from the origin)");
    assert_eq!(
        back.depth_notes,
        [format!("1 object beyond the canvas {limit} was removed"), format!("the ruler origin lay beyond the canvas {limit} and was reset")]
    );
}

/// A file whose artboards all reach beyond the canvas can't be read, so none is written. With another
/// artboard in range the file is written, and tells that reading it removes the far one.
#[test]
fn a_document_whose_artboards_all_reach_beyond_the_canvas_is_not_saved() {
    let mut d = Document::new(MAX_COORD, 100.0);
    let save_to_end = |d: &Document| save_with(d, &SaveOptions::default());
    assert!(load_file(&save_to_end(&d).unwrap()).is_ok(), "an artboard that ends at the limit");
    d.artboards[0].rect.x1 = MAX_COORD + 1.0;
    assert!(matches!(save_to_end(&d), Err(FormatError::ArtboardsBeyondCanvas(limit)) if limit == MAX_COORD));
    // For a program that takes the JSON itself.
    let kept = save_with(&d, &SaveOptions { artboards_beyond_canvas: true, ..SaveOptions::default() }).unwrap();
    let json: Value = serde_json::from_slice(vectorcraft_format::json_part(&kept)).unwrap();
    assert_eq!(json["document"]["artboards"][0]["rect"]["x1"], MAX_COORD + 1.0);

    let mut near = d.artboards[0].clone();
    near.id += 1;
    near.rect.x1 = 100.0;
    d.artboards.push(near);
    assert_eq!(load_file(&save_to_end(&d).unwrap()).unwrap().doc.artboards.len(), 1);

    d.artboards.truncate(1);
    d.canvas = CanvasKind::Infinite;
    assert!(load_file(&save_to_end(&d).unwrap()).is_ok(), "an infinite canvas holds it");
}

/// Without a version asked for, a standard canvas is written as version 5 and reads back as a
/// current file, and an infinite canvas is written as version 6.
#[test]
fn a_save_without_a_version_writes_5_for_a_standard_canvas_and_6_for_an_infinite_one() {
    let (infinite, _) = far_doc(10.0);
    let mut standard = infinite.clone();
    standard.canvas = CanvasKind::Standard;
    for (d, want) in [(&standard, LIVE_STAR_SINCE), (&infinite, INFINITE_CANVAS_SINCE)] {
        for bytes in [save(d, false), save_with(d, &SaveOptions::for_doc(d)).unwrap()] {
            let info = load_file(&bytes).unwrap().info;
            assert_eq!(info.version, want, "{:?}", d.canvas);
            assert!(!info.is_old(), "{:?}", d.canvas);
        }
    }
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
