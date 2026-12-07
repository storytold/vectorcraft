//! #1636: the key anchor. When multiple anchors are selected with Direct Selection,
//! clicking an already-selected anchor point without modifiers designates it as the key anchor;
//! Align moves the other points to it, Distribute with a spacing places them from it, and it stays in place.
//! Deselecting, pressing Escape, or clicking canvas clears the key anchor designation.

use serde_json::json;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn path(s: &mut Session, d: &str) -> NodeId {
    NodeId(s.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap())
}

fn pts(s: &Session, id: NodeId) -> Vec<(f64, f64)> {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchors().map(|(_, _, a)| (a.p.x, a.p.y)).collect()
}

fn key_anchor(s: &Session) -> Option<(NodeId, (usize, usize))> {
    s.doc().unwrap().selection.key_anchor
}

/// A Direct Selection click at (`x`, `y`), with Shift when `shift`.
fn click(s: &mut Session, x: f64, y: f64, shift: bool) {
    let (v, mods) = (ViewInfo::default(), Mods { shift, ..Default::default() });
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), v).unwrap();
    }
}

#[test]
fn clicking_an_already_selected_anchor_makes_it_the_key_anchor() {
    let mut s = session();
    let id = path(&mut s, "M100 40 L200 60 L150 160 Z");
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    // 1st click selects point (0, 0) alone.
    click(&mut s, 100.0, 40.0, false);
    assert_eq!(key_anchor(&s), None, "one point: no key anchor");
    // Shift-click adds point (0, 2) to selection. No key anchor yet.
    click(&mut s, 150.0, 160.0, true);
    assert_eq!(key_anchor(&s), None, "Shift-click only adds to selection");
    // Shift-click adds point (0, 1) to selection. No key anchor yet.
    click(&mut s, 200.0, 60.0, true);
    assert_eq!(key_anchor(&s), None, "Shift-click only adds to selection");

    // Clicking an already-selected anchor without modifiers designates it as the Key Anchor.
    click(&mut s, 200.0, 60.0, false);
    assert_eq!(key_anchor(&s), Some((id, (0, 1))), "clicking selected anchor designates key anchor");
    let inspect = s.execute("document.inspect", &json!({})).unwrap();
    assert_eq!(inspect["keyAnchor"], json!({"id": id.0, "anchor": [0, 1]}));

    // Clicking the key anchor again cancels the key anchor.
    click(&mut s, 200.0, 60.0, false);
    assert_eq!(key_anchor(&s), None, "clicking key anchor again cancels it");
    let inspect = s.execute("document.inspect", &json!({})).unwrap();
    assert!(inspect["keyAnchor"].is_null());

    // Clicking another selected anchor designates that one as the key anchor.
    click(&mut s, 150.0, 160.0, false);
    assert_eq!(key_anchor(&s), Some((id, (0, 2))));

    // Pressing Escape cancels the key anchor designation while keeping points selected.
    s.tool_key(vectorcraft_tools::ToolKey::Escape, Mods::default(), ViewInfo::default()).unwrap();
    assert_eq!(key_anchor(&s), None, "Escape cancels key anchor");
    let sel = &s.doc().unwrap().selection;
    assert_eq!(sel.anchors.get(&id).map(|a| a.len()), Some(3), "points remain selected");

    // Designate key anchor:
    click(&mut s, 150.0, 160.0, false);
    assert_eq!(key_anchor(&s), Some((id, (0, 2))));

    // Canvas click clears selection and key anchor.
    click(&mut s, 500.0, 500.0, false); // canvas click
    assert_eq!(key_anchor(&s), None, "canvas click clears key anchor");
    assert!(s.doc().unwrap().selection.is_empty(), "canvas click clears selection");

    // Re-select multiple anchors:
    click(&mut s, 100.0, 40.0, false); // select (0, 0)
    click(&mut s, 200.0, 60.0, true); // add (0, 1)
    assert_eq!(key_anchor(&s), None);
    click(&mut s, 200.0, 60.0, false); // make (0, 1) key anchor
    assert_eq!(key_anchor(&s), Some((id, (0, 1))));

    // Shift-click on the key anchor deselects it, clearing the key anchor.
    click(&mut s, 200.0, 60.0, true);
    assert_eq!(key_anchor(&s), None, "deselecting key anchor clears it");
}

