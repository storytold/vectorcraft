//! The length of the selected paths ([`Session::selection_path_length`]) and `object.setLength`,
//! which scales the selection to a length.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, NodeKind};
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::cmd::lengths_measured;
use crate::cmd::select::OBJECTS_WALKS;
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
}

/// Runs `cmd` on the objects `ids` and gives the id of what it makes of them.
fn make(s: &mut Session, cmd: &str, ids: &[NodeId]) -> NodeId {
    id_of(&s.execute(cmd, &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap())
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[track_caller]
fn assert_length(s: &Session, want: f64, why: &str) {
    let length = s.selection_path_length().unwrap();
    assert!((length - want).abs() < 1e-3, "{why}: {length}, not {want}");
}

/// Runs `object.setLength` with `p`, which it refuses for a reason that has `why` in it, leaving
/// the document, the selection and the undo history as they were.
#[track_caller]
fn refuses(s: &mut Session, p: &Value, why: &str) {
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.doc().unwrap().selection.clone(), undo_steps(s));
    let before = state(s);
    let error = s.execute("object.setLength", p).unwrap_err().to_string();
    assert!(error.contains(why), "{p}: {error}");
    assert!(state(s) == before, "{p} changed the document, the selection or the undo history");
}

#[test]
fn a_path_scales_to_the_length_about_the_point_given() {
    let mut s = session();
    let r = rect(&mut s, 100.0, 100.0, 60.0, 40.0);
    let steps = undo_steps(&s);
    let reply = s.execute("object.setLength", &json!({"length": 500, "origin": [100, 100]})).unwrap();
    assert_eq!(reply["ids"], json!([r.0]));
    assert!((reply["length"].as_f64().unwrap() - 500.0).abs() < 1e-6, "{reply}");
    let b = bounds(&s, r);
    assert!((b.x0 - 100.0).abs() < 1e-9 && (b.y0 - 100.0).abs() < 1e-9 && (b.x1 - 250.0).abs() < 1e-9 && (b.y1 - 200.0).abs() < 1e-9, "{b:?}");
    assert_eq!(undo_steps(&s), steps + 1);
    // Without a point, the center of the bounding box stays.
    s.execute("object.setLength", &json!({"length": 250})).unwrap();
    let small = bounds(&s, r);
    assert!((small.width() - 75.0).abs() < 1e-9 && small.center().distance(b.center()) < 1e-9, "{small:?}");
}

/// The length is Document Info's for the selection, whatever holds the paths and whether they show,
/// and the typed length is that total.
#[test]
fn the_length_is_the_total_document_info_lists() {
    let mut s = session();
    let ring = [rect(&mut s, 0.0, 0.0, 40.0, 40.0), rect(&mut s, 10.0, 10.0, 10.0, 10.0)];
    let compound = make(&mut s, "object.compoundPath.make", &ring);
    let (hidden, locked, guide) = (rect(&mut s, 50.0, 0.0, 10.0, 20.0), rect(&mut s, 70.0, 0.0, 20.0, 20.0), rect(&mut s, 0.0, 50.0, 90.0, 90.0));
    let group = make(&mut s, "object.group", &[compound, hidden, locked, guide]);
    let open = id_of(&s.execute("path.create", &json!({"anchors": [{"x": 200, "y": 0}, {"x": 230, "y": 40}]})).unwrap());
    let text = id_of(&s.execute("text.create", &json!({"x": 300, "y": 40, "text": "Hi"})).unwrap());
    s.edit("Fixture", |d, _| {
        d.node_mut(hidden).unwrap().visible = false;
        d.node_mut(locked).unwrap().locked = true;
        if let NodeKind::Path { guide, .. } = &mut d.node_mut(guide).unwrap().kind {
            *guide = true;
        }
        Ok(())
    })
    .unwrap();
    // The ring is 160 + 40, the hidden and the locked rectangles 60 + 80 and the line 50.
    for (ids, want) in [(vec![group], 340.0), (vec![compound], 200.0), (vec![group, open, text], 390.0), (vec![open], 50.0)] {
        select(&mut s, &ids);
        assert_length(&s, want, "the paths selected");
        let info = s.execute("document.info", &json!({"selectionOnly": true})).unwrap();
        assert!((info["pathLength"].as_f64().unwrap() - want).abs() < 1e-6, "{ids:?}: Document Info lists {}", info["pathLength"]);
    }
    select(&mut s, &[group, open]);
    let reply = s.execute("object.setLength", &json!({"length": 780})).unwrap();
    assert!((reply["length"].as_f64().unwrap() - 780.0).abs() < 1e-3, "{reply}");
    for (id, width) in [(compound, 80.0), (hidden, 20.0), (locked, 40.0), (guide, 180.0), (open, 60.0)] {
        assert!((bounds(&s, id).width() - width).abs() < 1e-6, "{id:?} doubles with the selection: {:?}", bounds(&s, id));
    }
}

/// A path selected inside a compound path or a group is measured and scaled on its own.
#[test]
fn a_selected_member_changes_alone() {
    for holder in ["object.compoundPath.make", "object.group"] {
        let mut s = session();
        let (outer, inner) = (rect(&mut s, 0.0, 0.0, 40.0, 40.0), rect(&mut s, 10.0, 10.0, 10.0, 10.0));
        make(&mut s, holder, &[outer, inner]);
        select(&mut s, &[inner]);
        assert_length(&s, 40.0, holder);
        s.execute("object.setLength", &json!({"length": 60})).unwrap();
        assert_length(&s, 60.0, holder);
        assert_eq!(bounds(&s, outer), Rect::new(0.0, 0.0, 40.0, 40.0), "{holder}: the other path stays");
        assert_eq!(bounds(&s, inner), Rect::new(7.5, 7.5, 22.5, 22.5), "{holder}");
    }
}

/// Only some anchors or segments of a path selected: no length, and the command says why. With all
/// of them selected the path is selected whole.
#[test]
fn a_part_of_a_path_has_no_length_to_set() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 40.0, 40.0);
    let corners = [(0, 0), (0, 1), (0, 2), (0, 3)];
    let pick = |s: &mut Session, anchors: &[(usize, usize)], segments: &[(usize, usize)]| {
        s.select(|_, sel| {
            sel.set([r]);
            sel.anchors.insert(r, anchors.iter().copied().collect());
            if !segments.is_empty() {
                sel.segments.insert(r, segments.iter().copied().collect());
            }
        })
        .unwrap();
    };
    for (anchors, segments) in [(&corners[..2], &corners[..0]), (&corners[..2], &corners[..1]), (&corners[..], &corners[..3])] {
        pick(&mut s, anchors, segments);
        assert!(s.selection_path_length().unwrap_err().contains("only some points"), "{anchors:?} {segments:?}");
        refuses(&mut s, &json!({"length": 80}), "only some points");
        refuses(&mut s, &json!({"length": 80, "copy": true}), "only some points");
    }
    for segments in [&corners[..0], &corners[..]] {
        pick(&mut s, &corners, segments);
        assert_length(&s, 160.0, "every anchor selected");
        s.execute("object.setLength", &json!({"length": 80})).unwrap();
        assert_eq!(bounds(&s, r), Rect::new(10.0, 10.0, 30.0, 30.0), "{segments:?}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

#[test]
fn a_connector_with_all_anchors_picked_scales_with_its_bindings() {
    let mut s = session();
    let left = rect(&mut s, 10.0, 10.0, 20.0, 20.0);
    let right = rect(&mut s, 90.0, 10.0, 20.0, 20.0);
    let start = json!({"object": left.0, "port": "right"});
    let end = json!({"object": right.0, "port": "left"});
    let wire = id_of(&s.execute("connector.create", &json!({"start": start, "end": end, "route": "straight"})).unwrap());
    s.select(|doc, sel| {
        sel.set([left, right, wire]);
        let path = doc.node(wire).unwrap().path_data().unwrap();
        sel.anchors.insert(wire, path.anchors().map(|(si, ai, _)| (si, ai)).collect());
    })
    .unwrap();

    let before = s.doc().unwrap().selection.clone();
    let wanted = s.selection_path_length().unwrap() * 2.0;
    let beyond_canvas = s.doc().unwrap().doc.coord_limit() * 100.0;
    refuses(&mut s, &json!({"length": beyond_canvas, "origin": [0, 0]}), "found no scale");
    assert!(s.doc().unwrap().selection == before, "a refusal leaves the picked points");
    s.execute("object.setLength", &json!({"length": wanted, "origin": [0, 0]})).unwrap();
    assert_length(&s, wanted, "the shapes and their connector");
    let info = s.execute("connector.get", &json!({"id": wire.0})).unwrap();
    assert_eq!((&info["start"], &info["end"]), (&start, &end));
    assert!(s.doc().unwrap().selection.anchors.is_empty(), "the objects are selected whole");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_length(&s, wanted / 2.0, "after undo");
    assert_eq!(s.doc().unwrap().selection.anchors, before.anchors, "undo brings the picked points back");
}

/// With Scale Corners off the absolute radii stay while the outline reaches the requested length
/// within tolerance. With it on, the radii grow as the outline does.
#[test]
fn rounded_corners_that_keep_their_radius_still_reach_the_length() {
    let radius = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).unwrap().live_shape() {
        Some(LiveShape::Rectangle { radii, .. }) => radii[0],
        other => panic!("not a live rectangle: {other:?}"),
    };
    for corners in [false, true] {
        let mut s = session();
        let r = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
        s.execute("object.setLiveShape", &json!({"radius": 20})).unwrap();
        let current = s.selection_path_length().unwrap();
        for wanted in [1000.0, 300.0] {
            s.execute("object.setLength", &json!({"length": wanted, "corners": corners})).unwrap();
            assert_length(&s, wanted, "the outline");
            let want = if corners { 20.0 * wanted / current } else { 20.0 };
            assert!((radius(&s, r) - want).abs() < 1e-3, "corners {corners}: {} at {wanted}", radius(&s, r));
        }
    }
}

/// Edges on the pixel grid allow only some lengths: those are reached, and another is refused
/// instead of given as the nearest one.
#[test]
fn edges_on_the_pixel_grid_reach_only_the_lengths_they_allow() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    refuses(&mut s, &json!({"length": 42, "origin": [0, 0]}), "found no scale that gives the selected paths that length");
    s.execute("object.setLength", &json!({"length": 60, "origin": [0, 0]})).unwrap();
    assert_eq!((bounds(&s, r).width(), bounds(&s, r).height()), (15.0, 15.0));
}

