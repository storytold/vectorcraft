//! Path Precision Tools' commands: each one undo step, bad params refused, and the tools' gestures
//! through the session.

use std::collections::{BTreeMap, BTreeSet};

use craft_geom::shapes::CornerKind;
use craft_geom::{AnchorKind, PathData, Point};
use serde_json::{Value, json};
use vectorcraft_addons::testing::brush::{anchors_beside_the_packed_steps, packed_stroke_with_a_long_sweep};
use vectorcraft_doc::{LiveCorners, LiveShape, NodeId};
use vectorcraft_tools::{Action, Overlay, PointerEvent, PointerKind};

use crate::{Session, ViewInfo};

include!("../../../../../engine/src/tests/support/cmd/addons/pathtools/tests.rs");

/// A circle of 16 anchors about (100, 100), radius 50, selected.
fn circle(s: &mut Session) -> NodeId {
    let e = id_of(&s.execute("shape.ellipse", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    s.execute("object.path.addAnchorPoints", &json!({})).unwrap();
    e
}

/// Direct-select anchors `anchors` (of subpath 0) of `id`.
fn select_anchors(s: &mut Session, id: NodeId, anchors: &[usize]) {
    s.select(|_, sel| {
        sel.set([id]);
        sel.anchors.insert(id, anchors.iter().map(|a| (0, *a)).collect::<BTreeSet<_>>());
    })
    .unwrap();
}

/// Each of `bad` is refused and leaves the document as it was.
fn refuses(s: &mut Session, cmd: &str, bad: &[Value]) {
    let (before, n) = (s.doc().unwrap().doc.clone(), steps(s));
    for p in bad {
        assert!(s.execute(cmd, p).is_err(), "{cmd} {p}");
    }
    assert_eq!(steps(s), n, "{cmd}");
    assert!(*s.doc().unwrap().doc == *before, "{cmd} changed the document");
}

#[test]
fn the_brush_removes_anchors_under_it_keeping_the_shape() {
    let mut s = session();
    let e = circle(&mut s);
    assert_eq!(path(&s, e).anchor_count(), 16);
    let bounds = path(&s, e).bounds().unwrap();
    let n = steps(&s);
    let r = s.execute("addon.pathtools.erase", &json!({"points": [[150, 40], [150, 160]], "diameter": 60, "tolerance": 100})).unwrap();
    let left = path(&s, e).anchor_count();
    assert!(left < 16 && left > 8, "{left}");
    assert_eq!(r["removed"], json!(16 - left));
    assert_eq!(steps(&s), n + 1, "one undo step");
    let b = path(&s, e).bounds().unwrap();
    assert!((b.x1 - bounds.x1).abs() < 2.5 && (b.y0 - bounds.y0).abs() < 0.01, "{b:?} vs {bounds:?}");
    // The anchors away from the brush stay: those on the left of the circle.
    assert!(path(&s, e).anchors().filter(|(_, _, a)| a.p.x < 100.0).count() >= 7);
    // A plain delete takes every anchor under it, whatever the shape.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("addon.pathtools.erase", &json!({"points": [[150, 40], [150, 160]], "diameter": 60, "plain": true})).unwrap();
    assert!(path(&s, e).anchor_count() > 0);
    assert!(path(&s, e).anchors().all(|(_, _, a)| a.p.x < 121.0));
    // Nothing under the brush: no step.
    let n = steps(&s);
    s.execute("addon.pathtools.erase", &json!({"points": [[390, 290]], "diameter": 5})).unwrap();
    assert_eq!(steps(&s), n);
    refuses(
        &mut s,
        "addon.pathtools.erase",
        &[
            json!({}),
            json!({"points": "x"}),
            json!({"points": [[1, "y"]]}),
            json!({"points": [[100, 100]], "diameter": 0}),
            json!({"points": [[100, 100]], "diameter": 3000}),
            json!({"points": [[100, 100]], "tolerance": 0}),
            json!({"points": [[100, 100]], "plain": "yes"}),
        ],
    );
}

#[test]
fn erasing_an_anchor_that_would_bend_an_unselected_path_past_the_canvas_is_refused() {
    let mut s = session();
    let anchors = json!([
        {"x": 3_999_900, "y": 0, "out": [4_000_080, 0]},
        {"x": 3_999_900, "y": 100},
        {"x": 3_999_900, "y": 200, "in": [4_000_080, 200]}
    ]);
    let id = id_of(&s.execute("path.create", &json!({"anchors": anchors, "closed": false})).unwrap());
    s.execute("select.none", &json!({})).unwrap();
    let (before, n) = (path(&s, id), steps(&s));
    // Removing the middle anchor puts both outward handles on the same segment.
    let params = json!({"ids": [id.0], "plain": true, "points": [[3_999_900, 100]], "diameter": 20});
    let error = s.execute("addon.pathtools.erase", &params).unwrap_err().to_string();
    assert!(error.contains("coordinates out of range"), "{error}");
    assert_eq!((path(&s, id), steps(&s)), (before, n));
}

#[test]
fn a_long_sweep_does_not_make_packed_steps_refuse_a_stroke() {
    let mut s = session();
    // Three anchors lie on the packed steps. The 12,000 anchors beside them fall in sub-grid
    // cells that omit the packed steps from their segment lists.
    let mut anchors = vec![(20.0, 500.0), (5.0, 5.0), (6.0, 5.0), (7.0, 6.0)];
    anchors.extend(anchors_beside_the_packed_steps().into_iter().skip(1));
    let id = line(&mut s, &anchors, false);
    select(&mut s, &[id]);
    let points: Vec<Value> = packed_stroke_with_a_long_sweep((100_000.0, 100_000.0)).into_iter().map(|(x, y)| json!([x, y])).collect();
    let n = steps(&s);
    let r = s.execute("addon.pathtools.erase", &json!({"points": points, "diameter": 0.1, "plain": true})).unwrap();
    assert_eq!(r["removed"], json!(3));
    assert_eq!(steps(&s), n + 1);
    // The 12,000 anchors beside the packed steps are the ones left.
    let left = path(&s, id);
    assert_eq!(left.anchor_count(), 12_000);
    assert_eq!(left.anchors().filter(|(_, _, a)| a.p.y == 500.0).count(), 12_000);
}

#[test]
fn a_canceled_stroke_changes_nothing() {
    let mut s = session();
    let e = circle(&mut s);
    let (before, n) = (s.doc().unwrap().doc.clone(), steps(&s));
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let r = vectorcraft_doc::cancel::scope(&token, None, || {
        s.execute("addon.pathtools.erase", &json!({"points": [[150, 40], [150, 160]], "diameter": 60, "plain": true}))
    });
    assert!(matches!(r, Err(crate::EngineError::Cancelled)), "{r:?}");
    assert_eq!(steps(&s), n);
    assert!(*s.doc().unwrap().doc == *before);
    assert_eq!(path(&s, e).anchor_count(), 16);
}

#[test]
fn the_brush_tool_is_one_undo_step_per_stroke() {
    let mut s = session();
    let e = circle(&mut s);
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("anchorEraserBrush", view).unwrap();
    assert_eq!(s.tool_id(), "anchorEraserBrush");
    s.set_tool_option("size", &json!(60));
    s.set_tool_option("tolerance", &json!(100));
    let n = steps(&s);
    for (k, y) in
        [(PointerKind::Down, 40.0), (PointerKind::Drag, 80.0), (PointerKind::Drag, 120.0), (PointerKind::Drag, 160.0), (PointerKind::Up, 160.0)]
    {
        s.pointer(&PointerEvent::new(k, 150.0, y), view).unwrap();
    }
    assert_eq!(steps(&s), n + 1);
    assert!(path(&s, e).anchor_count() < 16);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, e).anchor_count(), 16);
}

#[test]
fn extend_lengthens_and_shortens_an_end() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 100.0), (100.0, 100.0)], false);
    let n = steps(&s);
    s.execute("addon.pathtools.extend", &json!({"id": l.0, "end": "end", "length": 50})).unwrap();
    assert_eq!(path(&s, l).subpaths[0].anchors.last().unwrap().p, Point::new(150.0, 100.0));
    assert_eq!(steps(&s), n + 1);
    s.execute("addon.pathtools.extend", &json!({"id": l.0, "end": "start", "to": [-30, 120], "mode": "bezier"})).unwrap();
    assert!((path(&s, l).subpaths[0].anchors[0].p.x + 30.0).abs() < 1e-6);
    let r = s.execute("addon.pathtools.extend", &json!({"id": l.0, "end": "end", "length": -60})).unwrap();
    assert_eq!(r["length"], json!(-60.0));
    assert!((path(&s, l).length() - 120.0).abs() < 1e-3, "{}", path(&s, l).length());
    assert_eq!(steps(&s), n + 3);
    let sq = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap());
    refuses(
        &mut s,
        "addon.pathtools.extend",
        &[
            json!({"id": l.0, "end": "end"}),
            json!({"id": l.0, "end": "middle", "length": 5}),
            json!({"id": l.0, "end": "end", "length": 5, "to": [1, 1]}),
            json!({"id": l.0, "end": "end", "length": 5, "mode": "spiral"}),
            json!({"id": l.0, "end": "end", "length": -1000}),
            json!({"id": l.0, "end": "end", "length": 1e9}),
            json!({"id": l.0, "end": "end", "to": [1]}),
            json!({"id": l.0, "subpath": 3, "end": "end", "length": 5}),
            json!({"id": sq.0, "end": "end", "length": 5}),
            json!({"id": 99999, "end": "end", "length": 5}),
        ],
    );
}

#[test]
fn inspect_reads_the_path_under_a_point() {
    let mut s = session();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap());
    let v = s.execute("addon.pathtools.inspect", &json!({"id": r.0, "x": 99, "y": 1})).unwrap();
    assert_eq!((v["closed"].clone(), v["anchors"].clone()), (json!(true), json!(4)));
    assert!((v["length"].as_f64().unwrap() - 300.0).abs() < 1e-6 && (v["area"].as_f64().unwrap() - 5000.0).abs() < 1e-6);
    assert!((v["anchor"]["angle"].as_f64().unwrap() - 90.0).abs() < 1e-9);
    assert!(v["radius"].is_null());
    assert!(s.execute("addon.pathtools.inspect", &json!({"id": r.0, "x": 1})).is_err());
    assert!(s.execute("addon.pathtools.inspect", &json!({"id": r.0, "x": 1, "y": 1, "tolerance": -1})).is_err());
}

/// Measure Closest Distance measures from the upper of two paths to the lower, whichever order they
/// are named in, and shows the gap as the Measure & Inspect tool's measurement; the document does
/// not change.
#[test]
fn closest_distance_measures_from_the_upper_path_and_shows_it() {
    const C: &str = "addon.pathtools.closestDistance";
    let mut s = session();
    let mut rect = |x: i32, y: i32, w: i32, h: i32| {
        let id = id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap());
        (id, id.0)
    };
    let ((lower, lower_id), (upper, upper_id)) = (rect(0, 0, 100, 100), rect(130, 20, 50, 40));
    let ((far, _), (near, _)) = (rect(300, 200, 20, 20), rect(110, 0, 10, 10));
    let ((_, across), (inside, _)) = (rect(90, 90, 40, 40), rect(5, 40, 10, 10));
    select(&mut s, &[lower, upper]);
    let (before, n) = (s.doc().unwrap().doc.clone(), steps(&s));
    let v = s.execute(C, &json!({})).unwrap();
    let near_to = |v: &Value, want: f64| (v.as_f64().unwrap() - want).abs() < 1e-9;
    assert!(near_to(&v["distance"], 30.0) && near_to(&v["from"][0], 130.0) && near_to(&v["to"][0], 100.0), "{v}");
    assert!(near_to(&v["dx"], -30.0) && near_to(&v["dy"], 0.0), "{v}");
    assert_eq!(v["ids"], json!([upper_id, lower_id]));
    assert_eq!(steps(&s), n, "no undo step");
    assert!(*s.doc().unwrap().doc == *before, "the document changed");
    assert_eq!(s.tool_id(), "measureInspect");
    let shown = s.tool_options();
    assert!(near_to(&shown["distance"], 30.0) && near_to(&shown["x"], 130.0), "{shown}");
    for ids in [[lower_id, upper_id], [upper_id, lower_id]] {
        assert_eq!(s.execute(C, &json!({ "ids": ids })).unwrap(), v);
    }
    // Outlines that cross are 0 apart, and a path inside the other is measured to its outline.
    let v = s.execute(C, &json!({ "ids": [lower_id, across] })).unwrap();
    assert_eq!(v["distance"], json!(0.0));
    assert!(s.overlays(ViewInfo::default()).iter().any(|o| matches!(o, Overlay::Measure { .. })), "a gap of 0 shows");
    let v = s.execute(C, &json!({ "ids": [lower_id, inside.0] })).unwrap();
    assert!(near_to(&v["distance"], 5.0), "{v}");
    // Every member of a compound path counts: the nearer one is 10 pt away.
    select(&mut s, &[far, near]);
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    let v = s.execute(C, &json!({ "ids": [lower_id, compound.0] })).unwrap();
    assert!(near_to(&v["distance"], 10.0), "{v}");
    // Its farther member selected on its own is measured alone.
    select(&mut s, &[lower, far]);
    let v = s.execute(C, &json!({})).unwrap();
    assert!(near_to(&v["distance"], 200.0_f64.hypot(100.0)), "{v}");
    // One anchor counts as its point, and a path of 10,001 segments is refused.
    let point = line(&mut s, &[(50.0, -20.0)], false);
    let v = s.execute(C, &json!({ "ids": [lower_id, point.0] })).unwrap();
    assert!(near_to(&v["distance"], 20.0), "{v}");
    let shown = s.tool_options();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(point).unwrap().path_data_mut().unwrap().subpaths[0].anchors.clear();
    let refused = s.execute(C, &json!({ "ids": [lower_id, point.0] })).unwrap_err().to_string();
    assert!(refused.contains("a selected path has no anchors"), "{refused}");
    assert_eq!(s.tool_id(), "measureInspect");
    assert_eq!(s.tool_options(), shown);

    let zigzag: Vec<(f64, f64)> = (0..10_002).map(|i| (f64::from(i) * 0.01, if i % 2 == 0 { 300.0 } else { 301.0 })).collect();
    let long = line(&mut s, &zigzag, false);
    let refused = s.execute(C, &json!({ "ids": [lower_id, long.0] })).unwrap_err().to_string();
    assert!(refused.contains("more than 10000 segments"), "{refused}");
    select(&mut s, &[inside]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let layer = id_of(&s.execute("layer.new", &json!({})).unwrap());
    select(&mut s, &[lower, upper, layer]);
    refuses(
        &mut s,
        C,
        &[
            json!({}),
            json!({ "ids": [lower_id] }),
            json!({ "ids": [lower_id, lower_id] }),
            json!({ "ids": [lower_id, upper_id, compound.0] }),
            json!({ "ids": [lower_id, compound.0, near.0] }),
            json!({ "ids": [lower_id, group.0] }),
            json!({ "ids": [lower_id, 99999] }),
            json!({ "ids": "all" }),
        ],
    );
}