#[test]
fn align_moves_the_other_points_to_the_key_anchor() {
    let mut s = session();
    let id = path(&mut s, "M100 40 L200 60 L150 160 L60 120 Z");
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
    assert_eq!(key_anchor(&s), None, "set selects no key anchor");
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    assert_eq!(key_anchor(&s), Some((id, (0, 2))));

    // Horizontal Left aligns other selected points to key anchor's x (150).
    s.execute("object.align", &json!({"horizontal": "left"})).unwrap();
    assert_eq!(pts(&s, id), [(150.0, 40.0), (150.0, 60.0), (150.0, 160.0), (60.0, 120.0)], "to the key anchor's x");

    // Vertical Bottom aligns other selected points to key anchor's y (160).
    s.execute("object.align", &json!({"vertical": "bottom"})).unwrap();
    assert_eq!(pts(&s, id), [(150.0, 160.0), (150.0, 160.0), (150.0, 160.0), (60.0, 120.0)], "the key anchor stays");

    let steps = super::history(&s);
    s.execute("object.align", &json!({"vertical": "top"})).unwrap();
    assert_eq!(super::history(&s), steps, "nothing moved: no undo step");

    // `to: "selection"` aligns to the points' collective bounds instead.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 3]], "mode": "add"})).unwrap();
    s.execute("object.align", &json!({"horizontal": "left", "to": "selection"})).unwrap();
    assert_eq!(pts(&s, id).iter().map(|p| p.0).collect::<Vec<_>>(), [60.0; 4]);
}

#[test]
fn align_commands_across_paths_without_moving_key_anchor() {
    let mut s = session();
    let a = path(&mut s, "M100 100 L200 100 L200 200 Z");
    let b = path(&mut s, "M300 300 L400 350 Z");
    // Select point (0, 1) on path a (at 200, 100) and point (0, 0) on path b (at 300, 300).
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    // Set point (0, 1) of a as the key anchor.
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    assert_eq!(key_anchor(&s), Some((a, (0, 1))));

    // Align Horizontal Center: point (0, 0) of b moves to x=200, while point on a does not move!
    s.execute("object.align", &json!({"horizontal": "center"})).unwrap();
    assert_eq!(pts(&s, a)[1], (200.0, 100.0), "key anchor on a does not move");
    assert_eq!(pts(&s, b)[0].0, 200.0, "survivor point on b aligned to key anchor x");
    assert_eq!(pts(&s, b)[1], (400.0, 350.0), "unselected point on b was not moved");

    // Align Vertical Center / Middle: point (0, 0) of b moves to y=100.
    s.execute("object.align", &json!({"vertical": "center"})).unwrap();
    assert_eq!(pts(&s, a)[1], (200.0, 100.0), "key anchor on a still did not move");
    assert_eq!(pts(&s, b)[0].1, 100.0, "survivor point on b aligned to key anchor y");
}

#[test]
fn single_step_undo_redo_for_key_anchor_alignment() {
    let mut s = session();
    let a = path(&mut s, "M100 100 L200 150 Z");
    let b = path(&mut s, "M300 300 L400 350 Z");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 0]})).unwrap();

    let initial_a = pts(&s, a);
    let initial_b = pts(&s, b);

    // Run align:
    s.execute("object.align", &json!({"horizontal": "right"})).unwrap();
    assert_eq!(pts(&s, a)[0], (100.0, 100.0), "key anchor did not move");
    assert_eq!(pts(&s, b)[0].0, 100.0, "survivor moved to key anchor x");

    // Undo reverts to initial in one step:
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pts(&s, a), initial_a, "undo restored a");
    assert_eq!(pts(&s, b), initial_b, "undo restored b");

    // Redo re-aligns in one step:
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(pts(&s, a)[0], (100.0, 100.0));
    assert_eq!(pts(&s, b)[0].0, 100.0);
}

#[test]
fn distribute_with_a_spacing_places_the_points_from_the_key_anchor() {
    let mut s = session();
    let id = path(&mut s, "M10 10 L20 50 L100 30 L60 90");
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    s.execute("object.distributeSpacing", &json!({"axis": "horizontal", "spacing": 20})).unwrap();
    assert_eq!(pts(&s, id), [(60.0, 10.0), (80.0, 50.0), (100.0, 30.0), (60.0, 90.0)], "20 apart, outward from the key anchor");
    s.execute("object.distribute", &json!({"vertical": "center", "spacing": 5})).unwrap();
    assert_eq!(pts(&s, id), [(60.0, 25.0), (80.0, 35.0), (100.0, 30.0), (60.0, 90.0)], "in their order along y, from y 30");
    // Without a spacing, Distribute spaces the points between the first and the last.
    s.execute("object.distribute", &json!({"horizontal": "center"})).unwrap();
    assert_eq!(pts(&s, id)[1].0, 80.0);
}