/// Snapped edges can make the outline shorter at a larger scale: 4/3 of the first rectangle draws
/// 10 pt around, and only a larger scale draws the 8 pt asked for. The second one draws 8 pt around
/// just below half its size and 12 pt at half, and 10 pt only in narrow ranges of scales farther off.
#[test]
fn a_length_past_a_jump_of_the_pixel_grid_is_found() {
    for ((x, y, w, h), length) in [((1.0, 0.0, 1.0, 2.0), 8.0), ((0.0, 8.0, 3.0, 7.0), 10.0)] {
        let mut s = session();
        let r = rect(&mut s, x, y, w, h);
        // The edges of an unstroked path snap to whole points.
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
        s.execute("object.setLength", &json!({"length": length, "origin": [0, 0]})).unwrap();
        let b = bounds(&s, r);
        assert_eq!(2.0 * (b.width() + b.height()), length, "{b:?}");
        assert_eq!([b.x0, b.y0, b.x1, b.y1].map(f64::fract), [0.0; 4], "the edges stay on the grid: {b:?}");
    }
}

#[test]
fn a_mixed_selection_reaches_a_length_farther_past_the_first_jump() {
    let mut s = session();
    let aligned = rect(&mut s, 45.0, 98.0, 4.0, 4.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let unaligned = rect(&mut s, 0.0, 0.0, 2.0, 2.0);
    select(&mut s, &[aligned, unaligned]);
    s.execute("object.setLength", &json!({"length": 19.4, "origin": [0, 0]})).unwrap();
    assert_length(&s, 19.4, "the mixed selection past the first jump");
}

#[test]
fn a_compound_member_snaps_back_inside_the_drawing_area() {
    let mut s = session();
    let limit = s.doc().unwrap().doc.coord_limit();
    let member = rect(&mut s, limit - 10.0, 0.0, 10.0, 1.0);
    let other = rect(&mut s, 0.0, 0.0, 2.0, 2.0);
    make(&mut s, "object.compoundPath.make", &[member, other]);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    select(&mut s, &[member]);
    s.execute("object.setLength", &json!({"length": 24, "origin": [limit - 1.0, 0]})).unwrap();
    assert_length(&s, 24.0, "the snapped compound member");
    assert_eq!(bounds(&s, member).x1, limit);
}

#[test]
fn a_mixed_selection_reaches_a_length_between_pixel_grid_crossings() {
    let mut s = session();
    let aligned = rect(&mut s, 0.0, 1.0, 2.0, 5.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let unaligned = rect(&mut s, 0.0, 0.0, 5.0, 5.0);
    select(&mut s, &[aligned, unaligned]);
    s.execute("object.setLength", &json!({"length": 16.3, "origin": [0, 0]})).unwrap();
    assert_length(&s, 16.3, "the mixed selection");
    let b = bounds(&s, aligned);
    assert!([b.x0, b.y0, b.x1, b.y1].into_iter().all(|v| (v - v.round()).abs() < 1e-9), "the edges stay on the grid: {b:?}");
}

#[test]
fn a_scaled_stroke_reaches_a_length_between_pixel_grid_crossings() {
    let mut s = session();
    rect(&mut s, 0.5, 0.5, 1.0, 2.0);
    s.execute("paint.setStroke", &json!({"color": "#000000", "width": 1})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("object.setLength", &json!({"length": 20, "origin": [0, 1], "strokes": true})).unwrap();
    assert_length(&s, 20.0, "the pixel-aligned rectangle with a scaled stroke");
}

#[test]
fn a_huge_length_for_a_pixel_aligned_path_is_refused() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    refuses(&mut s, &json!({"length": 1e300, "origin": [0, 0]}), "found no scale that gives the selected paths that length");
}

/// The first scale tried has the length and leaves the drawing area; a smaller one has it as well.
#[test]
fn a_scale_that_keeps_the_art_in_the_drawing_area_is_used() {
    let mut s = session();
    let limit = s.doc().unwrap().doc.coord_limit();
    let r = rect(&mut s, limit - 4.0, 0.0, 2.0, 1.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    s.execute("object.setLength", &json!({"length": 8, "origin": [limit - 14.0, 1]})).unwrap();
    let b = bounds(&s, r);
    assert_eq!(2.0 * (b.width() + b.height()), 8.0, "{b:?}");
    assert!(b.x1 <= limit, "{b:?}");
}

#[test]
fn a_scale_that_keeps_the_selected_ruler_guide_inside_the_drawing_area_is_used() {
    let mut s = session();
    let limit = s.doc().unwrap().doc.coord_limit();
    let pos = limit / 1.09;
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let guide = s.execute("guide.add", &json!({"vertical": true, "pos": pos})).unwrap();
    s.execute("guide.select", &json!({"indexes": [guide["index"]], "toggle": true})).unwrap();
    s.execute("object.setLength", &json!({"length": 44, "origin": [0, 0]})).unwrap();
    assert_length(&s, 44.0, "the snapped square");
    let moved = s.doc().unwrap().doc.ruler_guides()[0].pos;
    assert!(moved > pos && moved <= limit, "{moved} with limit {limit}");
}

#[test]
fn the_default_origin_includes_the_selected_ruler_guide() {
    let mut s = session();
    let r = rect(&mut s, 20.0, 20.0, 10.0, 10.0);
    let guide = s.execute("guide.add", &json!({"vertical": true, "pos": 100})).unwrap();
    s.execute("guide.select", &json!({"indexes": [guide["index"]], "toggle": true})).unwrap();
    s.execute("object.setLength", &json!({"length": 80})).unwrap();
    assert_length(&s, 80.0, "the rectangle");
    assert!((bounds(&s, r).x0 - (-20.0)).abs() < 1e-6);
    assert!((s.doc().unwrap().doc.ruler_guides()[0].pos - 140.0).abs() < 1e-6);
}

#[test]
fn strokes_scale_when_asked() {
    for strokes in [false, true] {
        let mut s = session();
        let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
        let width = |s: &Session| s.doc().unwrap().doc.node(r).unwrap().appearance.stroke_width();
        let before = width(&s);
        s.execute("object.setLength", &json!({"length": 80, "strokes": strokes})).unwrap();
        assert_eq!(width(&s), if strokes { 2.0 * before } else { before });
    }
}

#[test]
fn a_copy_gets_the_length_and_the_original_stays() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    // The length it has already still makes a copy.
    for wanted in [80.0, 40.0] {
        select(&mut s, &[r]);
        let steps = undo_steps(&s);
        let reply = s.execute("object.setLength", &json!({"length": wanted, "copy": true})).unwrap();
        assert_eq!(undo_steps(&s), steps + 1);
        let copy = NodeId(reply["ids"][0].as_u64().unwrap());
        assert_ne!(copy, r);
        assert_eq!(bounds(&s, r), Rect::new(0.0, 0.0, 10.0, 10.0));
        assert_eq!(bounds(&s, copy).width(), wanted / 4.0);
    }
}

#[test]
fn the_reply_measures_scaled_art_on_a_locked_artboard() {
    for copy in [false, true] {
        let mut s = session();
        s.execute("artboard.new", &json!({"x": 1000, "y": 0, "width": 100, "height": 100})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
        let r = rect(&mut s, 505.0, 10.0, 10.0, 10.0);
        let reply = s.execute("object.setLength", &json!({"length": 80, "origin": [0, 0], "copy": copy})).unwrap();
        let scaled = NodeId(reply["ids"][0].as_u64().unwrap());
        assert_eq!(scaled != r, copy);
        assert_eq!(reply["length"].as_f64(), Some(80.0));
        assert_eq!(bounds(&s, scaled), Rect::new(1010.0, 20.0, 1030.0, 40.0));
        if copy {
            assert_eq!(bounds(&s, r), Rect::new(505.0, 10.0, 515.0, 20.0));
        } else {
            assert!(!s.doc().unwrap().selection.objects.contains(&r));
        }
    }
}

#[test]
fn the_length_a_path_has_already_adds_no_undo_step() {
    let mut s = session();
    let r = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    let (before, steps) = (s.doc().unwrap().doc.clone(), undo_steps(&s));
    let reply = s.execute("object.setLength", &json!({"length": 40})).unwrap();
    assert_eq!(reply, json!({"ids": [r.0], "length": 40.0}));
    assert_eq!((undo_steps(&s), &s.doc().unwrap().doc), (steps, &before));
}

#[test]
fn a_small_length_change_on_a_large_path_adds_an_undo_step() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 100_000.0, 100_000.0);
    assert_length(&s, 400_000.0, "the starting perimeter");
    let steps = undo_steps(&s);
    s.execute("object.setLength", &json!({"length": 400_000.25})).unwrap();
    assert_length(&s, 400_000.25, "the scaled perimeter");
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn a_bad_value_is_refused_and_changes_nothing() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    for (p, why) in [
        (json!({}), "missing number `length`"),
        (json!({"length": "80"}), "`length` must be a number"),
        (json!({"length": 0}), "0.01 pt or more"),
        (json!({"length": -40}), "0.01 pt or more"),
        (json!({"length": 0.001}), "0.01 pt or more"),
        (json!({"length": 1e300}), "found no scale that gives the selected paths that length"),
        (json!({"length": 80, "strokes": "false"}), "`strokes` must be true or false"),
        (json!({"length": 80, "copy": 1}), "`copy` must be true or false"),
        (json!({"length": 80, "origin": [1]}), "origin must be [x, y]"),
        (json!({"length": 80, "objects": false}), "objects"),
    ] {
        refuses(&mut s, &p, why);
    }
}

#[test]
fn replay_refuses_transform_switches_that_set_length_does_not_take() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    for key in ["objects", "typeAreas"] {
        let error = s.replay("object.setLength", &json!({"length": 80, (key): true})).unwrap_err();
        assert!(error.to_string().contains(&format!("unknown parameter `{key}`")), "{error}");
    }
}

