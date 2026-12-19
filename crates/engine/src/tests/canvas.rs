//! The document's canvas (`file.new` and `document.setup` `canvas`): an infinite canvas takes
//! coordinates past a standard canvas's limit, and a standard one keeps refusing them.

use serde_json::{Value, json};
use vectorcraft_doc::{CanvasKind, MAX_COORD, MAX_COORD_INFINITE};

use crate::*;

fn new_doc(canvas: &str) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "canvas": canvas})).unwrap();
    s
}

fn canvas(s: &Session) -> CanvasKind {
    s.doc().unwrap().doc.canvas
}

fn undo_labels(s: &Session) -> Vec<String> {
    s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect()
}

fn rect(s: &mut Session) -> Value {
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()
}

#[test]
fn file_new_takes_the_canvas_and_refuses_other_values() {
    assert_eq!(canvas(&new_doc("infinite")), CanvasKind::Infinite);
    assert_eq!(canvas(&new_doc("standard")), CanvasKind::Standard);
    assert_eq!(new_doc("infinite").execute("document.inspect", &json!({})).unwrap()["canvas"], "infinite");
    assert_eq!(new_doc("standard").execute("document.inspect", &json!({})).unwrap()["canvas"], "standard");
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    assert_eq!(canvas(&s), CanvasKind::Standard, "a new document is standard by default");
    for bad in [json!("Infinite"), json!("endless"), json!(true), json!(1)] {
        let e = s.execute("file.new", &json!({"canvas": bad})).unwrap_err().to_string();
        assert!(e.contains("canvas must be standard or infinite"), "{bad}: {e}");
    }
    // An infinite canvas keeps its artboards, whose sizes have a standard canvas's limits.
    let s = new_doc("infinite");
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
    for size in [json!({"width": 0}), json!({"height": -5}), json!({"width": MAX_COORD})] {
        let mut p = size.clone();
        p["canvas"] = json!("infinite");
        assert!(Session::new().execute("file.new", &p).is_err(), "{p}");
    }
}

#[test]
fn an_infinite_canvas_moves_art_past_the_standard_limit() {
    let far = 3.0 * MAX_COORD;
    let mut standard = new_doc("standard");
    rect(&mut standard);
    let e = standard.execute("object.move", &json!({"dx": far, "dy": 0})).unwrap_err().to_string();
    assert!(e.contains("out of range"), "{e}");
    let mut infinite = new_doc("infinite");
    rect(&mut infinite);
    infinite.execute("object.move", &json!({"dx": far, "dy": 0})).unwrap();
    let b = infinite.doc().unwrap().doc.bounds_of(&infinite.doc().unwrap().selection.objects, false).unwrap();
    assert!(b.x0 > MAX_COORD, "{b:?}");
    // Its own limit still holds.
    let e = infinite.execute("object.move", &json!({"dx": MAX_COORD_INFINITE, "dy": 0})).unwrap_err().to_string();
    assert!(e.contains("out of range"), "{e}");
}

#[test]
fn a_shape_drawn_far_out_needs_an_infinite_canvas() {
    let at = json!({"x": 2.0 * MAX_COORD, "y": 10, "width": 60, "height": 60});
    assert!(new_doc("standard").execute("shape.rectangle", &at).is_err());
    let mut s = new_doc("infinite");
    s.execute("shape.rectangle", &at).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1);
}

#[test]
fn the_canvas_limit_is_put_back_after_each_command() {
    let mut s = new_doc("infinite");
    rect(&mut s);
    s.execute("object.move", &json!({"dx": 1.0, "dy": 0})).unwrap();
    assert_eq!(crate::coord_limit(), MAX_COORD, "after a command that succeeded");
    assert!(s.execute("object.move", &json!({"dx": MAX_COORD_INFINITE, "dy": 0})).is_err());
    assert_eq!(crate::coord_limit(), MAX_COORD, "after a command that failed");
}

#[test]
fn document_setup_changes_the_canvas_in_one_undo_step() {
    let mut s = new_doc("standard");
    assert_eq!(s.execute("document.setup", &json!({})).unwrap()["canvas"], "standard");
    let r = s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    assert_eq!(r["canvas"], "infinite");
    assert_eq!(canvas(&s), CanvasKind::Infinite);
    assert_eq!(undo_labels(&s), ["Document Setup"]);
    // The same canvas again records nothing.
    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    assert_eq!(undo_labels(&s).len(), 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(canvas(&s), CanvasKind::Standard);
    let e = s.execute("document.setup", &json!({"canvas": "round"})).unwrap_err().to_string();
    assert!(e.contains("canvas must be standard or infinite"), "{e}");
    assert_eq!(canvas(&s), CanvasKind::Standard);
}

#[test]
fn an_infinite_canvas_becomes_standard_only_when_everything_is_within_its_limit() {
    let mut s = new_doc("infinite");
    rect(&mut s);
    s.execute("object.move", &json!({"dx": 2.0 * MAX_COORD, "dy": 0})).unwrap();
    let steps = undo_labels(&s).len();
    let e = s.execute("document.setup", &json!({"canvas": "standard"})).unwrap_err().to_string();
    assert!(e.contains("objects: 1"), "{e}");
    assert_eq!(canvas(&s), CanvasKind::Infinite);
    assert_eq!(undo_labels(&s).len(), steps, "nothing recorded");
    s.execute("object.move", &json!({"dx": -2.0 * MAX_COORD, "dy": 0})).unwrap();
    s.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
    assert_eq!(canvas(&s), CanvasKind::Standard);
}

#[test]
fn a_far_ruler_origin_or_slice_keeps_an_infinite_canvas() {
    let mut s = new_doc("infinite");
    s.edit("test", |d, _| {
        d.ruler_origin = craft_geom::Point::new(0.0, -2.0 * MAX_COORD);
        Ok(())
    })
    .unwrap();
    let e = s.execute("document.setup", &json!({"canvas": "standard"})).unwrap_err().to_string();
    assert!(e.contains("the ruler origin"), "{e}");
    s.edit("test", |d, _| {
        d.ruler_origin = craft_geom::Point::ZERO;
        let id = d.alloc_id();
        d.slices.push(vectorcraft_doc::Slice { id, rect: craft_geom::Rect::new(2.0 * MAX_COORD, 0.0, 2.0 * MAX_COORD + 10.0, 10.0), options: Default::default() });
        Ok(())
    })
    .unwrap();
    let e = s.execute("document.setup", &json!({"canvas": "standard"})).unwrap_err().to_string();
    assert!(e.contains("slices: 1"), "{e}");
    assert_eq!(canvas(&s), CanvasKind::Infinite);
}