#[test]
fn the_key_anchor_goes_when_it_can_no_longer_be_one() {
    let mut s = session();
    let a = path(&mut s, "M100 40 L200 60 L150 160 Z");
    let b = path(&mut s, "M300 300 L400 300");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    s.execute("select.key", &json!({"id": b.0, "anchor": [0, 1]})).unwrap();
    assert_eq!(key_anchor(&s), Some((b, (0, 1))), "a point of another path");
    assert!(s.doc().unwrap().selection.has_key());
    let r = s.execute("select.key", &json!({})).unwrap();
    assert_eq!((r["key"].clone(), r.get("keyAnchor")), (json!(null), None), "select.key {{}} cancels it");
    assert_eq!(key_anchor(&s), None);
    let r = s.execute("select.key", &json!({"id": b.0, "anchor": [0, 1]})).unwrap();
    assert_eq!(r["keyAnchor"], json!({"id": b.0, "anchor": [0, 1]}));
    // Deleting the key anchor's path leaves no key anchor.
    s.execute("edit.clear", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(key_anchor(&s), None);
    // A key object replaces a key anchor.
    let c = path(&mut s, "M500 500 L600 500");
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    assert_eq!(key_anchor(&s), Some((a, (0, 1))), "beside a path selected whole");
    s.execute("select.key", &json!({"id": c.0})).unwrap();
    let sel = &s.doc().unwrap().selection;
    assert_eq!((sel.key, sel.key_anchor), (Some(c), None));
    // Type selected whole has no points to align, so one anchor beside it is no key anchor.
    let t = NodeId(s.execute("text.create", &json!({"x": 40, "y": 400, "size": 12, "text": "Key"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    assert_eq!(key_anchor(&s), None);
}

#[test]
fn select_key_rejects_an_anchor_that_cannot_be_the_key() {
    let mut s = session();
    let a = path(&mut s, "M100 40 L200 60 L150 160 Z");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    let err = |s: &mut Session, p: serde_json::Value| s.execute("select.key", &p).expect_err(&p.to_string()).to_string();
    assert!(err(&mut s, json!({"id": a.0, "anchor": [0, 0]})).contains("select another anchor point"), "the only point");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 9]], "mode": "add"})).unwrap();
    assert_eq!(key_anchor(&s), None, "a point the path does not have");
    assert!(err(&mut s, json!({"id": a.0, "anchor": [0, 0]})).contains("select another anchor point"), "the only point on the path");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    assert!(err(&mut s, json!({"id": a.0, "anchor": [0, 2]})).contains("is not a selected anchor point"));
    assert!(err(&mut s, json!({"id": a.0, "anchor": [0, 9]})).contains("is not a selected anchor point"));
    assert!(err(&mut s, json!({"id": a.0, "anchor": [0]})).contains("expected [subpath, anchor]"));
    assert!(err(&mut s, json!({"id": a.0, "anchor": [0, -1]})).contains("non-negative integer"));
    assert!(err(&mut s, json!({"anchor": [0, 1]})).contains("needs `id`"));
    assert!(err(&mut s, json!({"id": a.0, "anchor": [0, 1], "guide": 0})).contains("not both"));
    // A selected segment's ends are not selected anchor points.
    s.execute("select.segments", &json!({"id": a.0, "segments": [[0, 0]], "mode": "set"})).unwrap();
    assert!(err(&mut s, json!({"id": a.0, "anchor": [0, 0]})).contains("is not a selected anchor point"));
    assert_eq!(key_anchor(&s), None, "the key stays as it was");
}

#[test]
fn a_rejected_select_key_keeps_the_key_anchor() {
    let mut s = session();
    let a = path(&mut s, "M100 40 L200 60 L150 160 Z");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 9]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 1]], "mode": "add"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    assert_eq!(key_anchor(&s), Some((a, (0, 1))));
    // [0, 9] is in the selection but not on the path.
    let err = s.execute("select.key", &json!({"id": a.0, "anchor": [0, 9]})).expect_err("a point the path does not have").to_string();
    assert!(err.contains("is not a selected anchor point"), "{err}");
    assert_eq!(key_anchor(&s), Some((a, (0, 1))), "the key stays as it was");
}

const SQUARE: &str = "M10 10 L90 10 L90 90 L10 90 Z";

/// Path `d`, with `anchors` direct-selected and `key` the key anchor.
fn keyed(s: &mut Session, d: &str, anchors: serde_json::Value, key: [usize; 2]) -> NodeId {
    let id = path(s, d);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": anchors, "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": key})).unwrap();
    id
}

/// Where the key anchor is, to the nearest point; `None` without one.
fn key_at(s: &Session) -> Option<(f64, f64)> {
    let st = s.doc().unwrap();
    st.selection.key_anchor_point(&st.doc).map(|p| (p.x.round(), p.y.round()))
}

/// An open path of 11 anchors from (0, 0) to (100, 0), 10 pt apart.
fn eleven() -> String {
    std::iter::once("M0 0".to_string()).chain((1..=10).map(|i| format!("L{} 0", i * 10))).collect::<Vec<_>>().join(" ")
}