#[test]
fn smooth_corner_and_equalize_edit_the_selected_anchors_in_one_step_each() {
    let mut s = session();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap());
    select(&mut s, &[r]);
    let n = steps(&s);
    assert_eq!(s.execute("addon.pathtools.smooth", &json!({})).unwrap()["anchors"], json!(4));
    assert_eq!(path(&s, r).anchor_count(), 4);
    assert!(path(&s, r).anchors().all(|(_, _, a)| a.kind == AnchorKind::Smooth && (a.h_out - a.p).hypot() > 39.0));
    assert_eq!(steps(&s), n + 1);
    // Only the direct-selected anchor.
    select_anchors(&mut s, r, &[0]);
    s.execute("addon.pathtools.corner", &json!({})).unwrap();
    let p = path(&s, r);
    assert!(!p.subpaths[0].anchors[0].has_out() && p.subpaths[0].anchors[1].has_out());
    assert_eq!(steps(&s), n + 2);
    // Equalise: one handle made to match the other.
    select_anchors(&mut s, r, &[1]);
    s.execute("addon.pathtools.setAnchor", &json!({"outLength": 10})).unwrap();
    let a = path(&s, r).subpaths[0].anchors[1];
    assert!(((a.h_out - a.p).hypot() - 10.0).abs() < 1e-9 && (a.h_in - a.p).hypot() > 39.0);
    s.execute("addon.pathtools.equalize", &json!({})).unwrap();
    let a = path(&s, r).subpaths[0].anchors[1];
    assert!(((a.h_out - a.p).hypot() - (a.h_in - a.p).hypot()).abs() < 1e-9);
    // A selection with nothing to change makes no step.
    let n = steps(&s);
    assert_eq!(s.execute("addon.pathtools.equalize", &json!({})).unwrap()["anchors"], json!(0));
    assert_eq!(steps(&s), n);
    refuses(&mut s, "addon.pathtools.smooth", &[json!({"ratio": 0.9}), json!({"ratio": "x"})]);
    refuses(&mut s, "addon.pathtools.corner", &[json!({"retract": 1})]);
}

#[test]
fn set_anchor_moves_anchors_and_sets_handles() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (50.0, 0.0), (100.0, 0.0)], false);
    select_anchors(&mut s, l, &[1]);
    let n = steps(&s);
    s.execute("addon.pathtools.setAnchor", &json!({"x": 60, "y": 20, "outLength": 30, "outAngle": 90})).unwrap();
    let a = path(&s, l).subpaths[0].anchors[1];
    assert_eq!(a.p, Point::new(60.0, 20.0));
    assert!(a.h_out.distance(Point::new(60.0, -10.0)) < 1e-9, "{a:?}");
    assert_eq!(steps(&s), n + 1);
    refuses(&mut s, "addon.pathtools.setAnchor", &[json!({}), json!({"x": "1"}), json!({"inLength": -2}), json!({"y": f64::MAX})]);
}

#[test]
fn remove_keep_shape_takes_the_direct_selected_anchors() {
    let mut s = session();
    let e = circle(&mut s);
    // Selected whole: nothing to say which anchors go.
    refuses(&mut s, "addon.pathtools.removeKeepShape", &[json!({})]);
    select_anchors(&mut s, e, &[1, 5]);
    let n = steps(&s);
    assert_eq!(s.execute("addon.pathtools.removeKeepShape", &json!({})).unwrap()["removed"], json!(2));
    assert_eq!(path(&s, e).anchor_count(), 14);
    assert_eq!(steps(&s), n + 1);
}

#[test]
fn add_points_splits_selected_segments_evenly() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (100.0, 0.0)], false);
    select(&mut s, &[l]);
    let n = steps(&s);
    assert_eq!(s.execute("addon.pathtools.addPoints", &json!({"count": 3})).unwrap()["added"], json!(3));
    let xs: Vec<f64> = path(&s, l).anchors().map(|(_, _, a)| a.p.x).collect();
    assert_eq!(xs.len(), 5, "{xs:?}");
    assert!(xs.iter().zip([0.0, 25.0, 50.0, 75.0, 100.0]).all(|(x, w)| (x - w).abs() < 1e-3), "{xs:?}");
    assert_eq!(steps(&s), n + 1);
    refuses(&mut s, "addon.pathtools.addPoints", &[json!({"count": 0}), json!({"count": 101}), json!({"count": 1.5})]);
    // An anchor alone selects no segment.
    select_anchors(&mut s, l, &[1]);
    refuses(&mut s, "addon.pathtools.addPoints", &[json!({})]);
}

#[test]
fn close_joins_open_ends() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (100.0, 0.0), (50.0, 80.0)], false);
    select(&mut s, &[l]);
    let n = steps(&s);
    assert_eq!(s.execute("addon.pathtools.close", &json!({"mode": "smooth"})).unwrap()["closed"], json!(1));
    assert!(path(&s, l).subpaths[0].closed);
    assert_eq!(steps(&s), n + 1);
    refuses(&mut s, "addon.pathtools.close", &[json!({}), json!({"mode": "round"})]);
}

#[test]
fn crossings_add_anchors_or_cut_in_one_step() {
    let mut s = session();
    let a = line(&mut s, &[(0.0, 0.0), (100.0, 100.0)], false);
    let b = line(&mut s, &[(0.0, 100.0), (100.0, 0.0)], false);
    select(&mut s, &[a, b]);
    let n = steps(&s);
    assert_eq!(s.execute("addon.pathtools.crossings", &json!({})).unwrap()["crossings"], json!(2));
    assert_eq!((path(&s, a).anchor_count(), path(&s, b).anchor_count()), (3, 3));
    assert!(path(&s, a).subpaths[0].anchors[1].p.distance(Point::new(50.0, 50.0)) < 1e-6);
    assert_eq!(steps(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute("addon.pathtools.crossings", &json!({"cut": true})).unwrap();
    assert_eq!(r["ids"].as_array().unwrap().len(), 4, "{r}");
    assert_eq!(steps(&s), n + 1);
    refuses(&mut s, "addon.pathtools.crossings", &[json!({"cut": "yes"}), json!({"ids": [123456]})]);
}

// ---------- Parametric Shape Tool ----------

#[test]
fn basic_shape_restores_defaults_and_keeps_placement_in_one_undo_step() {
    let mut s = session();
    let custom = id_of(&s.execute(
        "addon.pathtools.shape.create",
        &json!({"kind":"star","center":[200,150],"width":120,"height":80,"rotation":30,"count":7,"a":0.3,"radius":2,"sliceStart":30,"sliceEnd":90}),
    ).unwrap());
    let before = shape_of(&s, custom).unwrap();
    let already_basic = star(&mut s);
    select(&mut s, &[custom, already_basic]);
    let undo = steps(&s);
    let result = s.execute("addon.pathtools.shape.basicShape", &json!({})).unwrap();
    assert_eq!(result["ids"], json!([custom.0]));
    let after = shape_of(&s, custom).unwrap();
    let expected = craft_pathops::addons::pathtools::shapes::ParametricShape {
        rotation: before.rotation,
        ..craft_pathops::addons::pathtools::shapes::ParametricShape::new(before.kind, before.center, before.width, before.height)
    };
    assert_eq!(after, expected);
    assert_eq!(s.doc().unwrap().selection.objects, vec![custom, already_basic]);
    assert_eq!(steps(&s), undo + 1);
    assert_eq!(s.execute("addon.pathtools.shape.basicShape", &json!({})).unwrap()["ids"], json!([]));
    assert_eq!(steps(&s), undo + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(shape_of(&s, custom), Some(before));
}

/// The parametric shape object `id` is now, as the tool reads it.
fn shape_of(s: &Session, id: NodeId) -> Option<craft_pathops::addons::pathtools::shapes::ParametricShape> {
    vectorcraft_tools::addons::parametric_shape::read(s.doc().unwrap().doc.node(id).unwrap())
}

fn star(s: &mut Session) -> NodeId {
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "star", "center": [200, 150], "width": 100, "height": 100})).unwrap();
    id_of(&r)
}

#[test]
fn create_draws_a_selected_parametric_shape_in_one_step() {
    let mut s = session();
    let n = steps(&s);
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "gear", "center": [200, 150], "count": 10, "a": 0.3, "radius": 2})).unwrap();
    let id = id_of(&r);
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert_eq!((r["shape"]["kind"].clone(), r["shape"]["count"].clone(), r["shape"]["width"].clone()), (json!("gear"), json!(10), json!(100.0)));
    assert_eq!(s.doc().unwrap().selection.objects, [id]);
    let g = shape_of(&s, id).unwrap();
    assert_eq!((g.count, g.a, g.radius), (10, 0.3, 2.0));
    assert!(path(&s, id).anchor_count() > 40, "40 tooth corners, rounded");
    // Every kind, with its defaults.
    for kind in ["rectangle", "ellipse", "polygon", "star", "ring", "arrow", "cross", "heart", "gear", "bubble"] {
        let id = id_of(&s.execute("addon.pathtools.shape.create", &json!({"kind": kind, "center": [50, 50]})).unwrap());
        assert_eq!(shape_of(&s, id).map(|s| s.kind.id()), Some(kind));
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(steps(&s), n + 10);
}

#[test]
fn set_changes_the_numbers_in_one_step_and_nothing_without_a_change() {
    let mut s = session();
    let id = star(&mut s);
    assert_eq!(path(&s, id).anchor_count(), 10);
    let n = steps(&s);
    let r = s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "count": 8, "a": 0.3, "rotation": 15})).unwrap();
    assert_eq!((r["shape"]["count"].clone(), r["shape"]["rotation"].clone()), (json!(8), json!(15.0)));
    assert_eq!(path(&s, id).anchor_count(), 16);
    assert_eq!(steps(&s), n + 1);
    // The same numbers again, or none: no step.
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "count": 8})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0})).unwrap();
    assert_eq!(steps(&s), n + 1);
    // Another kind takes its own defaults.
    let r = s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "kind": "arrow"})).unwrap();
    assert_eq!((r["shape"]["a"].clone(), r["shape"]["rotation"].clone()), (json!(0.4), json!(15.0)));
    assert_eq!(path(&s, id).anchor_count(), 7);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id).anchor_count(), 16);
}

/// With `basis: "page"` the reference point is on the box square to the page while the bounding box of
/// a turned shape stands at its angle. Another basis is an error.
#[test]
fn set_with_the_page_basis_keeps_a_point_of_the_box_square_to_the_page() {
    let mut s = session();
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "rectangle", "center": [200, 150], "width": 80, "height": 40})).unwrap();
    let id = id_of(&r);
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let page =
        |s: &Session, i: usize| vectorcraft_doc::OrientedBox::aligned(s.doc().unwrap().doc.bounds_of(&[id], false).unwrap()).reference_point(i);
    for refi in 0..9 {
        let was = page(&s, refi);
        s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 140, "reference": refi, "basis": "page"})).unwrap();
        assert!(page(&s, refi).distance(was) < 1e-6, "reference {refi}: {was:?} moved to {:?}", page(&s, refi));
        s.execute("edit.undo", &json!({})).unwrap();
    }
    refuses(&mut s, "addon.pathtools.shape.set", &[json!({"id": id.0, "width": 50, "reference": 0, "basis": "turned"})]);
}

/// A shape resized and put back keeps the port frame it had, so a connector's end stays on the art when Rotate Bounding
/// Box then turns the box alone.
#[test]
fn a_shape_put_back_holds_its_connector_ports_when_its_box_turns() {
    let shapes = [
        ("addon.pathtools.shape.create", json!({"kind": "star", "center": [200, 150], "width": 100, "height": 100})),
        ("shape.line", json!({"x1": 100, "y1": 100, "x2": 200, "y2": 100})),
    ];
    let edits = [("addon.pathtools.shape.set", "width"), ("object.setLiveShape", "lineLength")];
    for ((create, params), (edit, key)) in shapes.into_iter().zip(edits) {
        let mut s = session();
        let id = id_of(&s.execute(create, &params).unwrap());
        // A connector on a shape without a frame goes back too, whatever rounding the sizes add to the frame.
        s.execute("connector.create", &json!({"start": [350, 20], "end": {"object": id.0, "port": "right"}})).unwrap();
        let (doc, undo) = (s.doc().unwrap().doc.clone(), steps(&s));
        for size in [67, 98, 117, 160, 167, 189] {
            let scope = s.begin_undo_scope().unwrap();
            for size in [size, 100] {
                s.execute(edit, &json!({"id": id.0, key: size})).unwrap();
            }
            assert!(s.end_undo_scope_dropping_unchanged(scope), "{create}: {size} and back leaves no step");
            assert_eq!((steps(&s), &s.doc().unwrap().doc), (undo, &doc), "{create}: {size}");
        }
        select(&mut s, &[id]);
        for percent in [200, 50] {
            s.execute("object.scale", &json!({"sx": percent, "sy": percent, "origin": [200, 150]})).unwrap();
        }
        let frame = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().extras().port_frame;
        let explicit = frame(&s);
        assert!(explicit.is_some(), "{create}: the scale gives the shape a frame");
        let wire = id_of(&s.execute("connector.create", &json!({"start": [350, 20], "end": {"object": id.0, "port": "right"}})).unwrap());
        let ends = |s: &mut Session| s.execute("connector.get", &json!({"id": wire.0})).unwrap()["points"].clone();
        let attached = ends(&mut s);
        for size in [160, 100] {
            s.execute(edit, &json!({"id": id.0, key: size})).unwrap();
            assert_eq!(ends(&mut s) == attached, size == 100, "{create}: the end follows the shape at {size}");
        }
        assert_eq!(frame(&s), explicit, "{create}: the shape keeps its frame");
        select(&mut s, &[id]);
        s.execute("object.rotateBoundingBox", &json!({"angle": 30})).unwrap();
        assert_eq!(ends(&mut s), attached, "{create}: the end stays while the box turns alone");
    }
}

