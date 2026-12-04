//! Stroke geometry from the Stroke panel's commands (`cmd/stroke.rs`): arrowhead alignment and
//! the width-profile presets.

use serde_json::json;
use vectorcraft_doc::{ArrowAlign, Arrowhead, StrokeLayer, WidthProfile};

use crate::*;

fn session_with_line() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let r = s.execute("shape.line", &json!({"x1": 10, "y1": 100, "x2": 150, "y2": 100})).unwrap();
    (s, NodeId(r["id"].as_u64().unwrap()))
}

fn stroke(s: &Session, id: NodeId) -> StrokeLayer {
    s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().clone()
}

#[test]
fn arrow_align_is_set_per_stroke_and_validated() {
    let (mut s, id) = session_with_line();
    assert_eq!(stroke(&s, id).arrow_align, ArrowAlign::Extend);
    s.execute("stroke.set", &json!({"endArrow": "TriangleOpen", "arrowAlign": "tip"})).unwrap();
    let st = stroke(&s, id);
    assert_eq!((st.end_arrow, st.arrow_align), (Some(vectorcraft_doc::Arrowhead::TriangleOpen), ArrowAlign::Tip));
    s.execute("stroke.set", &json!({"arrowAlign": "extend", "ids": [id.0]})).unwrap();
    assert_eq!(stroke(&s, id).arrow_align, ArrowAlign::Extend);
    assert!(s.execute("stroke.set", &json!({"arrowAlign": "middle"})).is_err());
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(stroke(&s, id).arrow_align, ArrowAlign::Tip);
}

#[test]
fn profiles_come_from_the_preset_catalogue() {
    let (mut s, id) = session_with_line();
    s.execute("stroke.set", &json!({"profile": "lens"})).unwrap();
    assert_eq!(stroke(&s, id).profile.map(|p| p.points), Some(vec![(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)]));
    s.execute("stroke.set", &json!({"profile": "pinch"})).unwrap();
    assert_eq!(stroke(&s, id).profile.map(|p| p.points), Some(vec![(0.0, 1.0, 1.0), (0.5, 0.25, 0.25), (1.0, 1.0, 1.0)]));
    s.execute("stroke.set", &json!({"profile": "uniform"})).unwrap();
    assert!(stroke(&s, id).profile.is_none(), "uniform is the plain stroke");
    assert!(s.execute("stroke.set", &json!({"profile": "zigzag"})).is_err());
    // The command's parameter choices match the selectable presets and arrowheads in order.
    let spec = command_specs().iter().find(|c| c.id == "stroke.set").unwrap();
    let profiles = spec.params.split_once("profile?: ").unwrap().1.split_once("|a saved profile's name").unwrap().0;
    let profiles: Vec<_> = profiles.split('|').map(|id| id.trim_matches('"')).collect();
    assert_eq!(profiles, WidthProfile::PRESETS.map(|p| p.id));
    assert!(spec.params.contains("arrowAlign"));
    let arrows = spec.params.split_once("endArrow?: ").unwrap().1.split_once("|null|").unwrap().0;
    let arrows: Vec<Arrowhead> = arrows.split('|').map(|name| serde_json::from_value(json!(name)).unwrap()).collect();
    assert_eq!(arrows, Arrowhead::ALL);
    s.execute("stroke.set", &json!({"endArrow": "TriangleOpen", "startArrow": "Diamond"})).unwrap();
    let st = stroke(&s, id);
    assert_eq!((st.start_arrow, st.end_arrow), (Some(Arrowhead::Diamond), Some(Arrowhead::TriangleOpen)));
    assert!(s.execute("stroke.set", &json!({"endArrow": "Arrow999"})).is_err());
    assert_eq!(stroke(&s, id).end_arrow, Some(Arrowhead::TriangleOpen), "a refused name changes nothing");
}

#[test]
fn the_notched_arrow_survives_the_native_format() {
    let (mut s, id) = session_with_line();
    s.execute("stroke.set", &json!({"startArrow": "NotchedArrow", "endArrow": "NotchedArrow"})).unwrap();
    let st = stroke(&s, id);
    assert_eq!((st.start_arrow, st.end_arrow), (Some(Arrowhead::NotchedArrow), Some(Arrowhead::NotchedArrow)));
    let doc = &s.doc().unwrap().doc;
    let text = String::from_utf8(vectorcraft_format::save(doc, true)).unwrap();
    assert_eq!(text.matches("\"NotchedArrow\"").count(), 2, "saved by name");
    let back = vectorcraft_format::load(text.as_bytes()).unwrap();
    assert_eq!(back.node(id).unwrap().appearance.stroke().unwrap(), &stroke(&s, id));
}

#[test]
fn arrow_align_and_profiles_survive_the_native_format() {
    let (mut s, id) = session_with_line();
    s.execute(
        "stroke.set",
        &json!({"startArrow": "CircleOpen", "endArrow": "Arrow", "arrowAlign": "tip", "profile": "lens", "dash": [0, 6], "cap": "round"}),
    )
    .unwrap();
    let doc = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(doc, false)).unwrap();
    assert_eq!(back.node(id).unwrap().appearance.stroke().unwrap(), &stroke(&s, id));
    // A stroke with the default alignment writes nothing new, so older builds read it unchanged.
    s.execute("stroke.set", &json!({"arrowAlign": "extend"})).unwrap();
    let text = String::from_utf8(vectorcraft_format::save(&s.doc().unwrap().doc, true)).unwrap();
    assert!(!text.contains("arrow_align"));
}