#[test]
fn a_selection_without_a_path_has_no_length() {
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.selection_path_length(), Err("nothing selected".into()));
    refuses(&mut s, &json!({"length": 80}), "nothing selected");
    s.execute("text.create", &json!({"x": 30, "y": 40, "text": "Hi"})).unwrap();
    assert!(s.selection_path_length().unwrap_err().contains("no path"));
    refuses(&mut s, &json!({"length": 80}), "no path");
    assert_eq!(Session::new().selection_path_length(), Err("no document open".into()));
}

/// The paths are measured once for a document version and selection, and again after either changes.
#[test]
fn the_length_is_measured_once_for_each_document_and_selection() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 20.0, 0.0, 20.0, 20.0));
    let before = lengths_measured();
    for _ in 0..5 {
        assert_length(&s, 80.0, "the second rectangle");
    }
    assert_eq!(lengths_measured() - before, 1);
    select(&mut s, &[a, b]);
    assert_length(&s, 120.0, "both");
    s.select(|_, sel| {
        sel.anchors.insert(a, [(0, 0)].into_iter().collect());
    })
    .unwrap();
    for _ in 0..2 {
        assert!(s.selection_path_length().is_err(), "an anchor of the first");
    }
    assert_eq!(lengths_measured() - before, 3, "a new selection and picked anchors are each measured once");
    select(&mut s, &[b]);
    assert_length(&s, 80.0, "before an edit");
    let before = lengths_measured();
    s.execute("object.scale", &json!({"sx": 50})).unwrap();
    assert_length(&s, 40.0, "after an edit");
    assert_eq!(lengths_measured() - before, 1);
    // A segment stays picked only while its path has picked anchors, so every anchor is picked first.
    s.select(|_, sel| {
        sel.anchors.insert(b, (0..4).map(|anchor| (0, anchor)).collect());
    })
    .unwrap();
    assert_length(&s, 40.0, "every anchor picked");
    assert_eq!(lengths_measured() - before, 2);
    s.select(|_, sel| {
        sel.segments.insert(b, [(0, 0)].into_iter().collect());
    })
    .unwrap();
    let refused = s.selection_path_length();
    assert!(refused.as_ref().is_err_and(|why| why.contains("only some points")), "{refused:?}");
    assert_eq!(lengths_measured() - before, 3, "a picked segment alone is a new selection");
    assert_eq!(s.selection_path_length(), refused);
    assert_eq!(lengths_measured() - before, 3, "the refusal is kept");
}