#[test]
fn set_keeps_the_reference_point_of_the_bounding_box_in_place() {
    let mut s = session();
    let corner = |s: &Session, id: NodeId, i: usize| s.transform_box(&[id]).unwrap().reference_point(i);
    // (kind, its own rotation, a turn with object.rotate, which turns its bounding box too)
    for (kind, rotation, turn) in [
        ("rectangle", 0.0, 0.0),
        ("rectangle", 30.0, 0.0),
        ("rectangle", 180.0, 0.0),
        ("rectangle", 0.0, 30.0),
        ("star", 0.0, 0.0),
        ("heart", 0.0, 0.0),
    ] {
        let r = s.execute("addon.pathtools.shape.create", &json!({"kind": kind, "center": [200, 150], "rotation": rotation})).unwrap();
        let id = id_of(&r);
        if turn != 0.0 {
            s.execute("object.rotate", &json!({"angle": turn, "origin": [200, 150]})).unwrap();
        }
        assert!((s.transform_box(&[id]).unwrap().angle - turn).abs() < 1e-9, "the box follows its stored angle");
        // Each of the box's nine references stays fixed while its width and height change.
        for refi in 0..9 {
            for key in ["width", "height"] {
                let (before, was) = (shape_of(&s, id).unwrap(), corner(&s, id, refi));
                let grown = if key == "width" { before.width } else { before.height } + 10.0;
                s.execute("addon.pathtools.shape.set", &json!({"id": id.0, key: grown, "reference": refi})).unwrap();
                let moved = corner(&s, id, refi).distance(was);
                assert!(moved < 1e-6, "{kind} at {rotation}°, reference {refi}, {key}: the point moved {moved} pt");
                let after = shape_of(&s, id).unwrap();
                assert!((if key == "width" { after.width } else { after.height } - grown).abs() < 1e-9, "{kind}, {key}: the new size");
            }
        }
        // Without a reference point, and with an explicit center, the old rules hold.
        s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 80})).unwrap();
        let c = shape_of(&s, id).unwrap().center;
        s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 120})).unwrap();
        assert!(shape_of(&s, id).unwrap().center.distance(c) < 1e-9, "the center stays by default");
        s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 60, "center": [10, 20], "reference": 0})).unwrap();
        assert!(shape_of(&s, id).unwrap().center.distance(Point::new(10.0, 20.0)) < 1e-9, "a center given wins");
    }
    let id = star(&mut s);
    refuses(
        &mut s,
        "addon.pathtools.shape.set",
        &[
            json!({"id": id.0, "width": 50, "reference": -1}),
            json!({"id": id.0, "width": 50, "reference": 1.5}),
            json!({"id": id.0, "width": 50, "reference": 9}),
            json!({"id": id.0, "width": 50, "reference": 9.0}),
        ],
    );
    // A whole number written with a decimal point picks the same point.
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 50, "reference": 8.0})).unwrap();
    let written_whole = shape_of(&s, id).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 50, "reference": 8})).unwrap();
    assert!(shape_of(&s, id).unwrap().center.distance(written_whole.center) < 1e-9, "`8.0` and `8` pick the same point");
    s.execute("edit.undo", &json!({})).unwrap();
    // With Use Preview Bounds the point is on the box as drawn: a star's stroked tips reach past
    // its anchors by more as the star is stretched, so the drawn box and the anchors' box move apart.
    s.prefs.use_preview_bounds = true;
    let stroked = id_of(&s.execute("addon.pathtools.shape.create", &json!({"kind": "star", "center": [300, 300], "count": 5})).unwrap());
    s.execute("paint.setStroke", &json!({"ids": [stroked.0], "color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [stroked.0], "weight": 12})).unwrap();
    let geometric = |s: &Session, i: usize| s.doc().unwrap().doc.oriented_bounds(&[stroked], false).unwrap().reference_point(i);
    for refi in [0, 2, 6, 8] {
        let (was, anchors_were) = (corner(&s, stroked, refi), geometric(&s, refi));
        let wide = shape_of(&s, stroked).unwrap().width * 2.5;
        s.execute("addon.pathtools.shape.set", &json!({"id": stroked.0, "width": wide, "reference": refi})).unwrap();
        let moved = corner(&s, stroked, refi).distance(was);
        assert!(moved < 1e-6, "stroked star, reference {refi}: the drawn box's point moved {moved} pt");
        assert!(geometric(&s, refi).distance(anchors_were) > 1e-3, "reference {refi}: the anchors' box is not the one kept");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    s.prefs.use_preview_bounds = false;
    // A shape set by id, not selected, that the edit would take past the coordinate limit.
    let edge = id_of(&s.execute("addon.pathtools.shape.create", &json!({"kind": "rectangle", "center": [3_999_900, 100]})).unwrap());
    select(&mut s, &[]);
    refuses(
        &mut s,
        "addon.pathtools.shape.set",
        &[json!({"id": edge.0, "width": 180, "reference": 0}), json!({"id": edge.0, "center": [3_999_990, 100]})],
    );
    s.execute("addon.pathtools.shape.set", &json!({"id": edge.0, "width": 180, "reference": 2})).unwrap();
}

#[test]
fn set_takes_a_linked_mask_and_placed_gradient_with_the_shape() {
    let mut s = session();
    let id =
        id_of(&s.execute("addon.pathtools.shape.create", &json!({"kind": "rectangle", "center": [200, 150], "width": 100, "height": 60})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"ids": [id.0], "start": [170, 150], "end": [230, 150]})).unwrap();
    let m = id_of(&s.execute("shape.rectangle", &json!({"x": 160, "y": 130, "width": 40, "height": 40})).unwrap());
    s.execute("transparency.makeOpacityMask", &json!({"ids": [id.0, m.0]})).unwrap();
    // Where the mask art and the gradient's vector sit in the shape's own frame: the same before and after.
    let local = |s: &Session| {
        let n = s.doc().unwrap().doc.node(id).unwrap().clone();
        let frame = shape_of(s, id).unwrap();
        let to_local = craft_geom::Affine::scale_non_uniform(1.0 / frame.width, 1.0 / frame.height) * frame.frame().inverse();
        let mask = n.extras().mask.as_deref().unwrap().art.geometric_bounds().unwrap();
        let vectorcraft_color::Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("a gradient fill") };
        let geom = g.geom.unwrap();
        [to_local * mask.center(), to_local * geom.start, to_local * geom.end]
    };
    let was = local(&s);
    for edit in [
        json!({"center": [320, 260]}),
        json!({"width": 180}),
        json!({"rotation": 90}),
        json!({"height": 90, "reference": 0}),
        json!({"count": 6, "kind": "polygon"}),
    ] {
        let mut p = edit.clone();
        p["id"] = json!(id.0);
        s.execute("addon.pathtools.shape.set", &p).unwrap();
        for (now, then) in local(&s).iter().zip(&was) {
            assert!(now.distance(*then) < 1e-9, "{edit}: moved off the shape to {now:?} from {then:?}");
        }
    }
    // With Scale Strokes & Effects on, a new size scales the stroke as a transform does; off, it keeps its weight.
    let weight = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_width();
    s.execute("stroke.set", &json!({"ids": [id.0], "weight": 4})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 360, "height": 180, "strokes": false})).unwrap();
    assert!((weight(&s) - 4.0).abs() < 1e-9);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 720, "height": 360, "strokes": true})).unwrap();
    assert!(weight(&s) > 4.0 + 1.0, "the stroke scaled with the shape");
    refuses(&mut s, "addon.pathtools.shape.set", &[json!({"id": id.0, "width": 50, "strokes": "yes"})]);
}

#[test]
fn a_slice_cuts_the_shape_through_its_center_in_one_step() {
    let mut s = session();
    let n = steps(&s);
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [200, 150], "width": 100, "height": 60, "sliceStart": 0, "sliceEnd": 90}),
        )
        .unwrap();
    let id = id_of(&r);
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert_eq!((r["shape"]["sliceStart"].clone(), r["shape"]["sliceEnd"].clone()), (json!(0.0), json!(90.0)));
    // The top right quarter, from the center.
    let b = path(&s, id).bounds().unwrap();
    assert!((b.x0 - 200.0).abs() < 1e-9 && (b.x1 - 250.0).abs() < 1e-9 && (b.y0 - 120.0).abs() < 1e-9 && (b.y1 - 150.0).abs() < 1e-9, "{b:?}");
    assert_eq!(path(&s, id).subpaths[0].anchors[0].p, Point::new(200.0, 150.0));
    // Turned the other way round: the three quarters left, one more step; moving keeps the slice.
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceStart": 90, "sliceEnd": 0})).unwrap();
    assert_eq!(steps(&s), n + 2);
    let b = path(&s, id).bounds().unwrap();
    assert!((b.x0 - 150.0).abs() < 1e-9 && (b.y1 - 180.0).abs() < 1e-9, "{b:?}");
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    assert_eq!(shape_of(&s, id).map(|g| (g.slice_start, g.slice_end)), Some((90.0, 0.0)));
    // The same start and end: the whole ellipse again.
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceEnd": 90})).unwrap();
    assert_eq!(path(&s, id).anchor_count(), 4);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(path(&s, id).anchor_count() > 4, "undo brings the slice back");
    refuses(
        &mut s,
        "addon.pathtools.shape.set",
        &[json!({"id": id.0, "sliceStart": -10}), json!({"id": id.0, "sliceEnd": 361}), json!({"id": id.0, "sliceEnd": "90"})],
    );
}

#[test]
fn reverse_slice_swaps_the_start_and_end_of_each_sliced_shape_in_one_step() {
    let mut s = session();
    let e = id_of(
        &s.execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [200, 150], "width": 100, "height": 60, "sliceStart": 0, "sliceEnd": 90}),
        )
        .unwrap(),
    );
    let r = id_of(
        &s.execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ring", "center": [100, 100], "width": 80, "height": 80, "sliceStart": 30, "sliceEnd": 200}),
        )
        .unwrap(),
    );
    let whole = star(&mut s);
    let plain = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
    let ring_before = path(&s, r);
    select(&mut s, &[e, r, whole, plain]);
    let n = steps(&s);
    let out = s.execute("addon.pathtools.shape.reverseSlice", &json!({})).unwrap();
    assert_eq!(out["ids"], json!([e.0, r.0]), "the whole star and the plain path are skipped");
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert_eq!(shape_of(&s, e).map(|g| (g.slice_start, g.slice_end)), Some((90.0, 0.0)));
    assert_eq!(shape_of(&s, r).map(|g| (g.slice_start, g.slice_end)), Some((200.0, 30.0)));
    // The ellipse keeps the three quarters it left out, from the center.
    let b = path(&s, e).bounds().unwrap();
    assert!((b.x0 - 150.0).abs() < 1e-9 && (b.x1 - 250.0).abs() < 1e-9 && (b.y1 - 180.0).abs() < 1e-9, "{b:?}");
    assert_eq!(path(&s, e).subpaths[0].anchors[0].p, Point::new(200.0, 150.0));
    assert_ne!(path(&s, r), ring_before);
    assert_eq!(shape_of(&s, whole).map(|g| (g.slice_start, g.slice_end)), Some((0.0, 0.0)));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 4, "the selection stays");
    // Reversed again: as it was; undo brings back each step.
    s.execute("addon.pathtools.shape.reverseSlice", &json!({"ids": [r.0]})).unwrap();
    assert_eq!(path(&s, r), ring_before);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(shape_of(&s, e).map(|g| (g.slice_start, g.slice_end)), Some((0.0, 90.0)));
    assert_eq!(path(&s, r), ring_before);
    // Nothing sliced, unknown or locked: refused.
    s.execute("object.setProps", &json!({"ids": [e.0], "locked": true})).unwrap();
    refuses(
        &mut s,
        "addon.pathtools.shape.reverseSlice",
        &[json!({"ids": [whole.0, plain.0]}), json!({"ids": [123456]}), json!({"ids": [e.0]}), json!({"ids": "all"})],
    );
    select(&mut s, &[whole]);
    refuses(&mut s, "addon.pathtools.shape.reverseSlice", &[json!({})]);
    // The left half of an ellipse at the coordinate limit: its right half would lie past it.
    let edge = id_of(
        &s.execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [3_999_990, 0], "width": 100, "height": 100, "sliceStart": 180, "sliceEnd": 360}),
        )
        .unwrap(),
    );
    select(&mut s, &[]);
    refuses(&mut s, "addon.pathtools.shape.reverseSlice", &[json!({"ids": [edge.0]})]);
}

#[test]
fn slice_commands_use_the_selected_compound_member() {
    let mut s = session();
    let member = id_of(
        &s.execute(
            "addon.pathtools.shape.create",
            &json!({"kind":"ellipse","center":[200,150],"width":100,"height":60,"sliceStart":0,"sliceEnd":90}),
        )
        .unwrap(),
    );
    select(&mut s, &[member]);
    let compound = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    select(&mut s, &[member]);

    let reversed = s.execute("addon.pathtools.shape.reverseSlice", &json!({})).unwrap();
    assert_eq!(reversed["ids"], json!([member.0]));
    assert_eq!(shape_of(&s, member).map(|g| (g.slice_start, g.slice_end)), Some((90.0, 0.0)));

    let duplicated = s.execute("addon.pathtools.shape.duplicateReverseSlice", &json!({})).unwrap();
    let copy = NodeId(duplicated["ids"][0].as_u64().unwrap());
    let st = s.doc().unwrap();
    let children = st.doc.node(compound).unwrap().children().unwrap();
    assert_eq!(children.iter().map(|child| child.id).collect::<Vec<_>>(), [member, copy]);
    assert_eq!(st.selection.objects, [copy]);
    assert_eq!(shape_of(&s, copy).map(|g| (g.slice_start, g.slice_end)), Some((0.0, 90.0)));
}

/// Whether object `id` is a parametric shape whose slice is drawn open.
fn slice_open(s: &Session, id: NodeId) -> Option<bool> {
    vectorcraft_tools::addons::parametric_shape::read_drawn(s.doc().unwrap().doc.node(id).unwrap()).map(|d| d.slice_open)
}

#[test]
fn an_open_slice_leaves_out_the_straight_edges_and_stays_open() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [200, 150], "width": 100, "height": 60, "sliceStart": 0, "sliceEnd": 90, "sliceOpen": true}),
        )
        .unwrap();
    let id = id_of(&r);
    assert_eq!(r["shape"]["sliceOpen"], json!(true));
    let drawn = path(&s, id);
    let [arc] = drawn.subpaths.as_slice() else { panic!("one open path: {drawn:?}") };
    let ends = (arc.anchors[0].p, arc.anchors[arc.anchors.len() - 1].p);
    assert!(!arc.closed && ends.0.distance(Point::new(200.0, 120.0)) < 1e-6 && ends.1.distance(Point::new(250.0, 150.0)) < 1e-6, "{ends:?}");
    // Moving, resizing, reversing and duplicating keep it open.
    let n = steps(&s);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 140})).unwrap();
    s.execute("addon.pathtools.shape.reverseSlice", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(steps(&s), n + 3);
    assert_eq!(slice_open(&s, id), Some(true));
    let shape = shape_of(&s, id).unwrap();
    assert_eq!((shape.width, shape.slice_start, shape.slice_end), (140.0, 90.0, 0.0));
    let out = s.execute("addon.pathtools.shape.duplicateReverseSlice", &json!({"ids": [id.0]})).unwrap();
    let copy = NodeId(out["ids"][0].as_u64().unwrap());
    assert_eq!(slice_open(&s, copy), Some(true));
    assert!(!path(&s, copy).subpaths[0].closed);
    // Off again: closed through the center. The same value makes no step.
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceOpen": false})).unwrap();
    assert!(path(&s, id).subpaths[0].closed);
    let n = steps(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceOpen": false})).unwrap();
    assert_eq!(steps(&s), n);
    // Basic Shape makes the open copy whole, with its slice closed.
    s.execute("addon.pathtools.shape.basicShape", &json!({"ids": [copy.0]})).unwrap();
    assert_eq!((slice_open(&s, copy), path(&s, copy).anchor_count()), (Some(false), 4));
    refuses(&mut s, "addon.pathtools.shape.set", &[json!({"id": id.0, "sliceOpen": "yes"}), json!({"id": id.0, "sliceOpen": null})]);
}

#[test]
fn an_open_ring_slice_is_two_open_paths() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ring", "center": [200, 150], "width": 100, "height": 100, "sliceStart": 0, "sliceEnd": 90, "sliceOpen": true}),
        )
        .unwrap();
    let ring = path(&s, id_of(&r));
    assert_eq!(ring.subpaths.iter().map(|sp| sp.closed).collect::<Vec<_>>(), [false, false]);
}