#[test]
fn remove_anchor_point_keeps_the_key_anchor_on_its_point() {
    let mut s = session();
    let id = keyed(&mut s, SQUARE, json!([[0, 1], [0, 2]]), [0, 2]);
    s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 0})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), Some((90.0, 90.0))), "the anchors after the removed one move down one");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 2))), Some((90.0, 90.0))), "undo puts the key back on its anchor");
}

#[test]
fn remove_anchor_point_on_live_corners_keeps_the_key_anchor_on_its_corner() {
    let mut s = session();
    let id = path(&mut s, SQUARE);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10, "corners": [1]})).unwrap();
    // Corner 1 is drawn with anchors 1 and 2, so the bottom-right corner (90, 90) is anchor 3.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    assert_eq!(key_at(&s), Some((90.0, 90.0)));
    s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 0})).unwrap();
    assert_eq!(key_at(&s), Some((90.0, 90.0)), "{:?}", key_anchor(&s));
}

#[test]
fn remove_anchor_points_clears_the_key_anchor_they_remove() {
    let mut s = session();
    let other = path(&mut s, "M300 300 L400 300");
    let id = path(&mut s, SQUARE);
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "add"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
    s.execute("path.removeAnchors", &json!({})).unwrap();
    assert_eq!(key_anchor(&s), None, "the key anchor was removed, at {:?}", key_at(&s));
}

#[test]
fn simplify_of_a_whole_path_clears_the_key_anchor() {
    let mut s = session();
    let id = keyed(&mut s, &eleven(), json!([[0, 1], [0, 9]]), [0, 1]);
    let r = s.execute("object.path.simplify", &json!({"tolerance": 1})).unwrap();
    assert_eq!(r["after"], json!(2), "{r}");
    assert_eq!(key_anchor(&s), None, "(10, 0) is gone; the key was at {:?}", key_at(&s));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), Some((10.0, 0.0))));
}

#[test]
fn simplify_of_a_whole_path_keeps_the_key_anchor_on_a_surviving_corner() {
    let mut s = session();
    let all: Vec<_> = (0..5).map(|i| json!([0, i])).collect();
    let id = keyed(&mut s, "M0 0 L50 0 L50 50 L50 75 L50 100", json!(all), [0, 1]);
    let r = s.execute("object.path.simplify", &json!({"tolerance": 1, "wholePaths": true})).unwrap();
    assert!(r["after"].as_u64().unwrap() < r["before"].as_u64().unwrap(), "{r}");
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), Some((50.0, 0.0))));
}

#[test]
fn simplify_keeps_the_key_on_a_corner_across_a_closed_paths_start() {
    for whole in [false, true] {
        let mut s = session();
        let all: Vec<_> = (0..5).map(|i| json!([0, i])).collect();
        let id = keyed(&mut s, "M0.0001 0 L100 0 L100 100 L0 100 L0 0 Z", json!(all), [0, 4]);
        let r = s.execute("object.path.simplify", &json!({"tolerance": 1, "wholePaths": whole})).unwrap();
        assert!(r["after"].as_u64().unwrap() < r["before"].as_u64().unwrap(), "{r}");
        assert_eq!(pts(&s, id)[0], (0.0, 0.0));
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 0))), Some((0.0, 0.0))));
    }
}

#[test]
fn simplify_of_all_selected_anchors_keeps_the_key_anchor_on_a_surviving_corner() {
    let mut s = session();
    let all: Vec<_> = (0..5).map(|i| json!([0, i])).collect();
    let id = keyed(&mut s, "M0 0 L50 0 L50 50 L50 75 L50 100", json!(all), [0, 1]);
    let r = s.execute("object.path.simplify", &json!({"tolerance": 1})).unwrap();
    assert!(r["after"].as_u64().unwrap() < r["before"].as_u64().unwrap(), "{r}");
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), Some((50.0, 0.0))));
}

#[test]
fn simplify_of_selected_segments_keeps_the_key_anchor_on_its_point() {
    let mut s = session();
    let id = keyed(&mut s, &eleven(), json!([[0, 0], [0, 1], [0, 2], [0, 3], [0, 4], [0, 5], [0, 9]]), [0, 9]);
    let r = s.execute("object.path.simplify", &json!({"tolerance": 1})).unwrap();
    assert_eq!(r["after"], json!(7), "{r}");
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 5))), Some((90.0, 0.0))));
}

#[test]
fn add_anchor_points_keeps_the_key_anchor_on_its_point() {
    let mut s = session();
    let id = keyed(&mut s, SQUARE, json!([[0, 1], [0, 2]]), [0, 2]);
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 4))), Some((90.0, 90.0))));
}