/// A view without snapping, so a drag lands where the pointer goes.
fn no_snapping() -> ViewInfo {
    ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() }
}

/// A 100 by 100 pt square at (100, 100), selected, and a press of `tool` at `at` that enters the length 1000 for it:
/// the square then reaches (350, 350), and the canvas still showed it ending at (200, 200). `others` are drawn first.
fn press_entering_a_length(tool: &str, others: &[[f64; 4]], at: (f64, f64)) -> (Session, NodeId, Vec<NodeId>) {
    let mut s = session();
    let others = others.iter().map(|&[x, y, w, h]| rect(&mut s, x, y, w, h)).collect();
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.select_tool(tool, no_snapping()).unwrap();
    let steps = undo_steps(&s);
    let shown = s.shown_document();
    s.execute("object.setLength", &json!({"length": 1000, "origin": [100, 100]})).unwrap();
    s.set_press_shown(shown);
    s.pointer(&PointerEvent::new(PointerKind::Down, at.0, at.1), no_snapping()).unwrap();
    assert_eq!(undo_steps(&s), steps + 1, "the length is entered in a step of its own");
    (s, square, others)
}

fn drag_and_release(s: &mut Session, x: f64, y: f64) {
    for kind in [PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, x, y), no_snapping()).unwrap();
    }
}

#[track_caller]
fn assert_bounds(s: &Session, id: NodeId, want: [f64; 4], why: &str) {
    let b = bounds(s, id);
    let got = [b.x0, b.y0, b.x1, b.y1];
    assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-3), "{why}: {got:?}, not {want:?}");
}