#[test]
fn a_straight_open_slice_stays_a_shape_when_it_is_moved_turned_and_scaled() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "rectangle", "center": [200, 150], "width": 100, "height": 60, "sliceStart": 330, "sliceEnd": 30, "sliceOpen": true}),
        )
        .unwrap();
    let id = id_of(&r);
    s.execute("object.move", &json!({"dx": 10, "dy": 20})).unwrap();
    let shape = shape_of(&s, id).expect("moved, it is still the shape");
    assert!(shape.center.distance(Point::new(210.0, 170.0)) < 1e-9, "{shape:?}");
    s.execute("object.rotate", &json!({"angle": 90})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 200})).unwrap();
    let shape = shape_of(&s, id).expect("turned and scaled, it is still the shape");
    assert!((shape.width - 200.0).abs() < 1e-6 && (shape.height - 120.0).abs() < 1e-6, "{shape:?}");
    // Made whole, it is the turned and scaled rectangle.
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceStart": 0, "sliceEnd": 0})).unwrap();
    let b = path(&s, id).bounds().unwrap();
    assert!((b.width() - 120.0).abs() < 1e-6 && (b.height() - 200.0).abs() < 1e-6, "{b:?}");
    // The whole shape is closed and keeps the setting for its next slice.
    assert!(path(&s, id).subpaths[0].closed);
    assert_eq!(slice_open(&s, id), Some(true));
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceEnd": 90})).unwrap();
    assert!(!path(&s, id).subpaths[0].closed);
    refuses(&mut s, "addon.pathtools.shape.create", &[json!({"center": [50, 50], "sliceOpen": "yes"})]);
}

#[test]
fn opening_a_slice_in_global_edit_keeps_the_matching_slice_a_shape() {
    let mut s = session();
    let slice = |s: &mut Session, x: i32| {
        let params = json!({"kind": "ellipse", "center": [x, 100], "width": 80, "height": 80, "sliceStart": 0, "sliceEnd": 90});
        id_of(&s.execute("addon.pathtools.shape.create", &params).unwrap())
    };
    let (a, b) = (slice(&mut s, 100), slice(&mut s, 250));
    select(&mut s, &[a]);
    let edit = s.execute("select.globalEdit", &json!({"size": true})).unwrap();
    assert_eq!(edit["ids"], json!([a.0, b.0]));
    s.execute("addon.pathtools.shape.set", &json!({"id": a.0, "sliceOpen": true})).unwrap();
    assert!(!path(&s, b).subpaths[0].closed);
    assert_eq!(slice_open(&s, b), Some(true));
    let peer = shape_of(&s, b).unwrap();
    assert!(peer.center.distance(Point::new(250.0, 100.0)) < 1e-6, "{peer:?}");
}

#[test]
fn duplicate_and_reverse_slice_adds_the_other_part_above_each_shape_in_one_step() {
    let mut s = session();
    let e = id_of(
        &s.execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [200, 150], "width": 100, "height": 60, "sliceStart": 0, "sliceEnd": 90}),
        )
        .unwrap(),
    );
    let whole = star(&mut s);
    let before = path(&s, e);
    select(&mut s, &[e, whole]);
    let n = steps(&s);
    let out = s.execute("addon.pathtools.shape.duplicateReverseSlice", &json!({})).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    let copies: Vec<NodeId> = out["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    let [copy] = copies.as_slice() else { panic!("one copy, of the sliced ellipse only: {out}") };
    assert_ne!(*copy, e);
    // The original keeps its quarter; the copy is the other three quarters, directly above it.
    assert_eq!(path(&s, e), before);
    assert_eq!(shape_of(&s, e).map(|g| (g.slice_start, g.slice_end)), Some((0.0, 90.0)));
    assert_eq!(shape_of(&s, *copy).map(|g| (g.kind.id(), g.slice_start, g.slice_end)), Some(("ellipse", 90.0, 0.0)));
    let b = path(&s, *copy).bounds().unwrap();
    assert!((b.x0 - 150.0).abs() < 1e-9 && (b.x1 - 250.0).abs() < 1e-9 && (b.y1 - 180.0).abs() < 1e-9, "{b:?}");
    let d = &s.doc().unwrap().doc;
    let (at, up) = (d.index_paths([e, *copy]), d.parent_of(e));
    assert_eq!(up, d.parent_of(*copy));
    assert_eq!(at[copy].last().copied(), at[&e].last().map(|i| i + 1), "directly above the original");
    assert_eq!(s.doc().unwrap().selection.objects, vec![*copy], "the copy is selected");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(*copy).is_none(), "undo removes the copy");
    refuses(&mut s, "addon.pathtools.shape.duplicateReverseSlice", &[json!({"ids": [whole.0]}), json!({"ids": [123456]})]);
    // A copy whose part would lie past the coordinate limit is refused.
    let edge = id_of(
        &s.execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [3_999_990, 0], "width": 100, "height": 100, "sliceStart": 180, "sliceEnd": 360}),
        )
        .unwrap(),
    );
    select(&mut s, &[]);
    refuses(&mut s, "addon.pathtools.shape.duplicateReverseSlice", &[json!({"ids": [edge.0]})]);
}

#[test]
fn bad_shape_params_are_refused() {
    let mut s = session();
    let id = star(&mut s);
    let rect = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
    let c = json!([10, 10]);
    refuses(
        &mut s,
        "addon.pathtools.shape.create",
        &[
            json!({}),
            json!({"center": null}),
            json!({"center": [1]}),
            json!({"center": "here"}),
            json!({"center": [1e300, 0]}),
            json!({"center": c, "kind": "cloud"}),
            json!({"center": c, "kind": 3}),
            json!({"center": c, "count": 2}),
            json!({"center": c, "count": 1001}),
            json!({"center": c, "count": 4.5}),
            json!({"center": c, "width": 0}),
            json!({"center": c, "height": 16385}),
            json!({"center": c, "width": "40"}),
            json!({"center": c, "kind": "star", "a": 2}),
            json!({"center": c, "kind": "bubble", "b": -1.5}),
            json!({"center": c, "radius": -1}),
            json!({"center": c, "rotation": "up"}),
        ],
    );
    refuses(
        &mut s,
        "addon.pathtools.shape.set",
        &[json!({}), json!({"id": rect.0, "count": 6}), json!({"id": 999_999}), json!({"id": id.0, "count": 0}), json!({"id": id.0, "width": -5})],
    );
    s.execute("object.setProps", &json!({"ids": [id.0], "locked": true})).unwrap();
    refuses(&mut s, "addon.pathtools.shape.set", &[json!({"id": id.0, "count": 6})]);
}

#[test]
fn an_anchor_edit_makes_it_a_plain_path_and_transforms_keep_it_editable() {
    let mut s = session();
    let id = star(&mut s);
    // Moved, turned and scaled with the ordinary commands: still the shape, at its new place.
    s.execute("object.move", &json!({"dx": 20, "dy": -10})).unwrap();
    assert!(shape_of(&s, id).is_some_and(|s| s.center.distance(Point::new(220.0, 140.0)) < 1e-6));
    s.execute("object.rotate", &json!({"angle": 30, "origin": [220, 140]})).unwrap();
    let r = shape_of(&s, id).unwrap();
    assert!((r.rotation + 30.0).abs() < 1e-6, "30° counter-clockwise is −30 here: {r:?}");
    s.execute("object.scale", &json!({"sx": 200, "origin": [220, 140]})).unwrap();
    let r = shape_of(&s, id).unwrap();
    assert!((r.width - 200.0).abs() < 1e-6 && r.center.distance(Point::new(220.0, 140.0)) < 1e-6, "{r:?}");
    let n = steps(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "count": 6})).unwrap();
    assert_eq!((path(&s, id).anchor_count(), steps(&s)), (12, n + 1));
    assert!((shape_of(&s, id).unwrap().rotation + 30.0).abs() < 1e-6, "the turn stays");
    // Stretched along its turned bounding box: still the shape, wider along its own axis.
    s.execute("object.scale", &json!({"sx": 150, "sy": 100, "origin": [220, 140], "basis": "box"})).unwrap();
    let r = shape_of(&s, id).unwrap();
    assert!((r.width - 300.0).abs() < 1e-6 && (r.height - 200.0).abs() < 1e-6 && (r.rotation + 30.0).abs() < 1e-6, "{r:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    // Stretched across the page's axes (it is turned): skewed, so no longer.
    s.execute("object.scale", &json!({"sx": 150, "sy": 100, "origin": [220, 140], "basis": "page"})).unwrap();
    assert_eq!(shape_of(&s, id), None);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(shape_of(&s, id).is_some(), "undo brings it back");
    // An anchor moved by hand: a plain path, which `set` refuses.
    select_anchors(&mut s, id, &[2]);
    s.execute("addon.pathtools.setAnchor", &json!({"x": 0})).unwrap();
    assert_eq!(shape_of(&s, id), None);
    refuses(&mut s, "addon.pathtools.shape.set", &[json!({"id": id.0, "count": 7})]);
}

#[test]
fn convert_makes_plain_shapes_parametric_in_one_step() {
    let mut s = session();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 100, "height": 50})).unwrap());
    let p = id_of(&s.execute("shape.polygon", &json!({"cx": 200, "cy": 150, "radius": 40, "sides": 7})).unwrap());
    let st = id_of(&s.execute("shape.star", &json!({"cx": 300, "cy": 150, "radius1": 40, "radius2": 15})).unwrap());
    select(&mut s, &[r, p, st]);
    let n = steps(&s);
    let out = s.execute("addon.pathtools.shape.convert", &json!({})).unwrap();
    assert_eq!(out["ids"], json!([r.0, p.0]));
    assert_eq!(steps(&s), n + 1);
    assert_eq!(shape_of(&s, r).map(|s| s.kind.id()), Some("rectangle"));
    assert_eq!(shape_of(&s, p).map(|s| (s.kind.id(), s.count)), Some(("polygon", 7)));
    assert_eq!(shape_of(&s, st), None);
    assert_eq!(path(&s, r).bounds().map(|b| b.center()), Some(Point::new(60.0, 45.0)));
    // Nothing left to convert.
    select(&mut s, &[r, st]);
    refuses(&mut s, "addon.pathtools.shape.convert", &[json!({}), json!({"ids": [st.0]}), json!({"ids": [123456]})]);
}

#[test]
fn the_shape_data_stays_out_of_svg_export() {
    let mut s = session();
    let id = star(&mut s);
    s.execute("object.setProps", &json!({"ids": [id.0], "data": {"pivot": "1,2"}})).unwrap();
    let key = vectorcraft_tools::addons::parametric_shape::KEY;
    let node = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert!(node.extras().attrs.as_deref().is_some_and(|a| a.data.iter().any(|(k, _)| k == key)), "kept with the object");
    assert!(shape_of(&s, id).is_some(), "setting other data keeps it a shape");
    let svg = vectorcraft_svg::export(&s.doc().unwrap().doc, &Default::default());
    assert!(svg.contains("data-pivot=\"1,2\""), "the object's own data still goes out: {svg}");
    assert!(!svg.contains(key) && !svg.contains("fp&quot;") && !svg.contains("\"fp\""), "{svg}");
}

#[test]
fn the_tool_draws_one_step_per_drag_and_arrows_change_the_count() {
    let mut s = session();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("parametricShape", view).unwrap();
    s.set_tool_option("kind", &json!("star"));
    let n = steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 150.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 100.0), view).unwrap();
    s.tool_key(vectorcraft_tools::ToolKey::Up, vectorcraft_tools::Mods::default(), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 90.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 90.0), view).unwrap();
    assert_eq!(steps(&s), n + 1);
    let id = *s.doc().unwrap().selection.objects.first().unwrap();
    let shape = shape_of(&s, id).unwrap();
    assert_eq!((shape.kind.id(), shape.count, shape.height, shape.rotation), ("star", 6, 120.0, 0.0));
    // Its size handle (lower right of its box) drags into one more step.
    let corner = shape.frame() * Point::new(shape.width / 2.0, shape.height / 2.0);
    for (k, x) in [(PointerKind::Down, corner.x), (PointerKind::Drag, corner.x + 30.0), (PointerKind::Up, corner.x + 30.0)] {
        s.pointer(&PointerEvent::new(k, x, corner.y), view).unwrap();
    }
    assert_eq!(steps(&s), n + 2);
    assert!((shape_of(&s, id).unwrap().width - 180.0).abs() < 1e-9);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(shape_of(&s, id).map(|s| s.width), Some(120.0));
}

// ---------- Corner Tool ----------

/// A square (100, 100)–(300, 300), plain and selected: anchors from the top left, clockwise.
fn square(s: &mut Session) -> NodeId {
    let id = line(s, &[(100.0, 100.0), (300.0, 100.0), (300.0, 300.0), (100.0, 300.0)], true);
    select(s, &[id]);
    id
}

fn live(s: &Session, id: NodeId) -> Option<LiveShape> {
    s.doc().unwrap().doc.node(id).unwrap().live_shape().cloned()
}

fn drawn(s: &Session, id: NodeId, corner: usize) -> f64 {
    LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().drawn_radius(corner)
}