#[test]
fn simplify_anchors_keep_shape_maps_surviving_keys() {
    for (anchor, index) in [(0, 0), (10, 1)] {
        let mut s = session();
        let id = keyed(&mut s, &eleven(), json!([[0, 0], [0, 10]]), [0, anchor]);
        let at = key_at(&s);
        let r = s.execute("addon.cleanup.simplify", &json!({})).unwrap();
        assert_eq!(r["after"], json!(2), "{r}");
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, index))), at));
    }
}

#[test]
fn simplify_anchors_keep_shape_clears_the_key_anchor() {
    let mut s = session();
    let id = path(&mut s, SQUARE);
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    s.execute("addon.cleanup.simplify", &json!({})).unwrap();
    assert_eq!(key_anchor(&s), None, "(50, 10) is gone; the key was at {:?}", key_at(&s));
}

#[test]
fn remove_points_keep_shape_maps_keys_only_for_successful_removals() {
    for (anchor, index) in [(0, 0), (10, 8)] {
        let mut s = session();
        let id = keyed(&mut s, &eleven(), json!([[0, 0], [0, 1], [0, 5], [0, 10]]), [0, anchor]);
        let at = key_at(&s);
        let r = s.execute("addon.pathtools.removeKeepShape", &json!({})).unwrap();
        assert_eq!(r["removed"], json!(2), "{r}");
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, index))), at));
    }
}

#[test]
fn anchor_eraser_maps_surviving_keys_in_both_modes() {
    for plain in [false, true] {
        for (anchor, mapped) in [([0, 0], Some((0, 0))), ([0, 1], None), ([0, 9], Some((0, 8))), ([1, 1], Some((1, 1)))] {
            let mut s = session();
            let id = keyed(&mut s, &format!("{} M0 100 L100 100", eleven()), json!([[0, 0], [0, 10], anchor]), anchor);
            let at = key_at(&s);
            let r = s.execute("addon.pathtools.erase", &json!({"points": [[10, 0]], "diameter": 5, "plain": plain})).unwrap();
            assert_eq!(r["removed"], json!(1), "{r}");
            assert_eq!(key_anchor(&s), mapped.map(|r| (id, r)));
            assert_eq!(key_at(&s), mapped.and(at));
        }
    }
}

#[test]
fn merge_ends_maps_keys_on_each_side() {
    for insert in [false, true] {
        for key_on_b in [false, true] {
            let mut s = session();
            let a = path(&mut s, if insert { "M10 200 L90 200" } else { "M10 200 L50 200" });
            let b = path(&mut s, "M54 200 L90 240");
            let id = if key_on_b { b } else { a };
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
            s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
            let r = s.execute("addon.pathtools.mergeEdge", &json!({"a": a.0, "b": b.0, "at": [52, 200], "ends": true})).unwrap();
            assert_eq!(r["made"], json!("end"), "{r}");
            let index = if insert && !key_on_b { 2 } else { 1 };
            assert_eq!(key_anchor(&s), Some((id, (0, index))));
            assert_eq!(key_at(&s), Some(pts(&s, id)[index]));
        }
    }
}

#[test]
fn merge_edge_keeps_keys_on_untouched_subpaths_on_each_side() {
    for key_on_b in [false, true] {
        let mut s = session();
        let a = path(&mut s, "M100 100 L150 104 L200 100 L200 50 L100 50 Z M10 10 L30 10");
        let b = path(&mut s, "M200 100 L150 96 L100 100 L100 150 L200 150 Z M10 20 L30 20");
        let id = if key_on_b { b } else { a };
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[1, 0], [1, 1]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [1, 1]})).unwrap();
        let at = key_at(&s);
        let before = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
        let r = s.execute("addon.pathtools.mergeEdge", &json!({"a": a.0, "b": b.0, "at": [125, 100]})).unwrap();
        assert_eq!(r["made"], json!("edge"), "{r}");
        let after = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap();
        assert_ne!(before.subpaths.first(), after.subpaths.first());
        assert_eq!(before.subpaths.get(1), after.subpaths.get(1));
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (1, 1))), at));
    }
}

#[test]
fn remove_points_keep_shape_clears_the_key_anchor() {
    let mut s = session();
    let id = path(&mut s, SQUARE);
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    s.execute("addon.pathtools.removeKeepShape", &json!({})).unwrap();
    assert_eq!(key_anchor(&s), None, "the key anchor was removed, at {:?}", key_at(&s));
}

#[test]
fn add_points_to_segments_keeps_the_key_anchor_on_its_point() {
    let mut s = session();
    let id = keyed(&mut s, "M0 0 L100 0", json!([[0, 0], [0, 1]]), [0, 1]);
    s.execute("addon.pathtools.addPoints", &json!({"count": 3})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 4))), Some((100.0, 0.0))));
}