/// The press selects the object it was aimed at, where the resized square's rotate zone or the square itself lies now,
/// and drags that object.
#[test]
fn a_press_that_enters_a_length_selects_what_was_shown_under_it() {
    let others = [[351.0, 351.0, 50.0, 50.0], [250.0, 250.0, 60.0, 60.0]];
    for tool in ["selection", "directSelection", "groupSelection"] {
        for (i, at, moved) in [(0, (358.0, 358.0), [371.0, 361.0, 421.0, 411.0]), (1, (280.0, 280.0), [270.0, 260.0, 330.0, 320.0])] {
            let (mut s, square, ids) = press_entering_a_length(tool, &others, at);
            let steps = undo_steps(&s);
            assert_eq!(s.doc().unwrap().selection.objects, [ids[i]], "{tool} at {at:?}");
            drag_and_release(&mut s, at.0 + 20.0, at.1 + 10.0);
            assert_bounds(&s, ids[i], moved, tool);
            assert_bounds(&s, square, [100.0, 100.0, 350.0, 350.0], tool);
            assert_eq!(undo_steps(&s), steps + 1, "{tool} at {at:?}");
        }
    }
}

/// A Magic Wand press on art that the resized square covers now selects that art.
#[test]
fn a_magic_wand_press_that_enters_a_length_picks_what_was_shown_under_it() {
    let mut s = session();
    let other = rect(&mut s, 250.0, 250.0, 60.0, 60.0);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.select_tool("magicWand", no_snapping()).unwrap();
    let shown = s.shown_document();
    s.execute("object.setLength", &json!({"length": 1000, "origin": [100, 100]})).unwrap();
    s.set_press_shown(shown);
    s.pointer(&PointerEvent::new(PointerKind::Down, 280.0, 280.0), no_snapping()).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, [other], "not the resized square, {square:?}");
}

/// The press takes the handle, the rotate zone or the art where the canvas showed it, and the drag works on the square
/// at its new size.
#[test]
fn a_press_that_enters_a_length_drags_the_resized_art_by_what_was_shown_under_it() {
    // A square turned by 45 degrees about (225, 225), the center it has now.
    let half = 125.0 * std::f64::consts::SQRT_2;
    let turned = [225.0 - half, 225.0 - half, 225.0 + half, 225.0 + half];
    for (tool, at, to, want) in [
        ("selection", (200.0, 200.0), (215.0, 210.0), [100.0, 100.0, 365.0, 360.0]),
        ("freeTransform", (200.0, 200.0), (215.0, 210.0), [100.0, 100.0, 365.0, 360.0]),
        // Just outside the corner, which lies 150 pt right of and below where it was shown: from (358, 358) now.
        ("selection", (208.0, 208.0), (208.0, 75.0), turned),
        ("freeTransform", (208.0, 208.0), (208.0, 75.0), turned),
        ("selection", (208.0, 160.0), (208.0, 180.0), [100.0, 100.0, 350.0, 370.0]),
        ("selection", (150.0, 150.0), (180.0, 170.0), [130.0, 120.0, 380.0, 370.0]),
        ("directSelection", (200.0, 200.0), (210.0, 200.0), [110.0, 100.0, 360.0, 350.0]),
    ] {
        let (mut s, square, _) = press_entering_a_length(tool, &[], at);
        let steps = undo_steps(&s);
        drag_and_release(&mut s, to.0, to.1);
        assert_bounds(&s, square, want, &format!("{tool} at {at:?}"));
        assert_eq!(undo_steps(&s), steps + 1, "{tool} at {at:?}");
    }
}

/// Scales the selection to 2.5 times its length about (100, 100) and presses `at` on the art as it was shown before.
fn scale_and_press(s: &mut Session, at: Point) {
    scale_and_press_with(s, at, Default::default());
}

/// [`scale_and_press`] with `mods` held.
fn scale_and_press_with(s: &mut Session, at: Point, mods: vectorcraft_tools::Mods) {
    let shown = s.shown_document();
    let length = s.selection_path_length().unwrap() * 2.5;
    s.execute("object.setLength", &json!({"length": length, "origin": [100, 100]})).unwrap();
    s.set_press_shown(shown);
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(mods), no_snapping()).unwrap();
}

fn live(s: &Session, id: NodeId) -> LiveShape {
    let NodeKind::Path { live: Some(live), .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a live shape") };
    (**live).clone()
}

/// A corner widget pressed where it was shown rounds the resized corner by the pointer's travel, past the 50 pt that
/// fit the square before.
#[test]
fn a_corner_widget_pressed_as_a_length_is_entered_rounds_the_resized_square() {
    for tool in ["selection", "directSelection"] {
        let mut s = session();
        let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        s.select_tool(tool, no_snapping()).unwrap();
        scale_and_press(&mut s, Point::new(190.0, 190.0));
        drag_and_release(&mut s, 110.0, 110.0);
        let LiveShape::Rectangle { radii, .. } = live(&s, square) else { panic!("a live rectangle") };
        assert_eq!(radii.iter().filter(|r| (*r - 80.0).abs() < 1e-3).count(), 4, "{tool}: {radii:?}");
    }
}

/// A click on a corner widget still selects that corner when the entered length leaves the square too small to show its
/// widgets.
#[test]
fn a_corner_widget_clicked_as_a_short_length_is_entered_selects_its_corner() {
    let mut s = session();
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.select_tool("directSelection", no_snapping()).unwrap();
    let shown = s.shown_document();
    s.execute("object.setLength", &json!({"length": 4, "origin": [100, 100]})).unwrap();
    s.set_press_shown(shown);
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 190.0, 190.0), no_snapping()).unwrap();
    }
    let picked = s.doc().unwrap().selection.partial(square).cloned();
    assert_eq!(picked.map(|anchors| anchors.len()), Some(1), "the corner under the click alone");
    assert_bounds(&s, square, [100.0, 100.0, 101.0, 101.0], "the click");
}