#[test]
fn corner_set_cuts_live_corners_as_one_undo_step() {
    let mut s = session();
    let id = square(&mut s);
    let plain = path(&s, id);
    let n = steps(&s);
    // The selected path: all four.
    let r = s.execute("addon.pathtools.cornerSet", &json!({"radius": 20, "kind": "chamfer"})).unwrap();
    assert_eq!(r, json!({"ids": [id.0], "corners": 4}));
    assert_eq!((steps(&s), path(&s, id).anchor_count()), (n + 1, 8));
    let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).map(|c| (c.drawn_radius(3), c.kind(3))).unwrap();
    assert_eq!(lc, (20.0, CornerKind::Chamfer));
    // The same again changes nothing: no step.
    s.execute("addon.pathtools.cornerSet", &json!({"radius": 20, "kind": "chamfer"})).unwrap();
    assert_eq!(steps(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((path(&s, id), live(&s, id)), (plain, None));
}

/// Extending a path or sharpening a rounded corner is refused when it takes the path past the canvas,
/// also on a path that is not selected.
#[test]
fn edits_of_an_unselected_path_keep_the_path_within_the_canvas() {
    let mut s = session();
    let open = line(&mut s, &[(3_999_800.0, 0.0), (3_999_900.0, 0.0)], false);
    // The rounded tip is drawn inside the canvas, and the corner it is cut from lies outside.
    let tip = line(&mut s, &[(3_999_890.0, 0.0), (3_999_990.0, 100.0), (3_999_890.0, 200.0)], true);
    s.execute("addon.pathtools.cornerSet", &json!({"ids": [tip.0], "anchors": [1], "radius": 30})).unwrap();
    s.execute("object.move", &json!({"dx": 15, "dy": 0})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let (before, n) = ((path(&s, open), path(&s, tip)), steps(&s));
    for (command, params) in [
        ("addon.pathtools.extend", json!({"id": open.0, "end": "end", "length": 200})),
        ("addon.pathtools.cornerSet", json!({"ids": [tip.0], "anchors": [1], "radius": 1})),
        ("addon.pathtools.cornerRemove", json!({"items": [{"id": tip.0, "anchors": [1]}]})),
    ] {
        let error = s.execute(command, &params).unwrap_err().to_string();
        assert!(error.contains("coordinates out of range"), "{command}: {error}");
        assert_eq!(((path(&s, open), path(&s, tip)), steps(&s)), (before.clone(), n), "{command}");
    }
}

/// A selected clipping group measures as its mask. An edit that bends a path it clips past the canvas
/// is refused too.
#[test]
fn edits_of_a_clipped_path_keep_the_path_within_the_canvas() {
    for (command, params) in [("addon.pathtools.smooth", json!({})), ("addon.pathtools.close", json!({"mode": "handles"}))] {
        let mut s = session();
        // The handle before the first anchor ends past the canvas, and only a closing segment follows it.
        let anchors = json!([{"x": 3_999_800, "y": 0, "in": [4_001_000, 0]}, {"x": 3_999_999, "y": 50}, {"x": 3_999_999, "y": 300}]);
        let clipped = id_of(&s.execute("path.create", &json!({"anchors": anchors})).unwrap());
        let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 3_999_700, "y": 0, "width": 50, "height": 50})).unwrap());
        select(&mut s, &[clipped, mask]);
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        let (before, n) = (path(&s, clipped), steps(&s));
        let error = s.execute(command, &params).unwrap_err().to_string();
        assert!(error.contains("coordinates out of range"), "{command}: {error}");
        assert_eq!((path(&s, clipped), steps(&s)), (before, n), "{command}");
    }
}

#[test]
fn corner_set_goes_by_anchors_the_selection_and_items_and_fits() {
    let mut s = session();
    let id = square(&mut s);
    let other = line(&mut s, &[(350.0, 10.0), (390.0, 10.0), (390.0, 50.0)], false);
    // Named anchors, of each path by `items`, at once; an open end takes none.
    let items = json!([{"id": id.0, "anchors": [1]}, {"id": other.0, "anchors": [0, 1]}]);
    let n = steps(&s);
    let r = s.execute("addon.pathtools.cornerSet", &json!({"items": items, "radius": 5})).unwrap();
    assert_eq!((r["corners"].clone(), steps(&s)), (json!(2), n + 1));
    assert_eq!((drawn(&s, id, 1), drawn(&s, id, 0), drawn(&s, other, 1)), (5.0, 0.0, 5.0));
    // `ids` with `anchors`, keeping the kind each has.
    s.execute("addon.pathtools.cornerSet", &json!({"ids": [id.0], "anchors": [1], "radius": 9})).unwrap();
    assert_eq!(drawn(&s, id, 1), 9.0);
    // Direct-selected anchors: only their corners, which stay selected as they gain anchors.
    select_anchors(&mut s, id, &[0]);
    s.execute("addon.pathtools.cornerSet", &json!({"radius": 7})).unwrap();
    assert_eq!((drawn(&s, id, 0), drawn(&s, id, 2)), (7.0, 0.0));
    let sel = s.doc().unwrap().selection.anchors[&id].clone();
    let c = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    assert_eq!(c.corners_of(&sel), BTreeSet::from([0]));
    // A radius that doesn't fit is drawn at what does.
    s.execute("addon.pathtools.cornerSet", &json!({"ids": [id.0], "anchors": [2], "radius": 5000})).unwrap();
    assert!(drawn(&s, id, 2) <= 200.0 - 7.0 + 1e-9, "{}", drawn(&s, id, 2));
}

#[test]
fn corner_remove_makes_corners_sharp_and_a_path_plain_again() {
    let mut s = session();
    let id = square(&mut s);
    let plain = path(&s, id);
    s.execute("addon.pathtools.cornerSet", &json!({"anchors": [0, 1], "radius": 10, "kind": "invertedRound"})).unwrap();
    let n = steps(&s);
    let r = s.execute("addon.pathtools.cornerRemove", &json!({"items": [{"id": id.0, "anchors": [0]}]})).unwrap();
    assert_eq!((r["corners"].clone(), steps(&s), drawn(&s, id, 0), drawn(&s, id, 1)), (json!(1), n + 1, 0.0, 10.0));
    s.execute("addon.pathtools.cornerRemove", &json!({})).unwrap();
    assert_eq!((steps(&s), path(&s, id), live(&s, id)), (n + 2, plain, None));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(drawn(&s, id, 1), 10.0);
}

#[test]
fn corner_commands_refuse_bad_params() {
    let mut s = session();
    let id = square(&mut s);
    let smooth = circle(&mut s);
    let i = id.0;
    refuses(
        &mut s,
        "addon.pathtools.cornerSet",
        &[
            json!({"ids": [i]}),
            json!({"ids": [i], "radius": -1}),
            json!({"ids": [i], "radius": 1e308}),
            json!({"ids": [i], "radius": "big"}),
            json!({"ids": [i], "radius": 5, "kind": "spiky"}),
            json!({"ids": [i], "anchors": "all", "radius": 5}),
            json!({"ids": [i], "anchors": [-1], "radius": 5}),
            json!({"ids": [i], "anchors": [9], "radius": 5}),
            json!({"ids": [u64::MAX], "radius": 5}),
            json!({"items": 3, "radius": 5}),
            json!({"items": [{"anchors": [0]}], "radius": 5}),
            json!({"ids": [smooth.0], "radius": 5}),
        ],
    );
    refuses(&mut s, "addon.pathtools.cornerRemove", &[json!({"anchors": [9], "ids": [i]}), json!({"ids": [smooth.0]})]);
    // Locked: left alone.
    s.execute("object.lock", &json!({"ids": [i]})).ok();
    if !s.doc().unwrap().doc.is_editable(id) {
        refuses(&mut s, "addon.pathtools.cornerSet", &[json!({"items": [{"id": i}], "radius": 5})]);
    }
}

#[test]
fn corner_commands_refuse_an_unknown_item_key() {
    let mut s = session();
    let id = square(&mut s);
    let i = id.0;
    let set = json!({"items": [{"id": i, "anchor": [0]}], "radius": 5});
    let e = s.execute("addon.pathtools.cornerSet", &set).unwrap_err().to_string();
    assert!(e.contains("unknown parameter `items[0].anchor`; did you mean `items[0].anchors`?"), "{e}");
    let set_late = json!({"items": [{"id": i, "anchors": [0]}, {"id": i, "radius": 3}], "radius": 5});
    let e = s.execute("addon.pathtools.cornerSet", &set_late).unwrap_err().to_string();
    assert!(e.contains("unknown parameter `items[1].radius`; the command takes: items[1].id, items[1].anchors"), "{e}");
    refuses(&mut s, "addon.pathtools.cornerSet", &[set, set_late]);
    s.execute("addon.pathtools.cornerSet", &json!({"radius": 10})).unwrap();
    let remove = json!({"items": [{"id": i, "anchor": [0]}]});
    let e = s.execute("addon.pathtools.cornerRemove", &remove).unwrap_err().to_string();
    assert!(e.contains("unknown parameter `items[0].anchor`; did you mean `items[0].anchors`?"), "{e}");
    refuses(&mut s, "addon.pathtools.cornerRemove", &[remove]);
    assert_eq!(drawn(&s, id, 0), 10.0);
}

#[test]
fn corner_items_take_their_documented_keys() {
    let mut s = session();
    let id = square(&mut s);
    let i = id.0;
    let r = s.execute("addon.pathtools.cornerSet", &json!({"items": [{"id": i, "anchors": [0]}], "radius": 5})).unwrap();
    assert_eq!((r["corners"].clone(), drawn(&s, id, 0), drawn(&s, id, 1)), (json!(1), 5.0, 0.0));
    // A member without `anchors` takes the request's.
    s.execute("addon.pathtools.cornerSet", &json!({"items": [{"id": i}], "anchors": [2], "radius": 6})).unwrap();
    assert_eq!(drawn(&s, id, 2), 6.0);
    let r = s.execute("addon.pathtools.cornerRemove", &json!({"items": [{"id": i, "anchors": [0]}]})).unwrap();
    assert_eq!((r["corners"].clone(), drawn(&s, id, 0), drawn(&s, id, 2)), (json!(1), 0.0, 6.0));
    // A null `ids` beside `items` is refused and changes nothing.
    assert!(s.execute("addon.pathtools.cornerRemove", &json!({"items": [{"id": i}], "ids": null})).is_err());
    assert_eq!(drawn(&s, id, 2), 6.0);
    s.execute("addon.pathtools.cornerRemove", &json!({"items": [{"id": i}]})).unwrap();
    assert_eq!(drawn(&s, id, 2), 0.0);
}

#[test]
fn corner_commands_refuse_items_with_ids() {
    let mut s = session();
    let id = square(&mut s);
    let other = line(&mut s, &[(350.0, 10.0), (390.0, 10.0), (390.0, 50.0)], false);
    let both = json!({"items": [{"id": id.0, "anchors": [0]}], "ids": [other.0], "radius": 5});
    let e = s.execute("addon.pathtools.cornerSet", &both).unwrap_err().to_string();
    assert!(e.contains("give `items` or `ids`, not both"), "{e}");
    refuses(&mut s, "addon.pathtools.cornerSet", &[both]);
    s.execute("addon.pathtools.cornerSet", &json!({"ids": [id.0], "radius": 5})).unwrap();
    let both = json!({"items": [{"id": id.0}], "ids": [id.0]});
    let e = s.execute("addon.pathtools.cornerRemove", &both).unwrap_err().to_string();
    assert!(e.contains("give `items` or `ids`, not both"), "{e}");
    refuses(&mut s, "addon.pathtools.cornerRemove", &[both]);
}

#[test]
fn saved_corner_steps_with_older_item_keys_still_play() {
    let mut s = session();
    let id = square(&mut s);
    let other = line(&mut s, &[(350.0, 10.0), (390.0, 10.0), (390.0, 50.0)], false);
    let saved = json!({"items": [{"id": id.0, "anchors": [0], "old": 1}], "ids": [other.0], "radius": 5});
    s.replay("addon.pathtools.cornerSet", &saved).unwrap();
    assert_eq!((drawn(&s, id, 0), drawn(&s, id, 1)), (5.0, 0.0));
    s.replay("addon.pathtools.cornerRemove", &json!({"items": [{"id": id.0, "old": 1}]})).unwrap();
    assert_eq!(drawn(&s, id, 0), 0.0);
}

/// A closed five-pointed star about (200, 150): its points at the even indices 0, 2… (the odd
/// numbers counting from 1), its inner corners at the odd ones.
fn star_path(s: &mut Session) -> NodeId {
    let pts: Vec<(f64, f64)> = (0..10)
        .map(|i| {
            let (r, a) = (if i % 2 == 0 { 100.0 } else { 40.0 }, std::f64::consts::PI * f64::from(i) / 5.0);
            (200.0 + r * a.sin(), 150.0 - r * a.cos())
        })
        .collect();
    line(s, &pts, true)
}

/// The cut corners of `id`: anchor indices of its uncut outline with a radius drawn.
fn cut(s: &Session, id: NodeId) -> Vec<usize> {
    let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    (0..lc.base.anchor_count()).filter(|k| lc.drawn_radius(*k) > 0.0).collect()
}