#[test]
fn add_points_at_crossings_clears_the_key_anchor() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L100 100");
    let b = path(&mut s, "M0 100 L100 0");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0], [0, 1]], "mode": "add"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    s.execute("addon.pathtools.crossings", &json!({})).unwrap();
    assert_eq!(key_anchor(&s), None, "the anchors were numbered again; the key was at {:?}", key_at(&s));
}

#[test]
fn shortening_a_path_clears_the_key_anchor() {
    let mut s = session();
    let id = keyed(&mut s, "M0 0 L50 0 L100 0", json!([[0, 0], [0, 1]]), [0, 1]);
    s.execute("addon.pathtools.extend", &json!({"id": id.0, "end": "end", "length": -60})).unwrap();
    assert_eq!(key_anchor(&s), None, "(50, 0) is gone; the key was at {:?}", key_at(&s));
}

#[test]
fn extending_either_end_keeps_the_key_anchor_on_its_point() {
    for (end, index) in [("end", 1), ("start", 2)] {
        let mut s = session();
        let id = keyed(&mut s, "M0 0 L50 0 L100 0", json!([[0, 0], [0, 1]]), [0, 1]);
        s.execute("addon.pathtools.extend", &json!({"id": id.0, "end": end, "length": 50})).unwrap();
        assert!(pts(&s, id).len() > 3, "{end}");
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, index))), Some((50.0, 0.0))), "{end}");
    }
}

#[test]
fn sliding_the_key_anchor_keeps_it_at_the_same_index() {
    let mut s = session();
    let id = keyed(&mut s, "M0 0 L50 0 L100 0", json!([[0, 0], [0, 1]]), [0, 1]);
    let before = key_at(&s);
    s.execute("addon.pathtools.slideAnchor", &json!({"id": id.0, "anchor": 1, "t": 0.5})).unwrap();
    assert_eq!(key_anchor(&s), Some((id, (0, 1))));
    assert_eq!(key_at(&s), Some(pts(&s, id)[1]));
    assert_ne!(key_at(&s), before);
}

#[test]
fn extending_a_path_with_coincident_ends_keeps_the_key_on_its_anchor() {
    for anchor in [0, 2] {
        let mut s = session();
        let id = keyed(&mut s, "M0 0 L50 0 L0 0", json!([[0, 0], [0, 2]]), [0, anchor]);
        s.execute("addon.pathtools.extend", &json!({"id": id.0, "end": "end", "length": 50})).unwrap();
        assert!(pts(&s, id).len() > 3);
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, anchor))), Some((0.0, 0.0))));
    }
}

#[test]
fn stretching_a_keyed_end_keeps_the_key_on_it() {
    for (end, anchor) in [("start", 0), ("end", 2)] {
        let mut s = session();
        let id = keyed(&mut s, "M0 0 L50 0 L100 0", json!([[0, 0], [0, 2]]), [0, anchor]);
        let before = key_at(&s);
        s.execute("addon.pathtools.extend", &json!({"id": id.0, "end": end, "length": 50, "mode": "bezier"})).unwrap();
        assert_eq!(key_anchor(&s), Some((id, (0, anchor))));
        assert_eq!(key_at(&s), Some(pts(&s, id)[anchor]));
        assert_ne!(key_at(&s), before);
    }
}

#[test]
fn trim_clears_the_key_anchor() {
    let mut s = session();
    path(&mut s, "M100 50 L100 150");
    path(&mut s, "M200 50 L200 150");
    keyed(&mut s, "M0 100 L300 100", json!([[0, 0], [0, 1]]), [0, 1]);
    s.execute("addon.pathtools.trim", &json!({"at": [250, 100]})).unwrap();
    assert_eq!(key_anchor(&s), None, "(300, 100) is gone; the key was at {:?}", key_at(&s));
}