/// A Shift-click on one of a path's picked anchors deselects that anchor alone, with other art selected too.
#[test]
fn an_anchor_shift_clicked_as_a_length_is_entered_leaves_the_picked_ones() {
    let mut s = session();
    let other = rect(&mut s, 400.0, 400.0, 20.0, 20.0);
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.select(|_, sel| {
        sel.set([other, square]);
        sel.anchors.insert(square, (0..4).map(|anchor| (0, anchor)).collect());
    })
    .unwrap();
    s.select_tool("directSelection", no_snapping()).unwrap();
    scale_and_press_with(&mut s, Point::new(200.0, 200.0), vectorcraft_tools::Mods { shift: true, ..Default::default() });
    let selection = &s.doc().unwrap().selection;
    assert_eq!(selection.partial(square).map(|picks| picks.len()), Some(3), "every anchor but the one clicked");
    assert!(selection.contains(other));
}

/// A Shift-click on one of a path's picked segments deselects that segment alone.
#[test]
fn a_segment_shift_clicked_as_a_length_is_entered_leaves_the_picked_ones() {
    let mut s = session();
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("select.segments", &json!({"id": square.0, "segments": [[0, 0], [0, 1], [0, 2], [0, 3]]})).unwrap();
    s.select_tool("directSelection", no_snapping()).unwrap();
    scale_and_press_with(&mut s, Point::new(150.0, 200.0), vectorcraft_tools::Mods { shift: true, ..Default::default() });
    let picked = s.doc().unwrap().selection.segments.get(&square).map(|segments| segments.len());
    assert_eq!(picked, Some(3), "every segment but the one clicked");
}

/// A Shift-click on a segment of a path whose anchors are all picked keeps them picked and picks the segment, as it does
/// without a length to enter. Without the shown picks put back, only the segment's two ends stay picked.
#[test]
fn a_segment_shift_clicked_as_a_length_is_entered_keeps_the_picked_anchors() {
    let picks = |entering: bool| {
        let mut s = session();
        let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        s.select(|_, sel| {
            sel.anchors.insert(square, (0..4).map(|anchor| (0, anchor)).collect());
        })
        .unwrap();
        s.select_tool("directSelection", no_snapping()).unwrap();
        let (at, mods) = (Point::new(150.0, 200.0), vectorcraft_tools::Mods { shift: true, ..Default::default() });
        if entering {
            scale_and_press_with(&mut s, at, mods);
        } else {
            s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(mods), no_snapping()).unwrap();
        }
        let selection = &s.doc().unwrap().selection;
        (selection.partial(square).map(|anchors| anchors.len()), selection.segments.get(&square).map(|segments| segments.len()))
    };
    assert_eq!(picks(false), (Some(4), Some(1)));
    assert_eq!(picks(true), picks(false), "the anchors picked on the square as it was shown");
}

/// A Shift-click or a Shift-marquee keeps the points and segments picked on every other path, as it does without a
/// length to enter. Without the shown picks put back, those paths stay selected as whole objects.
#[test]
fn a_shift_click_as_a_length_is_entered_keeps_the_picks_on_the_other_paths() {
    let picks = |entering: bool, tool: &str, at: (f64, f64), to: (f64, f64)| {
        let mut s = session();
        let third = rect(&mut s, 400.0, 400.0, 20.0, 20.0);
        let (first, second) = (rect(&mut s, 100.0, 100.0, 100.0, 100.0), rect(&mut s, 300.0, 100.0, 100.0, 100.0));
        s.select(|_, sel| {
            sel.set([first, second]);
            for id in [first, second] {
                sel.anchors.insert(id, (0..4).map(|anchor| (0, anchor)).collect());
            }
            sel.segments.insert(second, (0..4).map(|segment| (0, segment)).collect());
        })
        .unwrap();
        s.select_tool(tool, no_snapping()).unwrap();
        let mods = vectorcraft_tools::Mods { shift: true, ..Default::default() };
        if entering {
            scale_and_press_with(&mut s, Point::new(at.0, at.1), mods);
        } else {
            s.pointer(&PointerEvent::new(PointerKind::Down, at.0, at.1).with_mods(mods), no_snapping()).unwrap();
        }
        if to != at {
            s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1).with_mods(mods), no_snapping()).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1).with_mods(mods), no_snapping()).unwrap();
        let selection = &s.doc().unwrap().selection;
        let of = |id: NodeId| {
            let count = |picked: Option<usize>| picked.unwrap_or(0);
            let anchors = count(selection.partial(id).map(|anchors| anchors.len()));
            (selection.contains(id), anchors, count(selection.segments.get(&id).map(|segments| segments.len())))
        };
        [of(first), of(second), of(third)]
    };
    let (first, second) = ((true, 4, 0), (true, 4, 4));
    for (tool, at, to, want) in [
        ("directSelection", (200.0, 200.0), (200.0, 200.0), [(true, 3, 0), second, (false, 0, 0)]),
        ("directSelection", (400.0, 400.0), (400.0, 400.0), [first, second, (true, 1, 0)]),
        ("directSelection", (380.0, 380.0), (440.0, 440.0), [first, second, (true, 0, 0)]),
        ("groupSelection", (330.0, 170.0), (330.0, 170.0), [first, (false, 0, 0), (false, 0, 0)]),
        ("selection", (330.0, 170.0), (330.0, 170.0), [first, (false, 0, 0), (false, 0, 0)]),
        ("selection", (415.0, 405.0), (415.0, 405.0), [first, second, (true, 0, 0)]),
    ] {
        assert_eq!(picks(false, tool, at, to), want, "{tool} at {at:?} with no length to enter");
        assert_eq!(picks(true, tool, at, to), want, "{tool} at {at:?} as a length is entered");
    }
}