#[test]
fn corner_set_every_takes_the_odd_or_even_numbered_anchors_of_each_path() {
    let mut s = session();
    let star = star_path(&mut s);
    // An open zig-zag: its ends (1st and 5th) take no corner but still count.
    let zig = line(&mut s, &[(10.0, 250.0), (30.0, 210.0), (50.0, 250.0), (70.0, 210.0), (90.0, 250.0)], false);
    select(&mut s, &[star, zig]);
    let n = steps(&s);
    // Odd: the 1st, 3rd, 5th… of each path, as one step.
    let r = s.execute("addon.pathtools.cornerSet", &json!({"radius": 4, "every": "odd"})).unwrap();
    assert_eq!((r["corners"].clone(), steps(&s)), (json!(6), n + 1));
    assert_eq!((cut(&s, star), cut(&s, zig)), (vec![0, 2, 4, 6, 8], vec![2]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((cut(&s, star), cut(&s, zig), steps(&s)), (vec![], vec![], n));
    // Even: the 2nd, 4th, 6th….
    let r = s.execute("addon.pathtools.cornerSet", &json!({"radius": 4, "every": "even"})).unwrap();
    assert_eq!((r["corners"].clone(), steps(&s)), (json!(7), n + 1));
    assert_eq!((cut(&s, star), cut(&s, zig)), (vec![1, 3, 5, 7, 9], vec![1, 3]));
    // "all" (and no `every`) is every chosen corner, as before.
    s.execute("addon.pathtools.cornerSet", &json!({"ids": [zig.0], "radius": 4, "every": "all"})).unwrap();
    assert_eq!(cut(&s, zig), vec![1, 2, 3]);
}

#[test]
fn corner_set_every_filters_the_named_and_direct_selected_anchors() {
    let mut s = session();
    let star = star_path(&mut s);
    // Of the named anchors, only the even-numbered ones (indices 1 and 3); numbers stay the path's.
    let r = s.execute("addon.pathtools.cornerSet", &json!({"ids": [star.0], "anchors": [1, 2, 3, 4], "radius": 3, "every": "even"})).unwrap();
    assert_eq!(r["corners"], json!(2));
    assert_eq!(cut(&s, star), vec![1, 3]);
    // Per path through `items`.
    s.execute("addon.pathtools.cornerSet", &json!({"items": [{"id": star.0, "anchors": [5, 6, 7]}], "radius": 3, "every": "odd"})).unwrap();
    assert_eq!(cut(&s, star), vec![1, 3, 6]);
    // Of the direct-selected anchors.
    s.execute("addon.pathtools.cornerRemove", &json!({"ids": [star.0]})).unwrap();
    select_anchors(&mut s, star, &[7, 8, 9]);
    s.execute("addon.pathtools.cornerSet", &json!({"radius": 3, "every": "odd"})).unwrap();
    assert_eq!(cut(&s, star), vec![8]);
}

#[test]
fn corner_set_every_refuses_bad_values_and_says_when_nothing_is_left() {
    let mut s = session();
    let zig = line(&mut s, &[(10.0, 250.0), (30.0, 210.0), (50.0, 250.0), (70.0, 210.0)], false);
    select(&mut s, &[zig]);
    let i = zig.0;
    refuses(
        &mut s,
        "addon.pathtools.cornerSet",
        &[
            json!({"ids": [i], "radius": 5, "every": "third"}),
            json!({"ids": [i], "radius": 5, "every": "Odd"}),
            json!({"ids": [i], "radius": 5, "every": 2}),
            json!({"ids": [i], "radius": 5, "every": true}),
            json!({"ids": [i], "anchors": [1], "radius": 5, "every": "odd"}),
            json!({"ids": [i], "anchors": [0, 1], "radius": 5, "every": "odd"}),
        ],
    );
    let e = s.execute("addon.pathtools.cornerSet", &json!({"ids": [i], "radius": 5, "every": "third"})).unwrap_err().to_string();
    assert!(e.contains("`every` must be \"all\", \"odd\" or \"even\""), "{e}");
    // The 2nd anchor is a corner, but not an odd-numbered one.
    let e = s.execute("addon.pathtools.cornerSet", &json!({"ids": [i], "anchors": [1], "radius": 5, "every": "odd"})).unwrap_err().to_string();
    assert!(e.contains("odd-numbered"), "{e}");
    // An open end is no corner at all, whatever `every` says.
    let e = s.execute("addon.pathtools.cornerSet", &json!({"ids": [i], "anchors": [0], "radius": 5, "every": "odd"})).unwrap_err().to_string();
    assert!(e.contains("two sides meet"), "{e}");
}

/// A closed house: a 100 × 100 square under a roof, its corners 90°, 90°, 135°, 90° and 135°.
fn house(s: &mut Session) -> NodeId {
    line(s, &[(250.0, 100.0), (350.0, 100.0), (350.0, 200.0), (300.0, 250.0), (250.0, 200.0)], true)
}

#[test]
fn corner_set_angle_range_rounds_only_the_corners_in_it_on_each_path() {
    let mut s = session();
    // The star's points meet at about 38°, its inner corners at about 110°.
    let (star, home) = (star_path(&mut s), house(&mut s));
    select(&mut s, &[star, home]);
    let n = steps(&s);
    // The sharp spikes only: the house has none, the star five, as one step.
    let r = s.execute("addon.pathtools.cornerSet", &json!({"radius": 3, "maxAngle": 60})).unwrap();
    assert_eq!((r["ids"].clone(), r["corners"].clone(), steps(&s)), (json!([star.0]), json!(5), n + 1));
    assert_eq!((cut(&s, star), cut(&s, home)), (vec![0, 2, 4, 6, 8], vec![]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((cut(&s, star), steps(&s)), (vec![], n));
    // Exactly 90°: the house's square corners.
    s.execute("addon.pathtools.cornerSet", &json!({"radius": 3, "minAngle": 90, "maxAngle": 90})).unwrap();
    assert_eq!((cut(&s, star), cut(&s, home)), (vec![], vec![0, 1, 3]));
    // 100° to 140°: the star's inner corners and the roof's; the square corners stay as they are.
    let r = s.execute("addon.pathtools.cornerSet", &json!({"radius": 2, "minAngle": 100, "maxAngle": 140})).unwrap();
    assert_eq!(r["corners"], json!(7));
    assert_eq!((cut(&s, star), cut(&s, home)), (vec![1, 3, 5, 7, 9], vec![0, 1, 2, 3, 4]));
    assert_eq!((drawn(&s, home, 0), drawn(&s, home, 2)), (3.0, 2.0));
    // On top of the named anchors and of `every`.
    s.execute("addon.pathtools.cornerRemove", &json!({})).unwrap();
    s.execute("addon.pathtools.cornerSet", &json!({"ids": [home.0], "anchors": [1, 2, 3], "radius": 4, "minAngle": 80, "maxAngle": 100})).unwrap();
    assert_eq!(cut(&s, home), vec![1, 3]);
    s.execute("addon.pathtools.cornerSet", &json!({"ids": [star.0], "radius": 4, "every": "even", "minAngle": 100})).unwrap();
    assert_eq!(cut(&s, star), vec![1, 3, 5, 7, 9]);
}

#[test]
fn corner_set_angle_range_on_a_three_anchor_path() {
    let mut s = session();
    // An open pen path of three anchors: one corner, of 90°.
    let id = line(&mut s, &[(10.0, 10.0), (60.0, 60.0), (110.0, 10.0)], false);
    select(&mut s, &[id]);
    let e = s.execute("addon.pathtools.cornerSet", &json!({"radius": 5, "maxAngle": 45})).unwrap_err().to_string();
    assert!(e.contains("none of the chosen corners has an angle from 0° to 45°"), "{e}");
    let r = s.execute("addon.pathtools.cornerSet", &json!({"radius": 5, "minAngle": 80, "maxAngle": 100})).unwrap();
    assert_eq!(r["corners"], json!(1));
    assert_eq!(cut(&s, id), vec![1]);
}

#[test]
fn corner_set_angle_range_refuses_bad_values_and_says_when_nothing_matches() {
    let mut s = session();
    let star = star_path(&mut s);
    select(&mut s, &[star]);
    let i = star.0;
    refuses(
        &mut s,
        "addon.pathtools.cornerSet",
        &[
            json!({"ids": [i], "radius": 5, "minAngle": -1}),
            json!({"ids": [i], "radius": 5, "maxAngle": 181}),
            json!({"ids": [i], "radius": 5, "minAngle": 1e308}),
            json!({"ids": [i], "radius": 5, "maxAngle": "sharp"}),
            json!({"ids": [i], "radius": 5, "minAngle": 120, "maxAngle": 60}),
            json!({"ids": [i], "radius": 5, "minAngle": 50, "maxAngle": 100}),
            json!({"ids": [i], "radius": 5, "every": "odd", "minAngle": 100}),
        ],
    );
    let err = |s: &mut Session, p: Value| s.execute("addon.pathtools.cornerSet", &p).unwrap_err().to_string();
    let e = err(&mut s, json!({"ids": [i], "radius": 5, "maxAngle": 200}));
    assert!(e.contains("`maxAngle` must be from 0 to 180 degrees"), "{e}");
    let e = err(&mut s, json!({"ids": [i], "radius": 5, "minAngle": 120, "maxAngle": 60}));
    assert!(e.contains("`minAngle` (120°) can't be more than `maxAngle` (60°)"), "{e}");
    let e = err(&mut s, json!({"ids": [i], "radius": 5, "minAngle": 50, "maxAngle": 100}));
    assert!(e.contains("none of the chosen corners has an angle from 50° to 100°"), "{e}");
    let e = err(&mut s, json!({"ids": [i], "radius": 5, "every": "odd", "minAngle": 100}));
    assert!(e.contains("none of the chosen corners at an odd-numbered anchor (the 1st, 3rd, 5th…) has an angle from 100° to 180°"), "{e}");
}

#[test]
fn the_corner_tool_clicks_drags_and_removes_in_one_step_each() {
    let mut s = session();
    let id = square(&mut s);
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("cornerTool", view).unwrap();
    s.set_tool_option("radius", &json!(15));
    let n = steps(&s);
    let press = |s: &mut Session, k, x, y| s.pointer(&PointerEvent::new(k, x, y), view).unwrap();
    // A click on the top right anchor.
    press(&mut s, PointerKind::Down, 300.0, 100.0);
    press(&mut s, PointerKind::Up, 300.0, 100.0);
    assert_eq!((steps(&s), drawn(&s, id, 1)), (n + 1, 15.0));
    // A drag from the bottom right anchor, previewed, one step.
    press(&mut s, PointerKind::Down, 300.0, 300.0);
    press(&mut s, PointerKind::Drag, 280.0, 280.0);
    assert_eq!(drawn(&s, id, 2), 20.0, "the preview shows");
    press(&mut s, PointerKind::Drag, 270.0, 270.0);
    press(&mut s, PointerKind::Up, 270.0, 270.0);
    assert_eq!((steps(&s), drawn(&s, id, 2)), (n + 2, 30.0));
    // A drag on the marker resizes; a double-click on it removes.
    press(&mut s, PointerKind::Down, 270.0, 270.0);
    press(&mut s, PointerKind::Drag, 260.0, 260.0);
    press(&mut s, PointerKind::Up, 260.0, 260.0);
    assert_eq!((steps(&s), drawn(&s, id, 2)), (n + 3, 40.0));
    press(&mut s, PointerKind::DoubleClick, 260.0, 260.0);
    assert_eq!((steps(&s), drawn(&s, id, 2)), (n + 4, 0.0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(drawn(&s, id, 2), 40.0);
    // A click on a marker selects the corner and loads its values.
    press(&mut s, PointerKind::Down, 285.0, 115.0);
    press(&mut s, PointerKind::Up, 285.0, 115.0);
    assert_eq!(steps(&s), n + 3, "selecting is no edit");
    assert_eq!(s.doc().unwrap().selection.anchors.get(&id).map(|a| a.len()), Some(2));
    // The bottom right one, resized by its marker, loads its radius.
    press(&mut s, PointerKind::Down, 260.0, 260.0);
    press(&mut s, PointerKind::Up, 260.0, 260.0);
    assert_eq!(s.tool_options_of("cornerTool")["radius"], json!(40.0));
    // An Alt-marquee over the left side: both anchors, in one step.
    let alt = vectorcraft_tools::Mods { alt: true, ..Default::default() };
    for (k, x, y) in [(PointerKind::Down, 50.0, 50.0), (PointerKind::Drag, 150.0, 350.0), (PointerKind::Up, 150.0, 350.0)] {
        s.pointer(&PointerEvent::new(k, x, y).with_mods(alt), view).unwrap();
    }
    assert_eq!((steps(&s), drawn(&s, id, 0), drawn(&s, id, 3)), (n + 4, 40.0, 40.0));
}

/// With the Corner Tool's Use Last Corner Radius on, a kept drag's radius is the tool's and is stored
/// with its settings, as the option is. With Real-Time Drawing off the edit runs only at the
/// release: one refused then leaves the radius the tool had.
#[test]
fn a_corner_tool_drag_leaves_its_radius_only_when_the_edit_is_kept() {
    let mut s = session();
    let id = square(&mut s);
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    // Set while another tool is active: the Corner Tool has it when it is chosen.
    s.set_tool_option_cmd(&json!({"tool": "cornerTool", "key": "useLastRadius", "value": true})).unwrap();
    assert_eq!(s.prefs.tool_settings["cornerTool"]["useLastRadius"], json!(true), "stored");
    assert!(!s.corner_tool_uses_last_radius(), "another tool is active");
    s.prefs.real_time_drawing = false;
    s.select_tool("cornerTool", view).unwrap();
    let press = |s: &mut Session, k, x, y| s.pointer(&PointerEvent::new(k, x, y), view).unwrap();
    press(&mut s, PointerKind::Down, 300.0, 300.0);
    press(&mut s, PointerKind::Drag, 270.0, 270.0);
    press(&mut s, PointerKind::Up, 270.0, 270.0);
    assert_eq!(drawn(&s, id, 2), 30.0);
    assert_eq!(s.tool_options_of("cornerTool")["radius"], json!(30.0));
    assert_eq!(s.prefs.tool_settings["cornerTool"]["radius"], json!(30.0), "stored");

    let n = steps(&s);
    press(&mut s, PointerKind::Down, 300.0, 100.0);
    press(&mut s, PointerKind::Drag, 260.0, 140.0);
    // Locked under the drag: the command finds no corner it can edit.
    let interaction = s.doc_mut().unwrap().interaction.as_mut().unwrap();
    std::sync::Arc::make_mut(&mut interaction.doc).node_mut(id).unwrap().locked = true;
    press(&mut s, PointerKind::Up, 260.0, 140.0);
    assert_eq!((steps(&s), drawn(&s, id, 1)), (n, 0.0), "refused");
    assert_eq!(s.tool_options_of("cornerTool")["radius"], json!(30.0));
    assert_eq!(s.prefs.tool_settings["cornerTool"]["radius"], json!(30.0));
}

/// Use Last Corner Radius is on again at the next launch, with the tool's radius. Saved preferences
/// that still hold `cornerToolUsesLastRadius`, which is no preference, load as if it were not there.
#[test]
fn the_corner_tools_last_radius_option_is_saved_with_its_other_options() {
    let mut s = session();
    s.set_tool_option_cmd(&json!({"tool": "cornerTool", "values": {"radius": 24, "useLastRadius": true}})).unwrap();
    let mut saved = serde_json::to_value(&s.prefs).unwrap();
    saved["cornerToolUsesLastRadius"] = json!(false);
    let mut next = session();
    assert_eq!(next.tool_options_of("cornerTool")["useLastRadius"], json!(false), "off by default");
    next.apply_prefs(serde_json::from_value(saved).unwrap());
    next.select_tool("cornerTool", ViewInfo::default()).unwrap();
    assert!(next.corner_tool_uses_last_radius());
    assert_eq!(next.tool_options_of("cornerTool")["radius"], json!(24.0));
    assert!(next.execute("prefs.set", &json!({"key": "cornerToolUsesLastRadius", "value": true})).is_err());
}

/// With the Corner Tool's Use Last Corner Radius on, a drag whose release was lost leaves its radius
/// in the tool before the next press, whose click cuts with it as an undo step of its own. A radius set
/// in the tool since that drag stays.
#[test]
fn a_corner_tool_drag_whose_release_was_lost_leaves_its_radius() {
    for (real_time, set, want) in [(true, None, 30.0), (false, None, 30.0), (true, Some(12.0), 12.0)] {
        let case = format!("real time {real_time}, set {set:?}");
        let mut s = session();
        let id = square(&mut s);
        let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
        s.set_tool_option_cmd(&json!({"tool": "cornerTool", "key": "useLastRadius", "value": true})).unwrap();
        s.prefs.real_time_drawing = real_time;
        s.select_tool("cornerTool", view).unwrap();
        let n = steps(&s);
        let press = |s: &mut Session, k, x, y| s.pointer(&PointerEvent::new(k, x, y), view).unwrap();
        press(&mut s, PointerKind::Down, 300.0, 300.0);
        press(&mut s, PointerKind::Drag, 270.0, 270.0);
        if let Some(r) = set {
            s.set_tool_option_cmd(&json!({"tool": "cornerTool", "key": "radius", "value": r})).unwrap();
        }
        // No release: the next press is on the top right anchor.
        press(&mut s, PointerKind::Down, 300.0, 100.0);
        assert_eq!((steps(&s), drawn(&s, id, 2)), (n + 1, 30.0), "the drag is kept, {case}");
        assert_eq!(s.tool_options_of("cornerTool")["radius"], json!(want), "{case}");
        assert_eq!(s.prefs.tool_settings["cornerTool"]["radius"], json!(want), "stored, {case}");
        press(&mut s, PointerKind::Up, 300.0, 100.0);
        assert_eq!((steps(&s), drawn(&s, id, 1)), (n + 2, want), "the click cuts with it, {case}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((drawn(&s, id, 1), drawn(&s, id, 2)), (0.0, 30.0), "{case}");
    }
}

// ---------- Slide Anchor Along Path ----------

#[test]
fn slide_anchor_moves_it_along_the_path_as_one_undo_step() {
    let mut s = session();
    let e = circle(&mut s);
    let before = path(&s, e);
    let area = kurbo::Shape::area(&before.to_bezpath()).abs();
    let want = before.subpaths[0].segment(3);
    let n = steps(&s);
    let r = s.execute("addon.pathtools.slideAnchor", &json!({"id": e.0, "anchor": 3, "t": 0.5})).unwrap();
    assert!(r["strayed"].as_f64().unwrap() < 0.05, "{r}");
    let after = path(&s, e);
    assert_eq!((steps(&s), after.anchor_count()), (n + 1, 16));
    assert!(after.subpaths[0].anchors[3].p.distance(kurbo::ParamCurve::eval(&want, 0.5)) < 1e-9);
    assert!((kurbo::Shape::area(&after.to_bezpath()).abs() / area - 1.0).abs() < 1e-3);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, e), before);
    // No move, no step.
    s.execute("addon.pathtools.slideAnchor", &json!({"id": e.0, "anchor": 3, "t": 0})).unwrap();
    assert_eq!(steps(&s), n);
}

#[test]
fn slide_anchor_refuses_bad_params() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)], false);
    let i = l.0;
    refuses(
        &mut s,
        "addon.pathtools.slideAnchor",
        &[
            json!({"id": i, "anchor": 0, "t": 0.5}),
            json!({"id": i, "anchor": 2, "t": -0.5}),
            json!({"id": i, "anchor": 9, "t": 0.5}),
            json!({"id": i, "anchor": 1, "t": 1.5}),
            json!({"id": i, "anchor": 1}),
            json!({"id": i, "t": 0.5}),
            json!({"id": i, "subpath": 4, "anchor": 1, "t": 0.5}),
            json!({"id": u64::MAX, "anchor": 1, "t": 0.5}),
        ],
    );
}

#[test]
fn the_slide_tool_previews_and_commits_one_step() {
    let mut s = session();
    let l = line(&mut s, &[(100.0, 100.0), (200.0, 100.0), (300.0, 100.0)], false);
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("slideAnchor", view).unwrap();
    let n = steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 250.0, 120.0), view).unwrap();
    let at = |s: &Session| path(s, l).subpaths[0].anchors[1].p;
    assert!(at(&s).distance(Point::new(250.0, 100.0)) < 1e-3, "the preview shows");
    s.pointer(&PointerEvent::new(PointerKind::Drag, 280.0, 90.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 280.0, 90.0), view).unwrap();
    assert!(steps(&s) == n + 1 && at(&s).distance(Point::new(280.0, 100.0)) < 1e-3);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(at(&s), Point::new(200.0, 100.0));
}

