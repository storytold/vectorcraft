//! The length of the selected paths ([`Session::selection_path_length`]) and `object.setLength`,
//! which scales the selection to a length.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{LiveShape, NodeKind};

use crate::cmd::lengths_measured;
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