/// Putting the shown picks back takes one selection change and the same walks over the selected objects for 2 paths and
/// for 40, each with all its points and segments picked. A selection change for each path's segments needs more for 40.
#[test]
fn the_shown_picks_come_back_in_one_selection_change_however_many_paths_have_them() {
    let work = |paths: usize| {
        let mut s = session();
        let third = rect(&mut s, 700.0, 500.0, 20.0, 20.0);
        let picked: Vec<NodeId> =
            (0..paths).map(|i| rect(&mut s, 100.0 + (i % 10) as f64 * 40.0, 100.0 + (i / 10) as f64 * 40.0, 20.0, 20.0)).collect();
        s.select(|_, sel| {
            sel.set(picked.iter().copied());
            for id in &picked {
                sel.anchors.insert(*id, (0..4).map(|anchor| (0, anchor)).collect());
                sel.segments.insert(*id, (0..4).map(|segment| (0, segment)).collect());
            }
        })
        .unwrap();
        s.select_tool("directSelection", no_snapping()).unwrap();
        let shown = s.shown_document();
        let length = s.selection_path_length().unwrap() * 1.5;
        s.execute("object.setLength", &json!({"length": length, "origin": [100, 100]})).unwrap();
        s.set_press_shown(shown);
        let before = (s.doc().unwrap().selections, OBJECTS_WALKS.get());
        let mods = vectorcraft_tools::Mods { shift: true, ..Default::default() };
        s.pointer(&PointerEvent::new(PointerKind::Down, 700.0, 500.0).with_mods(mods), no_snapping()).unwrap();
        let selection = &s.doc().unwrap().selection;
        assert_eq!(selection.partial(third).map(|anchors| anchors.len()), Some(1), "{paths} paths: the anchor clicked");
        assert_eq!(selection.segments.len(), paths);
        assert_eq!(selection.segments.values().map(|segments| segments.len()).sum::<usize>(), paths * 4);
        (s.doc().unwrap().selections - before.0, OBJECTS_WALKS.get() - before.1)
    };
    assert_eq!(work(40), work(2), "selection changes and walks over the selected objects");
}

/// A click without modifiers on one of several picked anchors makes it the key anchor, or cancels the key when it is
/// that already, and a Shift-click elsewhere keeps the key anchor. The other picks stay, as without a length to enter.
#[test]
fn a_click_on_a_picked_anchor_as_a_length_is_entered_keeps_the_picks_and_sets_the_key_anchor() {
    let after = |entering: bool, key: Option<(usize, usize)>, at: (f64, f64), shift: bool| {
        let mut s = session();
        rect(&mut s, 400.0, 400.0, 20.0, 20.0);
        let (first, second) = (rect(&mut s, 100.0, 100.0, 100.0, 100.0), rect(&mut s, 300.0, 100.0, 100.0, 100.0));
        s.select(|_, sel| {
            sel.set([first, second]);
            for id in [first, second] {
                sel.anchors.insert(id, (0..4).map(|anchor| (0, anchor)).collect());
            }
            sel.key_anchor = key.map(|anchor| (first, anchor));
        })
        .unwrap();
        s.select_tool("directSelection", no_snapping()).unwrap();
        let mods = vectorcraft_tools::Mods { shift, ..Default::default() };
        if entering {
            scale_and_press_with(&mut s, Point::new(at.0, at.1), mods);
        } else {
            s.pointer(&PointerEvent::new(PointerKind::Down, at.0, at.1).with_mods(mods), no_snapping()).unwrap();
        }
        s.pointer(&PointerEvent::new(PointerKind::Up, at.0, at.1).with_mods(mods), no_snapping()).unwrap();
        let selection = &s.doc().unwrap().selection;
        let count = |id: NodeId| selection.partial(id).map(|anchors| anchors.len());
        assert_eq!((count(first), count(second)), (Some(4), Some(4)), "entering {entering}, key {key:?}, {at:?}");
        selection.key_anchor.map(|(id, anchor)| (id == first, anchor))
    };
    let corner = (200.0, 200.0);
    let Some((true, clicked)) = after(false, None, corner, false) else { panic!("the anchor clicked is the key without a length to enter") };
    assert_eq!(after(true, None, corner, false), Some((true, clicked)), "the anchor clicked is the key");
    let other = (0, (clicked.1 + 1) % 4);
    assert_eq!(after(true, Some(other), corner, false), Some((true, clicked)), "the key moves to the anchor clicked");
    assert_eq!(after(false, Some(clicked), corner, false), None);
    assert_eq!(after(true, Some(clicked), corner, false), None, "a click on the key anchor cancels the key");
    let elsewhere = (400.0, 400.0);
    assert_eq!(after(false, Some(clicked), elsewhere, true), Some((true, clicked)));
    assert_eq!(after(true, Some(clicked), elsewhere, true), Some((true, clicked)), "a Shift-click elsewhere keeps the key anchor");
}

/// Magic Wand with Shift on an object of another color, or with Alt, keeps the points and segments picked on the paths
/// that stay selected, as it does without a length to enter.
#[test]
fn magic_wand_as_a_length_is_entered_keeps_the_picks_on_the_paths_that_stay_selected() {
    let picks = |entering: bool, mods: vectorcraft_tools::Mods| {
        let mut s = session();
        let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        let red = rect(&mut s, 400.0, 400.0, 20.0, 20.0);
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let selected = if mods.alt { vec![square, red] } else { vec![square] };
        s.select(|_, sel| {
            sel.set(selected);
            sel.anchors.insert(square, (0..4).map(|anchor| (0, anchor)).collect());
            sel.segments.insert(square, (0..4).map(|segment| (0, segment)).collect());
        })
        .unwrap();
        s.select_tool("magicWand", no_snapping()).unwrap();
        if entering {
            scale_and_press_with(&mut s, Point::new(410.0, 410.0), mods);
        } else {
            s.pointer(&PointerEvent::new(PointerKind::Down, 410.0, 410.0).with_mods(mods), no_snapping()).unwrap();
        }
        let selection = &s.doc().unwrap().selection;
        let count = |picked: Option<usize>| picked.unwrap_or(0);
        let anchors = count(selection.partial(square).map(|anchors| anchors.len()));
        let segments = count(selection.segments.get(&square).map(|segments| segments.len()));
        (selection.contains(square), anchors, segments, selection.contains(red))
    };
    for (mods, red) in
        [(vectorcraft_tools::Mods { shift: true, ..Default::default() }, true), (vectorcraft_tools::Mods { alt: true, ..Default::default() }, false)]
    {
        assert_eq!(picks(false, mods), (true, 4, 4, red), "{mods:?} with no length to enter");
        assert_eq!(picks(true, mods), (true, 4, 4, red), "{mods:?} as a length is entered");
    }
}