/// The Tangent Circle tool's release draws the circle and then tells the tool, which forgets the
/// first segment. When the command fails the session does not tell the tool, so the first segment
/// stays picked: the circle shows again over the second segment. The second click draws it in one
/// undo step.
#[test]
fn the_tangent_circle_tool_keeps_its_first_segment_when_drawing_fails() {
    let mut s = session();
    line(&mut s, &[(100.0, 100.0), (300.0, 100.0)], false);
    line(&mut s, &[(100.0, 140.0), (300.0, 140.0)], false);
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("tangentCircle", view).unwrap();
    let at = |s: &mut Session, kind, x, y| s.pointer(&PointerEvent::new(kind, x, y), view);
    let shown = |s: &mut Session| {
        at(s, PointerKind::Move, 200.0, 139.0).unwrap();
        s.overlays(view).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text.starts_with("R: 20.00")))
    };
    at(&mut s, PointerKind::Down, 150.0, 101.0).unwrap();
    at(&mut s, PointerKind::Up, 150.0, 101.0).unwrap();
    assert!(shown(&mut s), "the first segment is picked");
    // The tool's release with a command that fails: three points on one line.
    let n = steps(&s);
    let failing = Action::Exec("shape.circleThroughPoints".into(), json!({"points": [[0, 0], [10, 0], [20, 0]]}));
    assert!(s.apply_actions(vec![failing, Action::Notify("tangentCircle.drawn".into())]).is_err());
    assert_eq!(steps(&s), n, "nothing drawn");
    assert!(shown(&mut s), "the first segment is still picked");
    at(&mut s, PointerKind::Down, 200.0, 139.0).unwrap();
    at(&mut s, PointerKind::Up, 200.0, 139.0).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert!(!shown(&mut s), "the first segment is forgotten once the circle is drawn");
}

/// With Add Points to Existing Paths on, the Tangent Circle tool's circle and an anchor point where
/// it touches each line are one undo step; the lines keep their shape, and one Undo takes all of it
/// back.
#[test]
fn the_tangent_circle_tool_adds_points_where_the_circle_touches_in_one_step() {
    let mut s = session();
    let a = line(&mut s, &[(100.0, 100.0), (300.0, 100.0)], false);
    let b = line(&mut s, &[(100.0, 140.0), (300.0, 140.0)], false);
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("tangentCircle", view).unwrap();
    s.set_tool_option("addPoints", &json!(true));
    let n = steps(&s);
    for (kind, x, y) in
        [(PointerKind::Down, 150.0, 101.0), (PointerKind::Up, 150.0, 101.0), (PointerKind::Down, 200.0, 139.0), (PointerKind::Up, 200.0, 139.0)]
    {
        s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    assert_eq!(steps(&s), n + 1, "one undo step");
    let points = |s: &Session, id| path(s, id).subpaths[0].anchors.iter().map(|a| (a.p.x, a.p.y)).collect::<Vec<_>>();
    let near = |got: Vec<(f64, f64)>, want: &[(f64, f64)]| {
        got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g.0 - w.0).abs() < 1e-6 && (g.1 - w.1).abs() < 1e-6)
    };
    assert!(near(points(&s, a), &[(100.0, 100.0), (150.0, 100.0), (300.0, 100.0)]), "{:?}", points(&s, a));
    assert!(near(points(&s, b), &[(100.0, 140.0), (150.0, 140.0), (300.0, 140.0)]), "{:?}", points(&s, b));
    let st = s.doc().unwrap();
    let [circle] = st.selection.objects[..] else { panic!("{:?}", st.selection.objects) };
    let r = st.doc.node(circle).and_then(|c| c.path_data()).and_then(|pd| pd.bounds()).unwrap();
    assert!((r.x0 - 130.0).abs() < 1e-6 && (r.y0 - 100.0).abs() < 1e-6 && (r.width() - 40.0).abs() < 1e-6, "{r:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((steps(&s), points(&s, a).len(), points(&s, b).len()), (n, 2, 2));
    assert!(s.doc().unwrap().doc.node(circle).is_none(), "the circle is gone too");
}

#[test]
fn tangent_circle_with_added_points_follows_select_newly_drawn_objects() {
    use PointerKind::{Down, Up};
    for select_new in [true, false] {
        for both_selected in [true, false] {
            let mut s = session();
            s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": select_new})).unwrap();
            let a = line(&mut s, &[(100.0, 100.0), (300.0, 100.0)], false);
            let b = line(&mut s, &[(100.0, 140.0), (300.0, 140.0)], false);
            let other = line(&mut s, &[(100.0, 240.0), (300.0, 240.0)], false);
            let before = if both_selected { vec![a, b, other] } else { vec![a, other] };
            s.select(|_, sel| {
                sel.set(before.iter().copied());
                sel.anchors.insert(a, BTreeSet::from([(0, 0)]));
                sel.anchors.insert(other, BTreeSet::from([(0, 0)]));
            })
            .unwrap();
            let before_anchors = s.doc().unwrap().selection.anchors.clone();
            let mut after_anchors = before_anchors.clone();
            after_anchors.remove(&a);
            if select_new {
                after_anchors.clear();
            }
            let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
            s.select_tool("tangentCircle", view).unwrap();
            s.set_tool_option("addPoints", &json!(true));
            let n = steps(&s);
            for (kind, x, y) in [(Down, 150.0, 101.0), (Up, 150.0, 101.0), (Down, 200.0, 139.0), (Up, 200.0, 139.0)] {
                s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
            }

            let st = s.doc().unwrap();
            let children = st.doc.layers[0].children().unwrap();
            assert_eq!(children.len(), 4);
            let circle = children.last().unwrap().id;
            let after = if select_new { vec![circle] } else { before.clone() };
            assert_eq!(st.selection.objects, after);
            assert_eq!(st.selection.anchors, after_anchors);
            let anchor_counts = |s: &Session| [a, b].map(|id| path(s, id).subpaths[0].anchors.len());
            assert_eq!(anchor_counts(&s), [3, 3]);
            assert_eq!(steps(&s), n + 1);

            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(steps(&s), n);
            assert_eq!(s.doc().unwrap().selection.objects, before);
            assert_eq!(s.doc().unwrap().selection.anchors, before_anchors);
            assert_eq!(anchor_counts(&s), [2, 2]);
            assert!(s.doc().unwrap().doc.node(circle).is_none());

            s.execute("edit.redo", &json!({})).unwrap();
            assert_eq!(s.doc().unwrap().selection.objects, after);
            assert_eq!(s.doc().unwrap().selection.anchors, after_anchors);
            assert_eq!(anchor_counts(&s), [3, 3]);
            assert!(s.doc().unwrap().doc.node(circle).is_some());
        }
    }
}

#[test]
fn tangent_circle_clears_picks_on_paths_changed_by_global_edit() {
    use PointerKind::{Down, Up};
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "selectNewlyDrawnObjects", "value": false})).unwrap();
    let a = line(&mut s, &[(100.0, 100.0), (300.0, 100.0)], false);
    line(&mut s, &[(100.0, 140.0), (250.0, 140.0)], false);
    let copy = line(&mut s, &[(100.0, 200.0), (300.0, 200.0)], false);
    let other = line(&mut s, &[(100.0, 240.0), (200.0, 240.0)], false);
    select(&mut s, &[a]);
    let global_edit = s.execute("select.globalEdit", &json!({"size": true})).unwrap();
    assert_eq!(global_edit["ids"], json!([a.0, copy.0]));

    let anchors = BTreeSet::from([(0, 0), (0, 1)]);
    let segments = BTreeSet::from([(0, 0)]);
    s.select(|_, sel| {
        sel.set([a, copy, other]);
        for id in [copy, other] {
            sel.anchors.insert(id, anchors.clone());
            sel.segments.insert(id, segments.clone());
        }
    })
    .unwrap();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("tangentCircle", view).unwrap();
    s.set_tool_option("addPoints", &json!(true));
    for (kind, x, y) in [(Down, 150.0, 101.0), (Up, 150.0, 101.0), (Down, 200.0, 139.0), (Up, 200.0, 139.0)] {
        s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }

    assert_eq!(path(&s, copy).subpaths[0].anchors.len(), 3);
    let selection = &s.doc().unwrap().selection;
    assert_eq!(selection.objects, [a, copy, other]);
    assert_eq!(selection.anchors, BTreeMap::from([(other, anchors)]));
    assert_eq!(selection.segments, BTreeMap::from([(other, segments)]));
}

