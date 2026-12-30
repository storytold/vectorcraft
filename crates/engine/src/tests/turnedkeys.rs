//! Edits of blend keys that Align to Path turns, with the coordinates where the canvas draws the
//! keys (`drawn`): the edited points land where they are sent, the others stay where they are
//! drawn, and each edit is one undo step.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::hit::drawn_object;

use crate::*;

include!("support/turnedkeys.rs");

/// The edge of a turned key gets an anchor where the canvas draws the edge, and an anchor that lies on it there keeps
/// its place on it. The edge moves along the spine's end, so the spine turns the key no further.
#[test]
fn an_edge_of_a_turned_key_takes_part_where_it_is_drawn() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let ends = json!([{"x": 250, "y": 280}, {"x": 250, "y": 400}]);
    let line = id_of(&s.execute("path.create", &json!({"anchors": ends, "closed": false})).unwrap());
    let at = drawn(&s, bar);
    let on_bottom = |i: usize| (at[i].y - 280.0).abs() < 1e-6;
    let edge = (0..4).find(|i| on_bottom(*i) && on_bottom((i + 1) % 4)).unwrap();
    let ends = [edge, (edge + 1) % 4];

    s.execute("select.anchors", &json!({"id": line.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let with = json!([{"id": bar.0, "splits": [[0, edge, 250, 280]]}]);
    s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 10, "drawn": true, "with": with})).unwrap();
    let mut want = at.clone();
    want.insert(edge + 1, Point::new(250.0, 290.0));
    assert_at(&drawn(&s, bar), &want, "a new anchor");
    s.execute("edit.undo", &json!({})).unwrap();

    s.execute("select.anchors", &json!({"id": bar.0, "anchors": ends.map(|i| [0, i]), "mode": "set"})).unwrap();
    let with = json!([{"id": line.0, "onEdges": [[0, 0, bar.0, 0, edge]], "select": false}]);
    s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 10, "drawn": true, "with": with})).unwrap();
    assert_at(&drawn(&s, bar), &with_moved(&at, &ends, (0.0, 10.0)), "the edge");
    assert_at(&drawn(&s, line), &[Point::new(250.0, 290.0), Point::new(250.0, 400.0)], "the line on it");
}