#[test]
fn the_smooth_tool_clears_the_key_anchor() {
    let mut s = session();
    let zigzag: Vec<_> = (0..=40).map(|i| json!({"x": 100 + i * 5, "y": if i % 2 == 0 { 200 } else { 205 }})).collect();
    let id = NodeId(s.execute("path.create", &json!({"anchors": zigzag})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    s.execute("path.smoothRegion", &json!({"points": [[90, 200], [200, 200], [310, 200]]})).unwrap();
    assert!(pts(&s, id).len() < 41);
    assert_eq!(key_anchor(&s), None, "the anchors were refitted; the key was at {:?}", key_at(&s));
}

#[test]
fn the_smooth_tool_keeps_the_key_on_the_last_of_coincident_open_ends() {
    let mut s = session();
    let zigzag = std::iter::once("M100 200".to_string())
        .chain((1..=40).map(|i| format!("L{} {}", 100 + i * 5, if i % 2 == 0 { 200 } else { 205 })))
        .chain(["L300 300 L100 300 L100 200".to_string()])
        .collect::<Vec<_>>()
        .join(" ");
    let id = keyed(&mut s, &zigzag, json!([[0, 0], [0, 43]]), [0, 43]);
    let r = s.execute("path.smoothRegion", &json!({"points": [[150, 200], [200, 200], [250, 200]], "radius": 15})).unwrap();
    assert!(r["after"].as_u64().unwrap() < r["before"].as_u64().unwrap(), "{r}");
    assert_eq!(key_anchor(&s), Some((id, (0, pts(&s, id).len() - 1))));
    assert_eq!(key_at(&s), Some((100.0, 200.0)));
}

#[test]
fn the_smooth_tool_keeps_the_key_anchor_on_another_subpath() {
    let mut s = session();
    let zigzag = std::iter::once("M100 200".to_string())
        .chain((1..=40).map(|i| format!("L{} {}", 100 + i * 5, if i % 2 == 0 { 200 } else { 205 })))
        .collect::<Vec<_>>()
        .join(" ");
    let id = keyed(&mut s, &format!("{zigzag} M0 0 L50 0"), json!([[0, 0], [1, 1]]), [1, 1]);
    let r = s.execute("path.smoothRegion", &json!({"points": [[90, 200], [200, 200], [310, 200]]})).unwrap();
    assert_eq!(r["ids"], json!([id.0]), "{r}");
    assert!(r["after"].as_u64().unwrap() < r["before"].as_u64().unwrap(), "{r}");
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (1, 1))), Some((50.0, 0.0))));
    let sel = &s.doc().unwrap().selection;
    assert!(!sel.anchors.contains_key(&id));
    assert!(!sel.segments.contains_key(&id));
}

#[test]
fn a_new_point_count_for_a_star_clears_the_key_anchor() {
    let mut s = session();
    let id = NodeId(s.execute("shape.star", &json!({"cx": 200, "cy": 150, "radius1": 50, "radius2": 20})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "points": 6})).unwrap();
    assert_eq!(key_anchor(&s), None, "the star's anchors were laid out again; the key was at {:?}", key_at(&s));
}

#[test]
fn a_new_count_for_a_parametric_shape_clears_the_key_anchor() {
    let mut s = session();
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "star", "center": [200, 150], "width": 100, "height": 100})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "count": 6})).unwrap();
    assert_eq!(key_anchor(&s), None, "the shape's anchors were laid out again; the key was at {:?}", key_at(&s));
}

#[test]
fn cutting_a_live_corner_keeps_the_key_anchor_on_its_corner() {
    let mut s = session();
    let id = keyed(&mut s, SQUARE, json!([[0, 0], [0, 2]]), [0, 2]);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10, "corners": [1]})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 3))), Some((90.0, 90.0))), "corner 1 is drawn with two anchors");
}

#[test]
fn cutting_another_corner_keeps_the_key_anchor_on_its_end_of_a_cut_corner() {
    let mut s = session();
    let id = path(&mut s, SQUARE);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10, "corners": [1]})).unwrap();
    // Corner 1 is drawn with anchors 1 and 2; the key goes on the second of them.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    let at = key_at(&s);
    assert_eq!(at, Some((90.0, 20.0)));
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10, "corners": [0, 1]})).unwrap();
    // Corner 0 is drawn with the first anchor and the last, so corner 1 is still drawn with 1 and 2.
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 2))), at));
}

#[test]
fn parametric_shapes_preserve_keys_only_when_their_used_layout_stays() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "rectangle", "center": [200, 150], "width": 100, "height": 100, "radius": 10, "sliceStart": 40, "sliceEnd": 90}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    let before = pts(&s, id).len();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 200})).unwrap();
    assert_ne!(pts(&s, id).len(), before);
    assert_eq!(key_anchor(&s), None);

    for (kind, params) in [("ellipse", json!({"count": 9, "radius": 10})), ("arrow", json!({"count": 9, "sliceStart": 40}))] {
        let r = s.execute("addon.pathtools.shape.create", &json!({"kind": kind, "center": [200, 150], "width": 100, "height": 100})).unwrap();
        let id = NodeId(r["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
        let at = key_at(&s);
        let mut params = params;
        params["id"] = json!(id.0);
        s.execute("addon.pathtools.shape.set", &params).unwrap();
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), at));
    }
}

#[test]
fn whole_parametric_shapes_keep_keys_when_equal_slice_angles_change() {
    let mut s = session();
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "rectangle", "center": [200, 150]})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    let before = pts(&s, id);
    let at = key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceStart": 45, "sliceEnd": 45})).unwrap();
    assert_eq!(pts(&s, id), before);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), at));
}