/// In Draw Behind, the Tangent Circle tool's circle goes behind the object selected before the
/// clicks, also when Add Points to Existing Paths adds anchors to lines that were not selected.
#[test]
fn the_tangent_circle_tool_adding_points_draws_behind_the_selection() {
    let mut s = session();
    line(&mut s, &[(100.0, 100.0), (300.0, 100.0)], false);
    line(&mut s, &[(100.0, 140.0), (300.0, 140.0)], false);
    let other = line(&mut s, &[(100.0, 400.0), (300.0, 400.0)], false);
    select(&mut s, &[other]);
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("tangentCircle", view).unwrap();
    s.set_tool_option("addPoints", &json!(true));
    for (kind, x, y) in
        [(PointerKind::Down, 150.0, 101.0), (PointerKind::Up, 150.0, 101.0), (PointerKind::Down, 200.0, 139.0), (PointerKind::Up, 200.0, 139.0)]
    {
        s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    let st = s.doc().unwrap();
    let [circle] = st.selection.objects[..] else { panic!("{:?}", st.selection.objects) };
    let at = |id| st.doc.position(id).map(|(parent, index, _)| (parent, index));
    let (Some((p, c)), Some((q, o))) = (at(circle), at(other)) else { panic!("not placed") };
    assert!(p == q && c + 1 == o, "the circle is right behind the selected line: {c} and {o}");
}

/// The Tangent Circle tool draws on the current layer, also when Add Points to Existing Paths puts
/// back a selection on another layer, and shows the warning of an anchor point that expands Live
/// Corners.
#[test]
fn the_tangent_circle_tool_adding_points_keeps_the_layer_and_shows_the_warning() {
    let mut s = session();
    let selected = line(&mut s, &[(100.0, 280.0), (300.0, 280.0)], false);
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    s.execute("object.setLiveShape", &json!({"radius": 40})).unwrap();
    line(&mut s, &[(250.0, 20.0), (250.0, 200.0)], false);
    s.execute("layer.new", &json!({"top": true})).unwrap();
    let top = s.doc().unwrap().doc.layers[1].id;
    select(&mut s, &[selected]);
    s.execute("layer.setCurrent", &json!({"id": top.0})).unwrap();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("tangentCircle", view).unwrap();
    s.set_tool_option("addPoints", &json!(true));
    // The middle of the top right corner's curve, 40 pt from (160, 140), and the line beside it.
    let reach = 40.0 * std::f64::consts::FRAC_1_SQRT_2;
    let (x, y) = (160.0 + reach, 140.0 - reach);
    let mut shown = vec![];
    for (kind, x, y) in [(PointerKind::Down, x, y), (PointerKind::Up, x, y), (PointerKind::Down, 250.0, 86.0), (PointerKind::Up, 250.0, 86.0)] {
        shown = s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    let st = s.doc().unwrap();
    let [circle] = st.selection.objects[..] else { panic!("{:?}", st.selection.objects) };
    assert_eq!((st.doc.layer_containing(circle), st.current_layer()), (Some(top), Some(top)));
    assert_eq!(st.highlighted_rows(), [top]);
    assert!(shown.iter().any(|r| matches!(r, crate::UiRequest::Status(w) if w.contains("Live Corners"))), "{shown:?}");
}

/// Add Points to Existing Paths splits a path just drawn on a locked artboard, and Draw Behind still puts the circle
/// behind it: the selection put back keeps it editable.
#[test]
fn the_tangent_circle_tool_adding_points_splits_new_art_on_a_locked_artboard() {
    let mut s = session();
    let below = line(&mut s, &[(100.0, 140.0), (300.0, 140.0)], false);
    s.execute("artboard.setProps", &json!({"index": 0, "height": 120})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let new = line(&mut s, &[(100.0, 100.0), (300.0, 100.0)], false);
    assert!(s.doc().unwrap().selection.new_art.contains(&new));
    s.execute("view.drawMode", &json!({"mode": "behind"})).unwrap();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("tangentCircle", view).unwrap();
    s.set_tool_option("addPoints", &json!(true));
    let undo = steps(&s);
    for (kind, x, y) in
        [(PointerKind::Down, 150.0, 101.0), (PointerKind::Up, 150.0, 101.0), (PointerKind::Down, 200.0, 139.0), (PointerKind::Up, 200.0, 139.0)]
    {
        s.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
    }
    assert_eq!((path(&s, new).anchor_count(), path(&s, below).anchor_count(), steps(&s)), (3, 3, undo + 1));
    let st = s.doc().unwrap();
    let order: Vec<NodeId> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    let [circle] = st.selection.objects[..] else { panic!("{:?}", st.selection.objects) };
    assert_eq!(order, [below, circle, new]);
}

/// A batch step that puts the selection back keeps only the art editable on a locked artboard that was new when the
/// batch started. Anywhere else `restoredNewArt` is an unknown parameter.
#[test]
fn a_batch_restores_only_art_that_was_new_when_it_started() {
    let mut s = session();
    let old = line(&mut s, &[(100.0, 100.0), (300.0, 100.0)], false);
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let new = line(&mut s, &[(100.0, 140.0), (300.0, 140.0)], false);
    let step = |id: NodeId| json!({"command": "select.set", "params": {"ids": [id.0], "restoredNewArt": [id.0]}});
    let restore = |id: NodeId| {
        let mut step = step(id);
        step["restoredSelection"] = json!(true);
        json!({"commands": [{"command": "select.none", "params": {}}, step]})
    };
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (st.selection.objects.clone(), st.doc.is_editable(old), st.doc.is_editable(new))
    };

    for (command, params) in [("command.batch", json!({"commands": [step(new)]})), ("select.set", step(new)["params"].clone())] {
        match s.execute(command, &params) {
            Err(crate::EngineError::BadParams { cmd, msg }) => {
                assert_eq!((cmd.as_str(), msg.as_str()), ("select.set", "unknown parameter `restoredNewArt`; the command takes: ids"));
            }
            other => panic!("{command}: {other:?}"),
        }
        assert_eq!(state(&s), (vec![new], false, true), "{command}");
    }

    s.execute("command.batch", &restore(new)).unwrap();
    assert_eq!(state(&s), (vec![new], false, true));
    // Other art fails the batch, and so does a malformed list before the first step runs: nothing is left of either.
    let journaled = s.journal.len();
    let refused = s.execute("command.batch", &restore(old)).unwrap_err().to_string();
    assert!(refused.ends_with(&format!("object {} was not new art when the batch started", old.0)), "{refused}");
    let mut malformed = restore(new);
    malformed["commands"][1]["params"]["restoredNewArt"] = json!(["new"]);
    let error = s.execute("command.batch", &malformed).unwrap_err();
    assert!(matches!(&error, crate::EngineError::BadParams { cmd, .. } if cmd == "select.set"), "{error:?}");
    assert_eq!((state(&s), s.journal.len()), ((vec![new], false, true), journaled));

    // A type selection that adds to the current one restores nothing.
    let adding = json!({"commands": [
        {"command": "select.typePath", "params": {"ids": [new.0], "mode": "add", "restoredNewArt": [new.0]}, "restoredSelection": true}
    ]});
    let error = s.execute("command.batch", &adding).unwrap_err().to_string();
    assert!(error.contains("unknown parameter `restoredNewArt`"), "{error}");
}

/// Revert keeps a document's id, but its art is no longer the art that was new when the batch started.
#[test]
fn a_batch_restores_no_new_art_after_a_revert() {
    let mut s = session();
    let dir = vectorcraft_testkit::TempDir::new("restored-new-art-revert");
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let new = line(&mut s, &[(100.0, 100.0), (300.0, 100.0)], false);
    s.execute("document.save", &json!({"path": dir.join("new.vectorcraft").to_string_lossy()})).unwrap();
    s.execute("object.setProps", &json!({"ids": [new.0], "name": "Changed after the save"})).unwrap();
    assert!(s.doc().unwrap().selection.new_art.contains(&new));
    let revert = json!({"commands": [
        {"command": "file.revert", "params": {}},
        {"command": "select.set", "params": {"ids": [new.0], "restoredNewArt": [new.0]}, "restoredSelection": true}
    ]});
    let refused = s.execute("command.batch", &revert).unwrap_err().to_string();
    assert!(refused.ends_with(&format!("object {} was not new art when the batch started", new.0)), "{refused}");
}

#[test]
fn divide_into_dashes_cuts_a_path_into_open_pieces_keeping_its_look() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (100.0, 0.0)], false);
    select(&mut s, &[l]);
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    let n = steps(&s);
    let r = s.execute("addon.pathtools.divideDashes", &json!({"dash": 30, "gap": 10})).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    // 30 + 10 + 30 + 10 + 20: the gaps are left empty.
    let pieces = ids(&r);
    assert_eq!((pieces.len(), r["dashes"].clone()), (3, json!(3)));
    let st = s.doc().unwrap();
    let spans: Vec<(f64, f64)> = pieces.iter().map(|id| path(&s, *id).bounds().map(|b| (b.x0, b.x1)).unwrap()).collect();
    let want = [(0.0, 30.0), (40.0, 70.0), (80.0, 100.0)];
    assert_eq!(spans.len(), want.len());
    assert!(spans.iter().zip(want).all(|(a, b)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6), "{spans:?}");
    assert!(pieces.iter().all(|id| st.doc.node(*id).unwrap().appearance.stroke_width() == 3.0), "the stroke stays");
    assert_eq!(st.selection.objects, pieces);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, l).anchor_count(), 2);
    // Kept gaps; fitted 25s with no gap.
    let r = s.execute("addon.pathtools.divideDashes", &json!({"dash": 30, "gap": 10, "removeGaps": false})).unwrap();
    assert_eq!((ids(&r).len(), r["dashes"].clone()), (5, json!(3)));
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute("addon.pathtools.divideDashes", &json!({"dash": 30, "fit": true})).unwrap();
    let spans: Vec<f64> = ids(&r).iter().map(|id| path(&s, *id).bounds().unwrap().width()).collect();
    assert_eq!(spans.len(), 3);
    assert!(spans.iter().all(|w| (w - 100.0 / 3.0).abs() < 1e-6), "{spans:?}");
}

#[test]
fn divide_into_dashes_divides_only_the_selected_segments() {
    let mut s = session();
    let u = line(&mut s, &[(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)], false);
    // The middle side, between anchors 1 and 2.
    select_anchors(&mut s, u, &[1, 2]);
    let r = s.execute("addon.pathtools.divideDashes", &json!({"dash": 10})).unwrap();
    let pieces = ids(&r);
    assert_eq!((pieces.len(), r["dashes"].clone()), (6, json!(4)), "the first side, four dashes, the last side");
    assert_eq!(path(&s, pieces[0]).bounds().unwrap().width(), 40.0);
    let layer: Vec<NodeId> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(layer, pieces, "in the path's place, in order");
}

#[test]
fn divide_into_dashes_refuses_bad_params_and_too_many_pieces() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (1e5, 0.0)], false);
    select(&mut s, &[l]);
    refuses(
        &mut s,
        "addon.pathtools.divideDashes",
        &[
            json!({"dash": 0}),
            json!({"dash": -5}),
            json!({"dash": 1e308}),
            json!({"dash": "10"}),
            json!({"gap": -1}),
            json!({"gap": 2e6}),
            json!({"fit": "yes"}),
            json!({"removeGaps": 1}),
            json!({"dash": 0.5}),
        ],
    );
    // 200000 pieces refused above; 1000 is fine.
    assert_eq!(s.execute("addon.pathtools.divideDashes", &json!({"dash": 100})).unwrap()["dashes"], json!(1000));
    s.execute("select.none", &json!({})).unwrap();
    refuses(&mut s, "addon.pathtools.divideDashes", &[json!({})]);
}

/// The dashes made of `r`'s ids: (first x, last x) of each, by its anchors.
fn dash_spans(s: &Session, r: &Value) -> Vec<(f64, f64)> {
    ids(r).iter().map(|id| path(s, *id).bounds().map(|b| (b.x0, b.x1)).unwrap()).collect()
}

fn near(a: &[(f64, f64)], b: &[(f64, f64)]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6)
}

#[test]
fn expand_dashes_makes_an_open_path_of_each_dash_keeping_the_stroke() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (100.0, 0.0)], false);
    select(&mut s, &[l]);
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("stroke.set", &json!({"weight": 3, "cap": "round", "dash": [30, 10]})).unwrap();
    let n = steps(&s);
    let r = s.execute("addon.pathtools.expandDashes", &json!({})).unwrap();
    assert_eq!(steps(&s), n + 1, "one undo step");
    assert!(near(&dash_spans(&s, &r), &[(0.0, 30.0), (40.0, 70.0), (80.0, 100.0)]), "{:?}", dash_spans(&s, &r));
    assert_eq!(r["dashes"], json!(3));
    let st = s.doc().unwrap();
    for id in ids(&r) {
        let node = st.doc.node(id).unwrap();
        let stroke = node.appearance.stroke().unwrap();
        assert_eq!((stroke.width, stroke.cap, stroke.dash.clone()), (3.0, vectorcraft_doc::LineCap::Round, None), "the stroke stays, dashes off");
        assert!(!path(&s, id).subpaths[0].closed);
    }
    assert_eq!(st.selection.objects, ids(&r));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(l).unwrap().appearance.stroke().unwrap().dash.is_some());
    // The offset shifts the pattern as the stroke draws it: 20 into the first dash.
    s.execute("stroke.set", &json!({"dashOffset": 20})).unwrap();
    let r = s.execute("addon.pathtools.expandDashes", &json!({"ids": [l.0]})).unwrap();
    assert!(near(&dash_spans(&s, &r), &[(0.0, 10.0), (20.0, 50.0), (60.0, 90.0)]), "{:?}", dash_spans(&s, &r));
}

#[test]
fn expand_dashes_keeps_the_fill_below_and_follows_aligned_corners() {
    let mut s = session();
    let rect = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 60})).unwrap());
    select(&mut s, &[rect]);
    s.execute("stroke.set", &json!({"dash": [20, 20]})).unwrap();
    let had_fill = !s.doc().unwrap().doc.node(rect).unwrap().appearance.fill_paint().is_none();
    let r = s.execute("addon.pathtools.expandDashes", &json!({})).unwrap();
    // 320 round: eight dashes of 20, a dash bending round each corner it meets.
    let pieces = ids(&r);
    assert_eq!(pieces.len(), 8);
    let st = s.doc().unwrap();
    let layer: Vec<NodeId> = st.doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    if had_fill {
        let kept = st.doc.node(rect).unwrap();
        assert!(kept.appearance.stroke().is_none() && kept.appearance.fill().is_some(), "the fill stays on the rectangle");
        assert_eq!(layer, [vec![rect], pieces.clone()].concat(), "the fill below its dashes");
    } else {
        assert_eq!(layer, pieces);
    }
    assert!(pieces.iter().all(|id| st.doc.node(*id).unwrap().appearance.fill().is_none()), "an open dash isn't filled");
    s.execute("edit.undo", &json!({})).unwrap();
    // Aligned to corners: a dash centred on each corner, the four sides each starting and ending
    // on half a dash; 12 dashes along the sides.
    s.execute("stroke.set", &json!({"dash": [10, 10], "alignDashes": true})).unwrap();
    let r = s.execute("addon.pathtools.expandDashes", &json!({})).unwrap();
    let corners = [Point::new(0.0, 0.0), Point::new(100.0, 0.0), Point::new(100.0, 60.0), Point::new(0.0, 60.0)];
    let mut centred = 0;
    for id in ids(&r) {
        let sp = path(&s, id).subpaths[0].clone();
        if let [a, b, c] = &*sp.anchors.to_vec()
            && corners.iter().any(|k| b.p.distance(*k) < 1e-6)
        {
            assert!((a.p.distance(b.p) - 5.0).abs() < 1e-6 && (c.p.distance(b.p) - 5.0).abs() < 1e-6, "{sp:?}");
            centred += 1;
        }
    }
    assert_eq!((ids(&r).len(), centred), (16, 4));
}

#[test]
fn expand_dashes_turns_dots_into_paths_on_their_point_and_releases_compound_paths() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (100.0, 0.0)], false);
    select(&mut s, &[l]);
    s.execute("stroke.set", &json!({"dash": [0, 20], "cap": "round"})).unwrap();
    let r = s.execute("addon.pathtools.expandDashes", &json!({})).unwrap();
    let dots = ids(&r);
    assert_eq!(dots.len(), 6, "a dot every 20 from 0 to 100");
    assert!(dots.iter().all(|id| path(&s, *id).bounds().unwrap().width() == 0.0));
    s.execute("edit.undo", &json!({})).unwrap();
    // Under a butt cap a dot paints nothing, so there is nothing to expand.
    s.execute("stroke.set", &json!({"cap": "butt"})).unwrap();
    refuses(&mut s, "addon.pathtools.expandDashes", &[json!({})]);
    // A compound path's dashes are paths of their own with its stroke.
    let a = line(&mut s, &[(0.0, 100.0), (50.0, 100.0)], false);
    let b = line(&mut s, &[(0.0, 120.0), (50.0, 120.0)], false);
    select(&mut s, &[a, b]);
    let c = id_of(&s.execute("object.compoundPath.make", &json!({})).unwrap());
    s.execute("stroke.set", &json!({"weight": 2, "dash": [20, 10], "cap": "butt"})).unwrap();
    let r = s.execute("addon.pathtools.expandDashes", &json!({})).unwrap();
    // Each 50 line: 20, gap, 20.
    let st = s.doc().unwrap();
    assert_eq!(ids(&r).len(), 4);
    for id in ids(&r) {
        let n = st.doc.node(id).unwrap();
        assert!(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }), "a plain path");
        assert_eq!(n.appearance.stroke_width(), 2.0);
        assert!(n.appearance.stroke().unwrap().dash.is_none());
    }
    assert!(st.doc.node(c).is_none_or(|n| n.appearance.stroke().is_none()), "the compound path's dashes are gone from it");
}

#[test]
fn expand_dashes_refuses_without_dashes_and_past_the_limit() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (1e5, 0.0)], false);
    refuses(&mut s, "addon.pathtools.expandDashes", &[json!({})]);
    select(&mut s, &[l]);
    refuses(&mut s, "addon.pathtools.expandDashes", &[json!({}), json!({"ids": "x"}), json!({"zzz": 1})]);
    // 125000 dashes refused; 1000 are fine.
    s.execute("stroke.set", &json!({"dash": [0.4, 0.4]})).unwrap();
    refuses(&mut s, "addon.pathtools.expandDashes", &[json!({})]);
    s.execute("stroke.set", &json!({"dash": [50, 50]})).unwrap();
    assert_eq!(s.execute("addon.pathtools.expandDashes", &json!({})).unwrap()["dashes"], json!(1000));
}