/// Transform Again of a move by stored offset leaves the edge of a turned key alone, which lies elsewhere on the canvas
/// than in the document.
#[test]
fn a_repeat_by_stored_offset_leaves_the_edge_of_a_turned_key() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let other = rect(&mut s, (420.0, 420.0), (40.0, 40.0));
    let [first, line] = [[(440, 420), (500, 420)], [(260, 250), (400, 250)]].map(|ends| {
        let ends = ends.map(|(x, y)| json!({"x": x, "y": y}));
        id_of(&s.execute("path.create", &json!({"anchors": ends, "closed": false})).unwrap())
    });
    let at = drawn(&s, other);
    let on_right = |i: usize| (at[i].x - 440.0).abs() < 1e-6;
    let edge = (0..4).find(|i| on_right(*i) && on_right((i + 1) % 4)).unwrap();
    let turned = drawn(&s, bar);

    s.execute("select.anchors", &json!({"id": first.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let with = json!([{"id": other.0, "splits": [[0, edge, 440, 420]]}]);
    s.execute("path.moveAnchors", &json!({"dx": 10, "dy": 0, "drawn": false, "with": with})).unwrap();
    assert_eq!(drawn(&s, other).len(), 5);
    s.execute("select.anchors", &json!({"id": line.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, line), &[Point::new(270.0, 250.0), Point::new(400.0, 250.0)], "the line");
    assert_at(&drawn(&s, bar), &turned, "the turned key");
}

/// A preview's params take `drawn` when an object they name, or one of the selection when they name
/// none, is drawn turned. A command without the param and a `drawn` already given stay as they are.
#[test]
fn a_preview_is_marked_drawn_by_the_objects_it_edits() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let doc = s.doc().unwrap().doc.clone();
    let of = |id: NodeId| {
        let mut selection = Selection::default();
        selection.add(id);
        selection
    };
    for (cmd, params, selected, marked) in [
        ("object.transform", json!({}), bar, true),
        ("object.transform", json!({}), plain, false),
        ("object.transform", json!({"ids": [plain.0, bar.0]}), plain, true),
        ("object.transform", json!({"ids": [plain.0]}), bar, false),
        ("path.moveAnchor", json!({"id": bar.0}), plain, true),
        ("path.moveHandles", json!({"handles": [{"id": plain.0}, {"id": bar.0}]}), plain, true),
        ("path.moveAnchors", json!({"meshPoints": [{"id": plain.0}]}), bar, true),
        ("path.reshapeSegment", json!({"id": plain.0, "with": [{"id": bar.0}]}), plain, true),
        ("object.transform", json!({"drawn": false}), bar, false),
        ("object.transform", json!({"drawn": null}), bar, false),
        ("object.transform", json!([bar.0]), bar, false),
        ("shape.rectangle", json!({}), bar, false),
    ] {
        let mut p = params.clone();
        crate::cmd::oncanvas::mark_drawn(cmd, &mut p, &doc, &of(selected));
        let mut want = params;
        if marked {
            want["drawn"] = json!(true);
        }
        assert_eq!(p, want, "{cmd}");
    }
}

/// A command run while type is being typed first keeps the typing as its own step. The turned key it
/// edits still keeps its placement.
#[test]
fn an_edit_of_a_turned_key_during_typing_keeps_its_turn() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    for real_time in [true, false] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let text = id_of(&s.execute("text.create", &json!({"x": 500, "y": 400, "text": "A", "size": 20})).unwrap());
        s.prefs.real_time_drawing = real_time;
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        let b = s.doc().unwrap().doc.bounds_of(&[text], false).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, b.x1 - 1.0, b.center().y), v).unwrap();
        }
        s.tool_text("B", v).unwrap();
        assert!(crate::cmd::typing_in_progress(&s), "real time {real_time}");
        let at = drawn(&s, bar);
        let to = at[1] + craft_geom::Vec2::new(0.0, 30.0);
        s.execute("path.moveAnchor", &json!({"id": bar.0, "anchor": 1, "x": to.x, "y": to.y, "drawn": true})).unwrap();
        assert_at(&drawn(&s, bar), &with_moved(&at, &[1], (0.0, 30.0)), &format!("real time {real_time}"));
        let labels: Vec<_> = s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
        assert_eq!(labels[labels.len() - 2], "Typing", "real time {real_time}: {labels:?}");
    }
}

#[test]
fn parametric_join_keeps_a_fixed_blend_key_in_the_drawn_frame() {
    use crate::cmd::parametric::{Kind, Part, Pick};
    for (part, end) in [(Part::Segment(0), "last"), (Part::Object, "first"), (Part::Anchor(0), "last")] {
        let mut s = session();
        let a = rect(&mut s, (50., 50.), (20., 20.));
        let line = id_of(&s.execute("path.create", &json!({"d":"M220 250 L280 250"})).unwrap());
        blend_round(&mut s, (a, Point::new(50., 50.)), (line, Point::new(250., 250.)), &[Point::new(250., 50.)]);
        let pick = Pick { part, ..Pick::object(line) };
        s.execute("parametric.edit", &json!({"action":"add","kind":Kind::Fix,"picks":[pick]})).unwrap();
        let tail = id_of(&s.execute("path.create", &json!({"d":"M250 400 L250 330"})).unwrap());
        let mut want = drawn(&s, tail);
        let mut key = drawn(&s, line);
        if end == "last" {
            key.reverse();
        }
        want.extend(key);
        s.execute("path.join", &json!({"ids":[tail,line],"ends":["last",end]})).unwrap();
        assert_at(&drawn(&s, tail), &want, "fixed key stays in place");
        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.redo", &json!({})).unwrap();
        assert_at(&drawn(&s, tail), &want, "redo keeps the same coordinates");
    }
}