/// A selection made while a Shift-marquee is held stays as it was made: the points picked before the press do not come
/// back on release.
#[test]
fn a_selection_made_during_a_shift_marquee_keeps_the_shown_picks_away() {
    let mut s = session();
    let third = rect(&mut s, 400.0, 400.0, 20.0, 20.0);
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.select(|_, sel| {
        sel.anchors.insert(square, (0..4).map(|anchor| (0, anchor)).collect());
    })
    .unwrap();
    s.select_tool("directSelection", no_snapping()).unwrap();
    let mods = vectorcraft_tools::Mods { shift: true, ..Default::default() };
    scale_and_press_with(&mut s, Point::new(380.0, 380.0), mods);
    select(&mut s, &[square]);
    for kind in [PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 440.0, 440.0).with_mods(mods), no_snapping()).unwrap();
    }
    let selection = &s.doc().unwrap().selection;
    assert_eq!(selection.objects, [square, third]);
    assert_eq!(selection.partial(square), None, "the square was selected as a whole during the press");
}

/// Shift+Alt on a curved segment straightens it when the press also enters a length.
#[test]
fn a_segment_clicked_with_shift_and_alt_as_a_length_is_entered_becomes_straight() {
    let mut s = session();
    let circle = id_of(&s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap());
    let straight = |s: &Session| {
        let outline = &s.doc().unwrap().doc.node(circle).unwrap().path_data().unwrap().subpaths[0];
        (0..4).filter(|segment| outline.segment_is_line(*segment)).count()
    };
    assert_eq!(straight(&s), 0);
    s.select_tool("directSelection", no_snapping()).unwrap();
    let shown = s.shown_document();
    s.execute("object.setLength", &json!({"length": 1000, "origin": [100, 100]})).unwrap();
    s.set_press_shown(shown);
    // The middle of the lower right quarter as the canvas showed it.
    let at = 150.0 + 50.0 * std::f64::consts::FRAC_1_SQRT_2;
    let mods = vectorcraft_tools::Mods { shift: true, alt: true, ..Default::default() };
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, at, at).with_mods(mods), no_snapping()).unwrap();
    }
    assert_eq!(straight(&s), 1, "the segment under the click");
}

/// A pie widget pressed where it was shown sets the angle from where the resized ellipse has it, plus the pointer's
/// travel.
#[test]
fn a_pie_widget_pressed_as_a_length_is_entered_turns_from_where_it_is_now() {
    let mut s = session();
    let circle = id_of(&s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap());
    s.select_tool("selection", no_snapping()).unwrap();
    let st = s.doc().unwrap();
    let widget = vectorcraft_tools::pie::PieWidget::of(&st.doc, &st.selection, 1.0)[0].at;
    scale_and_press(&mut s, widget);
    // The resized circle is 250 pt wide about (225, 225), so this takes its widget straight above the center.
    drag_and_release(&mut s, 75.0, 25.0);
    let LiveShape::Ellipse { pie, .. } = live(&s, circle) else { panic!("a live ellipse") };
    assert!((pie.0).abs() < 1e-3 && (pie.1 - 90.0).abs() < 1e-3, "{pie:?}");
}

/// A direction handle pressed where it was shown moves from where it is now by the pointer's travel.
#[test]
fn a_direction_handle_pressed_as_a_length_is_entered_moves_from_where_it_is_now() {
    let mut s = session();
    let circle = id_of(&s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap());
    s.select(|_, sel| {
        sel.anchors.insert(circle, (0..4).map(|anchor| (0, anchor)).collect());
    })
    .unwrap();
    s.select_tool("directSelection", no_snapping()).unwrap();
    let end = |s: &Session| s.doc().unwrap().doc.node(circle).unwrap().path_data().unwrap().subpaths[0].anchors[0].h_out;
    let shown = end(&s);
    scale_and_press(&mut s, shown);
    let resized = end(&s);
    assert!(resized.distance(shown) > 1.0, "{resized:?}");
    drag_and_release(&mut s, shown.x + 12.0, shown.y + 9.0);
    let moved = end(&s) - resized;
    assert!((moved.x - 12.0).abs() < 1e-3 && (moved.y - 9.0).abs() < 1e-3, "{moved:?}");
}

/// With Cmd/Ctrl-Drag Scales Both Handles in Proportion on, a Cmd/Ctrl-drag of a handle pressed where it was shown
/// scales the handle the resized path has: moved along its line by its own length, it doubles.
#[test]
fn a_direction_handle_scaled_as_a_length_is_entered_scales_from_where_it_is_now() {
    let mut s = session();
    s.prefs.cmd_drag_scales_handles = true;
    let circle = id_of(&s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap());
    s.select(|_, sel| {
        sel.anchors.insert(circle, (0..4).map(|anchor| (0, anchor)).collect());
    })
    .unwrap();
    s.select_tool("directSelection", no_snapping()).unwrap();
    let anchor = |s: &Session| s.doc().unwrap().doc.node(circle).unwrap().path_data().unwrap().subpaths[0].anchors[0];
    let shown = anchor(&s).h_out;
    scale_and_press(&mut s, shown);
    let resized = anchor(&s);
    let to = shown + (resized.h_out - resized.p);
    let cmd = vectorcraft_tools::Mods { cmd: true, ..Default::default() };
    for kind in [PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, to.x, to.y).with_mods(cmd), no_snapping()).unwrap();
    }
    let scaled = anchor(&s);
    let doubled = [resized.p + (resized.h_in - resized.p) * 2.0, resized.p + (resized.h_out - resized.p) * 2.0];
    assert!(
        scaled.h_in.distance(doubled[0]) < 1e-3 && scaled.h_out.distance(doubled[1]) < 1e-3,
        "both handles are twice as long as the resized path's: {scaled:?}, not {doubled:?}"
    );
}

/// A click beside the box's edge, where nothing was drawn, clears the selection although the resized square lies there
/// now.
#[test]
fn a_click_that_enters_a_length_beside_the_shown_box_selects_nothing() {
    let at = (208.0, 160.0);
    let (mut s, square, _) = press_entering_a_length("selection", &[], at);
    s.pointer(&PointerEvent::new(PointerKind::Up, at.0, at.1), no_snapping()).unwrap();
    assert!(s.doc().unwrap().selection.objects.is_empty(), "{:?}", s.doc().unwrap().selection.objects);
    assert_bounds(&s, square, [100.0, 100.0, 350.0, 350.0], "the click");
}