#[test]
fn moving_a_parametric_shape_keeps_the_key_anchor() {
    let mut s = session();
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "star", "center": [200, 150], "width": 100, "height": 100})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    let (x, y) = key_at(&s).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "center": [210, 150]})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 3))), Some((x + 10.0, y))));
}

#[test]
fn widening_an_arrows_shaft_keeps_the_key_anchor_on_its_corner() {
    let mut s = session();
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "arrow", "center": [200, 150], "width": 100, "height": 100})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    let before = key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "b": 0.6})).unwrap();
    assert_eq!(key_anchor(&s), Some((id, (0, 3))));
    assert_eq!(key_at(&s), Some(pts(&s, id)[3]));
    assert_ne!(key_at(&s), before);
}

#[test]
fn a_new_hole_for_a_ring_keeps_the_key_anchor_on_its_outer_edge() {
    let mut s = session();
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "ring", "center": [200, 150], "width": 100, "height": 100})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    let at = key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "a": 0.3})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), at), "only the hole changed");
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "kind": "polygon"})).unwrap();
    assert_eq!(key_anchor(&s), None, "a polygon is drawn with other anchors");
}

#[test]
fn a_cut_corner_that_becomes_the_start_keeps_the_key_anchor_on_its_end() {
    let mut s = session();
    let id = path(&mut s, SQUARE);
    s.execute("object.setLiveShape", &json!({"id": id.0, "radius": 10, "corners": [1]})).unwrap();
    // Corner 1 is drawn with anchors 1 and 2; the key goes on the second, (90, 20).
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    assert_eq!(key_at(&s), Some((90.0, 20.0)));
    // Corner 1 becomes the outline's first anchor, drawn with the last anchor and the first.
    // The corner turns 135 degrees now, so its cut ends 24 pt from it: the key stays on the end
    // toward (90, 90).
    s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": 0})).unwrap();
    assert_eq!(key_at(&s), Some((90.0, 34.0)), "{:?}", key_anchor(&s));
}

#[test]
fn simplify_keeps_the_key_anchor_on_a_subpath_it_leaves_as_it_is() {
    let mut s = session();
    let all: Vec<_> = (0..3).map(|i| json!([0, i])).chain((0..3).map(|i| json!([1, i]))).collect();
    let id = keyed(&mut s, "M0 100 L100 100 L50 150 Z M0 0 L50 0 L100 0", json!(all), [0, 2]);
    let r = s.execute("object.path.simplify", &json!({"tolerance": 1})).unwrap();
    assert_eq!(r["after"], json!(5), "{r}");
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 2))), Some((50.0, 150.0))));
}

#[test]
fn simplify_keeps_the_key_anchor_on_the_end_of_an_open_path() {
    let mut s = session();
    let id = keyed(&mut s, &eleven(), json!([[0, 1], [0, 10]]), [0, 10]);
    let r = s.execute("object.path.simplify", &json!({"tolerance": 1})).unwrap();
    assert_eq!(r["after"], json!(2), "{r}");
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), Some((100.0, 0.0))));
}

#[test]
fn shortening_one_subpath_keeps_the_key_anchor_on_another() {
    let mut s = session();
    let id = keyed(&mut s, "M0 0 L50 0 L100 0 M0 100 L100 100", json!([[0, 0], [1, 1]]), [1, 1]);
    s.execute("addon.pathtools.extend", &json!({"id": id.0, "end": "end", "length": -60})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (1, 1))), Some((100.0, 100.0))), "the edit was on subpath 0");
}

#[test]
fn set_corners_keeps_the_key_anchor_on_its_corner() {
    let mut s = session();
    let id = keyed(&mut s, SQUARE, json!([[0, 1], [0, 2]]), [0, 2]);
    s.execute("addon.pathtools.cornerSet", &json!({"radius": 10})).unwrap();
    // Corners 1 and 2 are cut: corner 1 is drawn with anchors 1 and 2, corner 2 with 3 and 4.
    assert_eq!(key_anchor(&s), Some((id, (0, 3))));
}

#[test]
fn connecting_a_pencil_stroke_to_a_path_keeps_its_key_anchor_on_its_point() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L100 0");
    let b = keyed(&mut s, "M200 0 L300 0 M200 100 L300 100 L300 200 Z", json!([[1, 0], [1, 2]]), [1, 2]);
    s.execute(
        "path.freehand",
        &json!({"points": [[100, 0], [150, 0], [200, 0]], "extend": {"id": a.0, "end": "end"}, "connect": {"id": b.0, "end": "start"}, "keepSelected": false}),
    )
    .unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((b, (0, 2))), Some((300.0, 200.0))), "the subpath before it went");
}
