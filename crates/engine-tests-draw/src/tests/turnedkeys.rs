//! Edits of blend keys that Align to Path turns, with the coordinates where the canvas draws the
//! keys (`drawn`): the edited points land where they are sent, the others stay where they are
//! drawn, and each edit is one undo step.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::hit::drawn_object;
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

mod boxes;
mod drags;
mod drawing;
mod envelopes;
mod keys;

include!("../../../engine/src/tests/support/turnedkeys.rs");

fn stored(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Direct-selects the anchors `anchors` of each path.
fn pick(s: &mut Session, paths: &[(NodeId, &[usize])]) {
    let items: Vec<Value> = paths.iter().map(|(id, a)| json!({"id": id.0, "anchors": a.iter().map(|a| json!([0, a])).collect::<Vec<_>>()})).collect();
    s.execute("select.anchorsMany", &json!({"items": items, "mode": "set"})).unwrap();
}

/// The edge of a key turned a quarter turn moves by the whole drag, along the spine, while the
/// opposite edge stays where it is drawn; undo takes it back in one step. Without `drawn` the
/// offset is one of the stored coordinates.
#[test]
fn an_edge_of_a_quarter_turned_key_moves_as_far_as_the_drag() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let (before, at) = (stored(&s, bar), drawn(&s, bar));
    // The stored right edge, anchors 1 and 2, is drawn as the bottom one.
    assert_at(&[at[1], at[2]], &[Point::new(260.0, 280.0), Point::new(240.0, 280.0)], "the drawn edge");
    pick(&mut s, &[(bar, &[1, 2])]);
    let steps = undo_steps(&s);
    s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 30, "drawn": true})).unwrap();
    assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (0.0, 30.0)), "the edge follows and the rest stays");
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(stored(&s, bar), before, "one undo step");
    // The stored coordinates: 30 pt right there is 30 pt down on the canvas, about the new center.
    s.execute("path.moveAnchors", &json!({"dx": 30, "dy": 0})).unwrap();
    let path = stored(&s, bar);
    assert_eq!(path.path_data().unwrap().bounds().unwrap(), craft_geom::Rect::new(220.0, 240.0, 310.0, 260.0));
}

/// A segment of a turned key that takes the curve of another path's shared segment ends where that curve does, and
/// the other anchors of the key stay where they are drawn.
#[test]
fn a_segment_of_a_turned_key_takes_a_shared_curve_where_it_is_drawn() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let at = drawn(&s, bar);
    // The top edge of this square is the drawn bottom edge of the bar, and runs the other way.
    let square = rect(&mut s, (250.0, 290.0), (20.0, 20.0));
    assert_at(&drawn(&s, square)[..2], &[at[2], at[1]], "the shared edge");
    for (anchor, which, x) in [(0, "out", 240), (1, "in", 260)] {
        s.execute("path.setHandle", &json!({"id": square.0, "anchor": anchor, "which": which, "x": x, "y": 320})).unwrap();
    }
    let steps = undo_steps(&s);
    let listed = json!([{"id": bar.0, "segment": 1, "reversed": true, "matchCurve": true}]);
    s.execute("path.insertAnchor", &json!({"id": square.0, "segment": 0, "t": 0.5, "with": listed})).unwrap();
    // The middle of a curve whose handles are 40 pt below its ends is 30 pt below them.
    let middle = Point::new(250.0, 310.0);
    assert_at(&drawn(&s, square)[1..2], &[middle], "the new anchor of the square");
    assert_at(&drawn(&s, bar), &[at[0], at[1], middle, at[2], at[3]], "the bar");
    assert_eq!(undo_steps(&s), steps + 1);
}

/// A key turned half a turn: its edges move with the drag too.
#[test]
fn an_edge_of_a_half_turned_key_moves_as_far_as_the_drag() {
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let bar = rect(&mut s, (250.0, 250.0), (60.0, 20.0));
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (bar, Point::new(250.0, 250.0)), &[Point::new(400.0, 50.0), Point::new(400.0, 250.0)]);
    let at = drawn(&s, bar);
    assert_at(&at, &[Point::new(280.0, 260.0), Point::new(220.0, 260.0), Point::new(220.0, 240.0), Point::new(280.0, 240.0)], "half a turn");
    pick(&mut s, &[(bar, &[1, 2])]);
    s.execute("path.moveAnchors", &json!({"dx": -30, "dy": 0, "drawn": true})).unwrap();
    assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (-30.0, 0.0)), "the edge follows and the rest stays");
}

/// One drag over the anchors of a turned key and of a path no blend moves takes both along by the
/// offset on the canvas, in one undo step.
#[test]
fn one_offset_moves_anchors_of_keys_placed_in_different_ways() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let (at, plain_at) = (drawn(&s, bar), drawn(&s, plain));
    pick(&mut s, &[(bar, &[1, 2]), (plain, &[2])]);
    let steps = undo_steps(&s);
    s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 24, "drawn": true})).unwrap();
    assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (0.0, 24.0)), "the turned key");
    assert_at(&drawn(&s, plain), &with_moved(&plain_at, &[2], (0.0, 24.0)), "the path outside the blend");
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_at(&drawn(&s, bar), &at, "undone with the other");
    assert_at(&drawn(&s, plain), &plain_at, "undone with the other");
}

/// Transform Again repeats a move on the canvas as one, whether a command or a drag made it.
#[test]
fn transform_again_repeats_a_move_of_a_turned_keys_anchors_on_the_canvas() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let at = drawn(&s, bar);
    pick(&mut s, &[(bar, &[1, 2])]);
    let offset = json!({"dx": 0, "dy": 10, "drawn": true});
    s.execute("path.moveAnchors", &offset).unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (0.0, 20.0)), "after a command");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.begin_interaction("Move").unwrap();
    s.preview("path.moveAnchors", &offset).unwrap();
    s.commit_interaction().unwrap();
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (0.0, 20.0)), "after a drag");
}

/// Under a turned Constrain Angle an arrow key, and Transform Again after it, move a turned key's
/// anchors along the turned axes on the canvas and the ruler guides selected with them along the
/// page's.
#[test]
fn a_nudge_of_a_turned_keys_anchors_keeps_guides_on_the_page_axes() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    for vertical in [true, false] {
        s.execute("guide.add", &json!({"vertical": vertical, "pos": 50})).unwrap();
    }
    for (key, value) in [("keyboardIncrement", 5), ("constrainAngle", 90)] {
        s.execute("prefs.set", &json!({"key": key, "value": value})).unwrap();
    }
    let at = drawn(&s, bar);
    pick(&mut s, &[(bar, &[1, 2])]);
    s.execute("guide.select", &json!({"indexes": [0, 1], "toggle": true})).unwrap();
    for (cmd, p, by) in [("object.nudge", json!({"dx": 1, "dy": 0}), 5.0), ("object.transformAgain", json!({}), 10.0)] {
        s.execute(cmd, &p).unwrap();
        assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (0.0, -by)), cmd);
        let guides: Vec<f64> = s.doc().unwrap().doc.ruler_guides().iter().map(|g| g.pos).collect();
        assert_eq!(guides, [50.0 + by, 50.0], "{cmd}: the guides");
    }
}

/// A repeat on a path that no blend turns leaves the move one on the canvas for a later repeat.
#[test]
fn transform_again_stays_on_the_canvas_after_a_repeat_on_a_plain_path() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let (at, plain_at) = (drawn(&s, bar), drawn(&s, plain));
    pick(&mut s, &[(bar, &[1, 2])]);
    s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 10, "drawn": true})).unwrap();
    pick(&mut s, &[(plain, &[2])]);
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, plain), &with_moved(&plain_at, &[2], (0.0, 10.0)), "the plain path");
    pick(&mut s, &[(bar, &[1, 2])]);
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (0.0, 20.0)), "the turned key");
}

/// So does a move of a plain path's anchors with an object inside a turned key selected whole.
#[test]
fn transform_again_moves_an_object_inside_a_turned_key_as_the_move_did() {
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    // The larger one holds the key's center in place.
    let large = rect(&mut s, (250.0, 250.0), (100.0, 100.0));
    let small = rect(&mut s, (270.0, 250.0), (10.0, 10.0));
    let key = id_of(&s.execute("object.group", &json!({"ids": [large.0, small.0]})).unwrap());
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    pick(&mut s, &[(plain, &[2])]);
    s.doc_mut().unwrap().selection.objects.push(small);
    let (at, plain_at) = (drawn(&s, small), drawn(&s, plain));
    s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 5, "drawn": true})).unwrap();
    assert_at(&drawn(&s, small), &with_moved(&at, &[0, 1, 2, 3], (0.0, 5.0)), "moved");
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, small), &with_moved(&at, &[0, 1, 2, 3], (0.0, 10.0)), "moved again");
    assert_at(&drawn(&s, plain), &with_moved(&plain_at, &[2], (0.0, 10.0)), "the anchor moved again");
}

/// Keeping a key's turn moves all of the key. An edit that would put another object of the key off
/// the canvas that way is refused, and the document stays as it is.
#[test]
fn an_edit_that_moves_the_rest_of_a_turned_key_off_the_canvas_is_refused() {
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let near = rect(&mut s, (0.0, 250.0), (20.0, 20.0));
    let far = rect(&mut s, (MAX_COORD - 20.0, 250.0), (20.0, 20.0));
    let key = id_of(&s.execute("object.group", &json!({"ids": [near.0, far.0]})).unwrap());
    let center = Point::new((MAX_COORD - 20.0) / 2.0, 250.0);
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, center), &[Point::new(center.x, 50.0)]);
    pick(&mut s, &[(near, &[0, 3])]);
    let before = stored(&s, key);
    // The stored left edge, drawn as the top one, goes 40 pt up: the key moves 20 pt right to keep its turn.
    let err = s.execute("path.moveAnchors", &json!({"dx": 0, "dy": -40, "drawn": true})).unwrap_err();
    assert!(err.to_string().contains("exceed the canvas"), "{err}");
    assert_eq!(stored(&s, key), before);
}

/// A clipping group measures as its mask. The objects it clips move with a held key too, so one
/// that would go off the canvas refuses the edit.
#[test]
fn an_edit_that_moves_the_clipped_art_of_a_turned_key_off_the_canvas_is_refused() {
    let mut s = session();
    let a = rect(&mut s, (-200.0, 50.0), (20.0, 20.0));
    let far = rect(&mut s, (MAX_COORD - 20.0, 250.0), (20.0, 20.0));
    let mask = rect(&mut s, (0.0, 250.0), (20.0, 20.0));
    s.execute("select.set", &json!({"ids": [far.0, mask.0]})).unwrap();
    let key = id_of(&s.execute("object.clippingMask.make", &json!({})).unwrap());
    blend_round(&mut s, (a, Point::new(-200.0, 50.0)), (key, Point::new(0.0, 250.0)), &[Point::new(0.0, 50.0)]);
    pick(&mut s, &[(mask, &[0, 3])]);
    let before = stored(&s, key);
    // The stored left edge, drawn as the top one, goes 40 pt up: the key moves 20 pt right to keep its turn.
    let err = s.execute("path.moveAnchors", &json!({"dx": 0, "dy": -40, "drawn": true})).unwrap_err();
    assert!(err.to_string().contains("exceed the canvas"), "{err}");
    assert_eq!(stored(&s, key), before);
}

/// Adding a line to a mesh, and taking it out again, changes the box of its control points. The
/// corners of a turned key stay where they are drawn.
#[test]
fn mesh_lines_of_a_turned_key_leave_its_corners_in_place() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    s.execute("object.mesh.create", &json!({"ids": [bar.0], "rows": 1, "cols": 1})).unwrap();
    let mesh = s.doc().unwrap().selection.objects[0];
    let points = |s: &Session| match &drawn_object(&s.doc().unwrap().doc, mesh).unwrap().kind {
        NodeKind::Mesh(m) => m.points.iter().map(|q| q.p).collect::<Vec<_>>(),
        _ => panic!("not a mesh"),
    };
    // The stored right edge, drawn as the bottom one, bends out along the spine, with handles 10 pt
    // past the curve's middle at (310, 250).
    for (index, handle, y) in [(1, 2, 246.0), (3, 3, 254.0)] {
        s.execute("object.mesh.movePoint", &json!({"id": mesh.0, "index": index, "handle": handle, "x": 320, "y": y})).unwrap();
    }
    let corners = points(&s);
    assert_eq!(corners.len(), 4);
    let steps = undo_steps(&s);
    let added = s.execute("object.mesh.addLine", &json!({"id": mesh.0, "x": 310, "y": 250, "tolerance": 0.5})).unwrap();
    assert_eq!(added["index"], json!(3));
    let now = points(&s);
    assert_eq!(now.len(), 6);
    assert_at(&[now[0], now[1], now[4], now[5]], &corners, "with the line");
    s.execute("object.mesh.deletePoint", &json!({"id": mesh.0, "index": 3})).unwrap();
    assert_at(&points(&s), &corners, "without it");
    assert_eq!(undo_steps(&s), steps + 2);
}

/// The points and handles of a warp in a turned key, sent to where they are drawn, leave the warp
/// a warp and record no undo step.
#[test]
fn a_warp_point_of_a_turned_key_sent_where_it_is_leaves_the_warp() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    s.execute("select.set", &json!({"ids": [bar.0]})).unwrap();
    let warp = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 37})).unwrap());
    let (before, steps) = (stored(&s, warp), undo_steps(&s));
    let place = vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, warp);
    assert_ne!(place, craft_geom::Affine::IDENTITY);
    let grid = vectorcraft_doc::live::warp_grid(&before).unwrap();
    for (index, pt) in grid.points.iter().enumerate() {
        let at = place * pt.p;
        s.execute("object.mesh.movePoint", &json!({"id": warp.0, "index": index, "x": at.x, "y": at.y, "drawn": true})).unwrap();
        assert_eq!((stored(&s, warp), undo_steps(&s)), (before.clone(), steps), "point {index}");
        for (handle, v) in pt.handles.iter().enumerate() {
            let end = place * (pt.p + *v);
            let p = json!({"id": warp.0, "index": index, "handle": handle, "x": end.x, "y": end.y, "drawn": true});
            s.execute("object.mesh.movePoint", &p).unwrap();
            assert_eq!((stored(&s, warp), undo_steps(&s)), (before.clone(), steps), "point {index}, handle {handle}");
        }
    }
}

/// The box (220, 240)–(280, 260) in a top object envelope whose outline is the same box with an
/// anchor (number 1) on its top side at x = 250, joined to anchor 0 by a curve. Its blend draws it
/// turned a quarter turn.
fn quarter_turned_top_object(s: &mut Session) -> NodeId {
    let a = rect(s, (50.0, 50.0), (20.0, 20.0));
    let art = rect(s, (250.0, 250.0), (60.0, 20.0));
    let d = "M220 240 C230 244 240 244 250 240 L280 240 L280 260 L220 260 Z";
    let top = id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
    s.execute("select.set", &json!({"ids": [art.0, top.0]})).unwrap();
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    blend_round(s, (a, Point::new(50.0, 50.0)), (e, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    assert_ne!(vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, e), craft_geom::Affine::IDENTITY);
    e
}

/// The outline of top object envelope `id` where the canvas draws it.
fn drawn_outline(s: &Session, id: NodeId) -> craft_geom::PathData {
    vectorcraft_doc::live::envelope_outline(&drawn_object(&s.doc().unwrap().doc, id).unwrap()).unwrap().clone()
}

/// The anchors of that outline.
fn outline_points(s: &Session, id: NodeId) -> Vec<Point> {
    drawn_outline(s, id).anchors().map(|(.., a)| a.p).collect()
}

/// An anchor, a handle and several anchors of a top object envelope in a turned key go where they
/// are sent on the canvas, each in one undo step, and the rest of the outline stays where it is
/// drawn. Without `drawn` the coordinates are the stored ones. The moves go along the spine, which
/// keeps its direction at the key.
#[test]
fn outline_anchors_of_a_turned_key_land_where_they_are_sent() {
    let mut s = session();
    let e = quarter_turned_top_object(&mut s);
    let (at, steps) = (outline_points(&s, e), undo_steps(&s));
    let to = at[2] + craft_geom::Vec2::new(0.0, 14.0);
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 2, "x": to.x, "y": to.y, "drawn": true})).unwrap();
    let at = with_moved(&at, &[2], (0.0, 14.0));
    assert_at(&outline_points(&s, e), &at, "one anchor");

    let end = drawn_outline(&s, e).subpaths[0].anchors[1].h_in + craft_geom::Vec2::new(-9.0, 4.0);
    let p = json!({"id": e.0, "index": 1, "handle": 1, "x": end.x, "y": end.y, "independent": true, "drawn": true});
    s.execute("object.mesh.movePoint", &p).unwrap();
    assert_at(&[drawn_outline(&s, e).subpaths[0].anchors[1].h_in], &[end], "a handle");
    assert_at(&outline_points(&s, e), &at, "the anchors with the handle moved");

    let items = json!([{"id": e.0, "points": [2, 3]}]);
    s.execute("object.mesh.movePoints", &json!({"items": items, "dx": 0, "dy": 11, "drawn": true})).unwrap();
    let at = with_moved(&at, &[2, 3], (0.0, 11.0));
    assert_at(&outline_points(&s, e), &at, "several anchors");
    assert_eq!(undo_steps(&s), steps + 3);

    let before = stored(&s, e);
    let first = |n: &Node| vectorcraft_doc::live::envelope_outline(n).unwrap().subpaths[0].anchors[0].p;
    s.execute("object.mesh.movePoints", &json!({"id": e.0, "points": [0], "dx": 0, "dy": -10})).unwrap();
    assert_at(&[first(&stored(&s, e))], &[first(&before) - craft_geom::Vec2::new(0.0, 10.0)], "a stored offset");
}

/// The anchors and handles of a top object's outline in a turned key, sent to where they are drawn,
/// leave the envelope as it is and record no undo step.
#[test]
fn an_outline_anchor_of_a_turned_key_sent_where_it_is_changes_nothing() {
    let mut s = session();
    let e = quarter_turned_top_object(&mut s);
    // Off the round coordinates, where a turn and its inverse round.
    let points = json!([0, 1, 2, 3, 4]);
    s.execute("object.mesh.movePoints", &json!({"id": e.0, "points": points, "dx": 0.1234567, "dy": 0.7654321})).unwrap();
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 2, "x": 291.37, "y": 236.91})).unwrap();
    let (before, steps) = (stored(&s, e), undo_steps(&s));
    for (index, (.., a)) in drawn_outline(&s, e).anchors().enumerate() {
        for (handle, at) in [(None, a.p), (Some(0), a.h_out), (Some(1), a.h_in)] {
            let p = json!({"id": e.0, "index": index, "handle": handle, "x": at.x, "y": at.y, "drawn": true});
            s.execute("object.mesh.movePoint", &p).unwrap();
            assert_eq!((stored(&s, e), undo_steps(&s)), (before.clone(), steps), "anchor {index}, handle {handle:?}");
        }
    }
}

/// Taking anchors out of a top object's outline in a turned key leaves the others where they are
/// drawn: by number, with Delete, and with Delete that also takes an anchor of another path.
#[test]
fn removing_outline_anchors_of_a_turned_key_leaves_the_others_in_place() {
    for how in ["object.mesh.deletePoint", "edit.clear", "edit.clear with a path"] {
        let mut s = session();
        let e = quarter_turned_top_object(&mut s);
        let path = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
        let (at, steps) = (outline_points(&s, e), undo_steps(&s));
        if how == "object.mesh.deletePoint" {
            for index in [3, 2] {
                s.execute(how, &json!({"id": e.0, "index": index})).unwrap();
            }
            assert_eq!(undo_steps(&s), steps + 2);
        } else {
            s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
            if how != "edit.clear" {
                pick(&mut s, &[(path, &[0])]);
            }
            s.execute("edit.clear", &json!({"points": [{"id": e.0, "points": [2, 3]}]})).unwrap();
            assert_eq!(undo_steps(&s), steps + 1, "{how}");
        }
        assert_at(&outline_points(&s, e), &[at[0], at[1], at[4]], how);
    }
}

/// Direct Selection picks and drags the outline's anchors of a top object envelope in a turned key
/// where they are drawn.
#[test]
fn direct_selection_drags_outline_anchors_of_a_turned_key_where_they_are_drawn() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut s = session();
    let e = quarter_turned_top_object(&mut s);
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("directSelection", v).unwrap();
    let drag = |s: &mut Session, from: Point, to: Point| {
        for (kind, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
            s.pointer(&PointerEvent::new(kind, p.x, p.y), v).unwrap();
        }
    };
    let (at, steps) = (outline_points(&s, e), undo_steps(&s));
    drag(&mut s, at[2], at[2] + craft_geom::Vec2::new(0.0, 23.0));
    let at = with_moved(&at, &[2], (0.0, 23.0));
    assert_at(&outline_points(&s, e), &at, "the dragged anchor");
    assert_eq!(undo_steps(&s), steps + 1);
    for (anchor, shift) in [(0, false), (4, true)] {
        for kind in [PointerKind::Down, PointerKind::Up] {
            let mut ev = PointerEvent::new(kind, at[anchor].x, at[anchor].y);
            ev.mods.shift = shift;
            s.pointer(&ev, v).unwrap();
        }
    }
    let picked: Vec<_> = s.tool_mesh_points().into_iter().flat_map(|points| points.iter().copied()).collect();
    assert_eq!(picked, [(e, 0), (e, 4)]);
    assert_eq!(undo_steps(&s), steps + 1, "clicks move nothing");
}

/// The pattern tiles of an object inside a turned key move with it on the canvas.
#[test]
fn the_pattern_of_an_object_inside_a_turned_key_moves_with_it() {
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let large = rect(&mut s, (250.0, 250.0), (100.0, 100.0));
    let small = rect(&mut s, (270.0, 250.0), (10.0, 10.0));
    let key = id_of(&s.execute("object.group", &json!({"ids": [large.0, small.0]})).unwrap());
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    let st = s.doc_mut().unwrap();
    let tiles = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
    std::sync::Arc::make_mut(&mut st.doc).node_mut(small).unwrap().appearance.set_fill(tiles);
    s.execute("select.set", &json!({"ids": [small.0]})).unwrap();
    let at = drawn(&s, small);
    s.execute("path.moveAnchors", &json!({"dx": 3, "dy": 5, "patterns": true, "drawn": true})).unwrap();
    assert_at(&drawn(&s, small), &with_moved(&at, &[0, 1, 2, 3], (3.0, 5.0)), "the object");
    let n = stored(&s, small);
    let Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("not a pattern") };
    assert_at(&[xf * Point::ZERO], &[Point::new(3.0, 5.0)], "its tiles");
    s.execute("object.transformAgain", &json!({})).unwrap();
    assert_at(&drawn(&s, small), &with_moved(&at, &[0, 1, 2, 3], (6.0, 10.0)), "moved again");
}

/// The tiles on the characters of type inside a turned key are drawn turned with it. A move of the
/// patterns alone still moves them by its offset on the canvas, and the type stays.
#[test]
fn a_move_of_patterns_alone_moves_the_tiles_on_type_in_a_turned_key_on_the_canvas() {
    use craft_geom::Affine;
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let large = rect(&mut s, (250.0, 250.0), (200.0, 200.0));
    let text = id_of(&s.execute("text.create", &json!({"x": 250, "y": 250, "text": "A", "size": 20})).unwrap());
    let key = id_of(&s.execute("object.group", &json!({"ids": [large.0, text.0]})).unwrap());
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    let st = s.doc_mut().unwrap();
    let NodeKind::Text(t) = &mut std::sync::Arc::make_mut(&mut st.doc).node_mut(text).unwrap().kind else { panic!("not type") };
    t.runs[0].style.fill = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
    s.execute("select.set", &json!({"ids": [text.0]})).unwrap();
    let turn = |s: &Session| vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, text);
    let tiles = |s: &Session| {
        let NodeKind::Text(t) = stored(s, text).kind else { panic!("not type") };
        let Paint::Pattern { xf, .. } = t.runs[0].style.fill else { panic!("not a pattern") };
        (t.xf, turn(s) * t.xf * xf)
    };
    let quarter = turn(&s).as_coeffs();
    assert!(quarter[0].abs() < 1e-6 && quarter[1].abs() > 0.5, "the key is turned: {quarter:?}");
    // Transform Each turns the tiles about the center of the type where the blend draws it.
    let center = turn(&s) * stored(&s, text).geometric_bounds().unwrap().center();
    let half = Affine::translate(center.to_vec2()) * Affine::scale(-1.0) * Affine::translate(-center.to_vec2());
    let by = Affine::translate((3.0, 5.0));
    for (command, params, m) in [
        ("object.move", json!({"dx": 3, "dy": 5, "objects": false, "patterns": true, "drawn": true}), by),
        ("object.transformEach", json!({"moveH": 3, "moveV": 5, "objects": false, "patterns": true}), by),
        ("object.transformEach", json!({"rotate": 180, "objects": false, "patterns": true}), half),
        ("pattern.transform", json!({"matrix": [1, 0, 0, 1, 3, 5]}), by),
    ] {
        let (place, was) = tiles(&s);
        s.execute(command, &params).unwrap();
        let (now_place, now) = tiles(&s);
        assert_eq!(now_place, place, "{command}: the type stays");
        let corners = |m: Affine| [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)].map(|p| m * p);
        assert_at(&corners(now), &corners(m * was), command);
    }
}

/// Transform Each turns the pattern tiles of a path about its center where the blend draws it.
#[test]
fn a_rotation_of_patterns_alone_turns_the_tiles_of_a_path_in_a_turned_key_on_the_canvas() {
    use craft_geom::Affine;
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let large = rect(&mut s, (250.0, 250.0), (100.0, 100.0));
    let small = rect(&mut s, (270.0, 250.0), (10.0, 10.0));
    let key = id_of(&s.execute("object.group", &json!({"ids": [large.0, small.0]})).unwrap());
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    let st = s.doc_mut().unwrap();
    let tiles = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
    std::sync::Arc::make_mut(&mut st.doc).node_mut(small).unwrap().appearance.set_fill(tiles);
    s.execute("select.set", &json!({"ids": [small.0]})).unwrap();
    let turn = vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, small);
    let stored_center = stored(&s, small).geometric_bounds().unwrap().center();
    let center = turn * stored_center;
    assert!(center.distance(stored_center) > 1.0, "the blend draws the rectangle away from its stored center");
    let half = Affine::translate(center.to_vec2()) * Affine::scale(-1.0) * Affine::translate(-center.to_vec2());
    let at = drawn(&s, small);
    s.execute("object.transformEach", &json!({"rotate": 180, "objects": false, "patterns": true})).unwrap();
    assert_at(&drawn(&s, small), &at, "the rectangle stays");
    let n = stored(&s, small);
    let Paint::Pattern { xf, .. } = n.appearance.fill_paint() else { panic!("not a pattern") };
    let corners = |m: Affine| [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)].map(|p| m * p);
    assert_at(&corners(xf), &corners(half), "the tiles turn about the drawn center");
}

/// The same holds for type in a turned key of a blend that is the art of a linked opacity mask.
#[test]
fn a_move_of_patterns_alone_moves_the_tiles_on_type_in_a_turned_key_of_a_mask() {
    use craft_geom::Affine;
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let large = rect(&mut s, (250.0, 250.0), (200.0, 200.0));
    let text = id_of(&s.execute("text.create", &json!({"x": 250, "y": 250, "text": "A", "size": 20})).unwrap());
    let key = id_of(&s.execute("object.group", &json!({"ids": [large.0, text.0]})).unwrap());
    let blend = blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    let masked = rect(&mut s, (500.0, 400.0), (40.0, 40.0));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(text).unwrap().kind else { panic!("not type") };
    t.runs[0].style.fill = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
    // The blend in the document stands where its copy in the mask does, so it gives the key's turn.
    let turn = vectorcraft_doc::hit::drawn_transform(doc, text);
    assert!(turn.as_coeffs()[1].abs() > 0.1, "the key is turned: {turn:?}");
    let art = doc.node(blend).unwrap().clone();
    doc.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
    let tiles = |s: &Session| {
        let art = stored(s, masked).extras().mask.clone().unwrap().art;
        let mut placed = None;
        art.walk(&mut |c| {
            if let NodeKind::Text(t) = &c.kind
                && let Paint::Pattern { xf, .. } = &t.runs[0].style.fill
            {
                placed = Some(turn * t.xf * *xf);
            }
        });
        let m = placed.expect("patterned type in the mask");
        [Point::ZERO, Point::new(10.0, 0.0), Point::new(0.0, 10.0)].map(|p| m * p)
    };
    let was = tiles(&s);
    s.execute("select.set", &json!({"ids": [masked.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 3, "dy": 5, "objects": false, "patterns": true})).unwrap();
    assert_at(&tiles(&s), &with_moved(&was, &[0, 1, 2], (3.0, 5.0)), "the tiles in the mask");
}

/// Taking an anchor out of a turned key leaves its other anchors where they are drawn, with every
/// command that does so.
#[test]
fn removing_an_anchor_of_a_turned_key_leaves_the_others_in_place() {
    for (command, params) in [
        ("path.removeAnchor", json!({"anchor": 1})),
        ("path.removeAnchors", json!({})),
        ("addon.pen.removePoint", json!({"anchor": 1, "plain": true})),
        ("path.deleteAnchors", json!({})),
    ] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        // Its corner drawn lowest stands out, so the bounds change without it.
        s.execute("path.moveAnchor", &json!({"id": bar.0, "anchor": 1, "x": 340, "y": 240})).unwrap();
        let mut left = drawn(&s, bar);
        left.remove(1);
        pick(&mut s, &[(bar, &[1])]);
        let steps = undo_steps(&s);
        let mut p = params;
        if command != "path.removeAnchors" && command != "path.deleteAnchors" {
            p["id"] = json!(bar.0);
        }
        s.execute(command, &p).unwrap();
        let now = drawn(&s, bar);
        assert_eq!((left.len(), now.len()), (3, 3), "{command}");
        assert!(left.iter().all(|p| now.iter().any(|q| p.distance(*q) < 1e-6)), "{command}: {now:?}, not {left:?}");
        assert_eq!(undo_steps(&s), steps + 1, "{command}");
    }
}

/// Joining a turned key to a path outside the blend connects the ends where they are drawn, with
/// either of them kept, with the ends named or the nearest ones taken.
#[test]
fn a_join_connects_a_turned_key_where_it_is_drawn() {
    let mut s = session();
    let path = |s: &mut Session, d: &str| id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let line = path(&mut s, "M220 250 L280 250");
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (line, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    assert_at(&drawn(&s, line), &[Point::new(250.0, 220.0), Point::new(250.0, 280.0)], "a quarter turn");
    let tail = path(&mut s, "M250 330 L250 400");
    let down = [220.0, 280.0, 330.0, 400.0].map(|y| Point::new(250.0, y));
    let mut up = down;
    up.reverse();
    let before = (stored(&s, line), stored(&s, tail));
    for (ids, ends, want) in [
        ([line, tail], Some(["last", "first"]), down),
        ([line, tail], None, down),
        ([tail, line], Some(["first", "last"]), up),
        ([tail, line], None, up),
    ] {
        let steps = undo_steps(&s);
        let mut p = json!({"ids": [ids[0].0, ids[1].0]});
        if let Some(ends) = ends {
            p["ends"] = json!(ends);
        }
        s.execute("path.join", &p).unwrap();
        assert_at(&drawn(&s, ids[0]), &want, &format!("{p}"));
        assert_eq!(undo_steps(&s), steps + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!((stored(&s, line), stored(&s, tail)), before, "one undo step");
    }
}

/// A line or an arc is not joined to a path of a turned key, also where the key's turn leaves the path's end
/// in place: what it adds would be drawn turned too. Naming that end is an error.
#[test]
fn a_line_or_arc_joins_no_path_of_a_turned_key() {
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let large = rect(&mut s, (250.0, 250.0), (400.0, 400.0));
    let line = id_of(&s.execute("path.create", &json!({"d": "M250 250 L290 250"})).unwrap());
    let key = id_of(&s.execute("object.group", &json!({"ids": [large.0, line.0]})).unwrap());
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    assert_at(&drawn(&s, line), &[Point::new(250.0, 250.0), Point::new(250.0, 290.0)], "a quarter turn about its end");
    let before = stored(&s, line);
    for (command, params) in [
        ("shape.line", json!({"x1": 250, "y1": 250, "x2": 330, "y2": 200, "join": true})),
        ("shape.arc", json!({"x1": 250, "y1": 250, "x2": 330, "y2": 200, "join": true})),
        ("shape.threePointArc", json!({"start": [250, 250], "end": [330, 200], "through": [300, 250], "join": true})),
    ] {
        let made = s.execute(command, &params).unwrap();
        assert_eq!(made.get("joined"), None, "{command}: {made}");
        assert_ne!(id_of(&made), line, "{command}");
        assert_eq!(stored(&s, line), before, "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        if command != "shape.threePointArc" {
            let mut named = params.clone();
            named["joinStart"] = json!({"id": line.0, "end": "start"});
            let steps = undo_steps(&s);
            assert!(s.execute(command, &named).is_err(), "{command}");
            assert_eq!((stored(&s, line), undo_steps(&s)), (before.clone(), steps), "{command}");
        }
    }
}

/// The small square of a group (50, 50)–(450, 450), `dx` further right, that its blend draws turned
/// a quarter turn, the other way with `back`. The group's large square holds its center in place
/// while the anchors averaged stay inside it.
fn small_square_in_a_turned_key(s: &mut Session, dx: f64, back: bool) -> NodeId {
    let a = rect(s, (50.0 + dx, 50.0), (20.0, 20.0));
    let large = rect(s, (250.0 + dx, 250.0), (400.0, 400.0));
    let small = rect(s, (270.0 + dx, 250.0), (10.0, 10.0));
    let key = id_of(&s.execute("object.group", &json!({"ids": [large.0, small.0]})).unwrap());
    let bend = if back { Point::new(50.0 + dx, 250.0) } else { Point::new(250.0 + dx, 50.0) };
    blend_round(s, (a, Point::new(50.0 + dx, 50.0)), (key, Point::new(250.0 + dx, 250.0)), &[bend]);
    let y = if back { 230.0 } else { 270.0 };
    let middle = drawn(s, small).iter().fold(craft_geom::Vec2::ZERO, |sum, p| sum + p.to_vec2()) / 4.0;
    assert_at(&[middle.to_point()], &[Point::new(250.0 + dx, y)], "a quarter turn");
    small
}

/// Average brings the anchors of keys turned either way and of a path outside the blends to the
/// average of the places the canvas shows them at, along each axis, in one undo step. A key anchor
/// among them moves too and stays the key anchor.
#[test]
fn average_meets_where_the_anchors_of_turned_keys_are_drawn() {
    for axis in [Some("horizontal"), Some("vertical"), Some("both"), None] {
        let mut s = session();
        let one = small_square_in_a_turned_key(&mut s, 0.0, false);
        let other = small_square_in_a_turned_key(&mut s, 300.0, true);
        let plain = rect(&mut s, (400.0, 450.0), (40.0, 40.0));
        let picked: [(NodeId, &[usize]); 3] = [(one, &[0, 1]), (other, &[2]), (plain, &[2])];
        let mut want: Vec<Vec<Point>> = picked.iter().map(|(id, _)| drawn(&s, *id)).collect();
        // Drawn at (255, 265), (255, 275), (555, 225) and (420, 470).
        let all: Vec<Point> = want.iter().zip(&picked).flat_map(|(at, (_, refs))| refs.iter().map(|i| at[*i])).collect();
        let mean = |of: fn(&Point) -> f64| all.iter().map(of).sum::<f64>() / 4.0;
        let (x, y) = (mean(|p| p.x), mean(|p| p.y));
        for (at, (_, refs)) in want.iter_mut().zip(&picked) {
            for i in *refs {
                at[*i] = Point::new(if axis == Some("horizontal") { at[*i].x } else { x }, if axis == Some("vertical") { at[*i].y } else { y });
            }
        }
        pick(&mut s, &picked);
        s.execute("select.key", &json!({"id": one.0, "anchor": [0, 1]})).unwrap();
        let (before, steps) = (picked.map(|(id, _)| stored(&s, id)), undo_steps(&s));
        s.execute("path.average", &axis.map_or_else(|| json!({}), |axis| json!({ "axis": axis }))).unwrap();
        for (want, (id, _)) in want.iter().zip(&picked) {
            assert_at(&drawn(&s, *id), want, &format!("{axis:?}, path {}", id.0));
        }
        assert_eq!(s.doc().unwrap().selection.key_anchor, Some((one, (0, 1))), "{axis:?}");
        assert_eq!(undo_steps(&s), steps + 1, "{axis:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(picked.map(|(id, _)| stored(&s, id)), before, "{axis:?}: one undo step");
    }
}

/// Averaging an edge of a turned key leaves its other edge in place. Anchors that are level already
/// stay as they are, with no undo step.
#[test]
fn average_leaves_the_rest_of_a_turned_key_in_place() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let (mut want, mut plain_want) = (drawn(&s, bar), drawn(&s, plain));
    pick(&mut s, &[(bar, &[1, 2]), (plain, &[2])]);
    s.execute("path.average", &json!({"axis": "horizontal"})).unwrap();
    // The drawn bottom edge at 280, twice, and the corner at 320.
    let y = (280.0 + 280.0 + 320.0) / 3.0;
    (want[1].y, want[2].y, plain_want[2].y) = (y, y, y);
    assert_at(&drawn(&s, bar), &want, "the turned key");
    assert_at(&drawn(&s, plain), &plain_want, "the path outside the blend");
    let (before, steps) = ([bar, plain].map(|id| stored(&s, id)), undo_steps(&s));
    s.execute("path.average", &json!({"axis": "horizontal"})).unwrap();
    assert_eq!(([bar, plain].map(|id| stored(&s, id)), undo_steps(&s)), (before, steps), "level already");
}

/// The curvature circle of a turned key touches it where it is stored, or with `drawn` where the
/// canvas shows it. A `drawn` that is not true or false is refused, and draws nothing.
#[test]
fn a_curvature_circle_touches_a_turned_key_where_it_is_drawn() {
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let oval = id_of(&s.execute("shape.ellipse", &json!({"x": 210, "y": 240, "width": 80, "height": 20})).unwrap());
    let center = Point::new(250.0, 250.0);
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (oval, center), &[Point::new(250.0, 50.0)]);
    let stored_at = stored(&s, oval).path_data().unwrap().subpaths[0].anchors[0].p;
    let drawn_at = drawn(&s, oval)[0];
    assert!(stored_at.distance(drawn_at) > 1.0, "the blend turns the oval");
    for (on_canvas, at) in [(false, stored_at), (true, drawn_at)] {
        let v = s.execute("shape.curvatureCircle", &json!({"id": oval.0, "segment": 0, "t": 0, "drawn": on_canvas})).unwrap();
        let (middle, radius) = (Point::new(v["cx"].as_f64().unwrap(), v["cy"].as_f64().unwrap()), v["radius"].as_f64().unwrap());
        // The circle lies inside the bend, on the line from where it touches to the oval's center.
        let want = at + (center - at).normalize() * radius;
        assert!(middle.distance(want) < 1e-6, "drawn {on_canvas}: {v}, touching {at:?}");
    }
    let steps = undo_steps(&s);
    let refused = s.execute("shape.curvatureCircle", &json!({"id": oval.0, "segment": 0, "t": 0, "drawn": "yes"})).unwrap_err();
    assert!(refused.to_string().contains("`drawn` must be true or false"), "{refused}");
    assert_eq!(undo_steps(&s), steps);
}

/// A key that its blend does not turn averages as a path outside a blend does.
#[test]
fn average_of_a_key_that_is_not_turned_is_that_of_a_plain_path() {
    let averaged = |blend: bool| {
        let mut s = session();
        let a = rect(&mut s, (50.0, 250.0), (20.0, 20.0));
        let bar = rect(&mut s, (250.3, 250.7), (60.1, 20.0));
        let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
        if blend {
            s.execute("object.blend.make", &json!({"ids": [a.0, bar.0], "steps": 1})).unwrap();
            assert_eq!(vectorcraft_doc::hit::drawn_transform(&s.doc().unwrap().doc, bar), craft_geom::Affine::IDENTITY);
        }
        pick(&mut s, &[(bar, &[1, 2]), (plain, &[2])]);
        s.execute("path.average", &json!({"axis": "both"})).unwrap();
        [bar, plain].map(|id| stored(&s, id).path_data().unwrap().clone())
    };
    assert_eq!(averaged(true), averaged(false));
}

/// Average & Join takes the ends nearest on the canvas, moves them to their midpoint there and
/// joins them, with the turned key or the path outside the blend kept.
#[test]
fn average_join_meets_at_the_midpoint_where_the_ends_are_drawn() {
    let path = |s: &mut Session, d: &str| id_of(&s.execute("path.create", &json!({"d": d})).unwrap());
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let line = path(&mut s, "M220 250 L280 250");
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (line, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    assert_at(&drawn(&s, line), &[Point::new(250.0, 220.0), Point::new(250.0, 280.0)], "a quarter turn");
    let below = path(&mut s, "M250 330 L250 400");
    let above = path(&mut s, "M250 170 L250 100");
    let before = [line, below, above].map(|id| stored(&s, id));
    // The tail, the ends to pick, and the heights of the joined path's anchors from the line on.
    for (tail, ends, want) in [(below, [1, 0], [220.0, 305.0, 400.0]), (above, [0, 0], [280.0, 195.0, 100.0])] {
        for first in [line, tail] {
            let ids = if first == line { [line, tail] } else { [tail, line] };
            let steps = undo_steps(&s);
            s.execute("path.averageJoin", &json!({"to": "corner", "ids": [ids[0].0, ids[1].0]})).unwrap();
            let mut want = want.map(|y| Point::new(250.0, y));
            if first == tail {
                want.reverse();
            }
            assert_at(&drawn(&s, first), &want, &format!("{ids:?}"));
            assert_eq!((undo_steps(&s), s.doc().unwrap().history.undo.last().unwrap().label.as_str()), (steps + 1, "Average & Join"));
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!([line, below, above].map(|id| stored(&s, id)), before, "one undo step");
        }
        pick(&mut s, &[(line, &ends[..1]), (tail, &ends[1..])]);
        s.execute("path.averageJoin", &json!({"to": "corner"})).unwrap();
        assert_at(&drawn(&s, line), &want.map(|y| Point::new(250.0, y)), "the picked ends");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// Flattening the bulge of a turned key, with each command that can, changes its bounds. The anchors
/// at its ends stay where they are drawn.
#[test]
fn flattening_a_turned_key_leaves_its_anchors_in_place() {
    // The curve bulges out to 287.5 and the bent line to 262, along the spine on the canvas.
    let (curve, bent) = ("M250 220 C300 220 300 280 250 280", "M250 220 L262 250 L250 280");
    for (command, params, d, middle) in [
        ("path.convertAnchors", json!({"to": "corner"}), curve, 268.75),
        ("path.editSegment", json!({"segment": 0, "operation": "straighten"}), curve, 268.75),
        ("object.path.simplify", json!({"tolerance": 100, "cornerAngle": 60}), bent, 256.0),
    ] {
        let mut s = session();
        let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
        let arch = id_of(&s.execute("path.create", &json!({ "d": d })).unwrap());
        blend_round(&mut s, (a, Point::new(50.0, 50.0)), (arch, Point::new(middle, 250.0)), &[Point::new(middle, 50.0)]);
        let ends = |s: &Session| {
            let at = drawn(s, arch);
            [at[0], at[at.len() - 1]]
        };
        let at = ends(&s);
        assert_at(
            &at,
            &[Point::new(middle + 30.0, 500.0 - middle), Point::new(middle - 30.0, 500.0 - middle)],
            &format!("{command}: a quarter turn"),
        );
        s.execute("select.set", &json!({"ids": [arch.0]})).unwrap();
        let steps = undo_steps(&s);
        let mut p = params;
        if command == "path.editSegment" {
            p["id"] = json!(arch.0);
        }
        let width = |s: &Session| stored(s, arch).path_data().unwrap().bounds().unwrap().width();
        let wide = width(&s);
        s.execute(command, &p).unwrap();
        assert!(width(&s) < wide - 0.5, "{command}: {} wide, not flatter than {wide}", width(&s));
        assert_at(&ends(&s), &at, command);
        assert_eq!(undo_steps(&s), steps + 1, "{command}");
    }
}

/// A key inside a blend that is itself a turned key: both turns apply, and the edit still lands
/// where it is drawn.
#[test]
fn an_edge_of_a_key_in_a_nested_blend_moves_as_far_as_the_drag() {
    let mut s = session();
    let start = rect(&mut s, (-300.0, -300.0), (20.0, 20.0));
    // The large key holds the inner blend's box, so its center stays while the bar changes.
    let large = rect(&mut s, (0.0, 0.0), (1000.0, 1000.0));
    let bar = rect(&mut s, (250.0, 250.0), (60.0, 20.0));
    let inner = blend_round(&mut s, (large, Point::ZERO), (bar, Point::new(250.0, 250.0)), &[Point::new(250.0, 0.0)]);
    let key = id_of(&s.execute("object.group", &json!({"ids": [inner.0]})).unwrap());
    blend_round(&mut s, (start, Point::new(-300.0, -300.0)), (key, Point::ZERO), &[Point::new(0.0, -300.0)]);
    let at = drawn(&s, bar);
    // A quarter turn about (250, 250), then one about (0, 0).
    assert_at(&at, &[Point::new(-220.0, 260.0), Point::new(-280.0, 260.0), Point::new(-280.0, 240.0), Point::new(-220.0, 240.0)], "half a turn");
    pick(&mut s, &[(bar, &[1, 2])]);
    s.execute("path.moveAnchors", &json!({"dx": -30, "dy": 0, "drawn": true})).unwrap();
    assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (-30.0, 0.0)), "the edge follows and the rest stays");
}

/// `path.moveAnchor`, `path.setHandle` and `path.appendAnchor` with `drawn` put their points at
/// the canvas place they name. A point put where it is drawn already changes nothing and records
/// no undo step, and a `drawn` that is not a boolean is refused.
#[test]
fn points_sent_where_a_turned_key_is_drawn_land_there() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let (before, at) = (stored(&s, bar), drawn(&s, bar));
    let steps = undo_steps(&s);
    s.execute("path.moveAnchor", &json!({"id": bar.0, "anchor": 1, "x": at[1].x, "y": at[1].y, "drawn": true})).unwrap();
    assert_eq!((stored(&s, bar), undo_steps(&s)), (before.clone(), steps), "an anchor put where it is");
    assert!(s.execute("path.moveAnchor", &json!({"id": bar.0, "anchor": 1, "x": 0, "y": 0, "drawn": "yes"})).is_err());
    assert_eq!(stored(&s, bar), before, "a refused request changes nothing");

    // Both anchors of the drawn bottom edge, one at a time; the edge ends up level again.
    for (anchor, x) in [(1, 260.0), (2, 240.0)] {
        s.execute("path.moveAnchor", &json!({"id": bar.0, "anchor": anchor, "x": x, "y": 300, "drawn": true})).unwrap();
    }
    assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (0.0, 20.0)), "both anchors land");

    let end = drawn(&s, bar)[1];
    let to = Point::new(end.x, end.y + 5.0);
    s.execute("path.setHandle", &json!({"id": bar.0, "anchor": 1, "which": "out", "x": to.x, "y": to.y, "drawn": true})).unwrap();
    let handle = drawn_object(&s.doc().unwrap().doc, bar).unwrap().path_data().unwrap().subpaths[0].anchors[1].h_out;
    assert!(handle.distance(to) < 1e-6, "{handle:?} is not at {to:?}");
}

/// `drawn` leaves the numbers a command needs needed: a segment bend that misses half of its offset
/// is refused on a turned key too, except by `path.reshapeSegment`, which reads the rest as 0.
#[test]
fn half_an_offset_on_a_turned_key_is_read_as_without_the_turn() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let (before, steps) = (stored(&s, bar), undo_steps(&s));
    for half in ["dx", "dy"] {
        let mut p = json!({"id": bar.0, "segment": 1, "t": 0.5, "drawn": true});
        p[half] = json!(12);
        assert!(s.execute("addon.pen.reshape", &p).is_err(), "{half}");
        assert_eq!((stored(&s, bar), undo_steps(&s)), (before.clone(), steps), "a refused request changes nothing");
    }
    let bottom = |s: &Session| drawn_object(&s.doc().unwrap().doc, bar).unwrap().path_data().unwrap().bounds().unwrap().y1;
    let from = bottom(&s);
    s.execute("path.reshapeSegment", &json!({"id": bar.0, "segment": 1, "t": 0.5, "dy": 12, "drawn": true})).unwrap();
    assert!((bottom(&s) - from - 12.0).abs() < 1e-3, "the edge drawn lowest bends down by 12, not {}", bottom(&s) - from);
}

/// `path.reshapeSegment` with `drawn` bends the segments `with` lists by the offset the canvas shows,
/// those of a turned key too.
#[test]
fn segments_bent_together_move_alike_on_the_canvas() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (400.0, 400.0), (60.0, 20.0));
    let bottom = |s: &Session, id: NodeId| drawn_object(&s.doc().unwrap().doc, id).unwrap().path_data().unwrap().bounds().unwrap().y1;
    let from = [bottom(&s, plain), bottom(&s, bar)];
    let p = json!({"id": plain.0, "segment": 2, "t": 0.5, "dy": 12, "drawn": true, "with": [{"id": bar.0, "segment": 1}]});
    s.execute("path.reshapeSegment", &p).unwrap();
    for (id, from) in [plain, bar].into_iter().zip(from) {
        assert!((bottom(&s, id) - from - 12.0).abs() < 1e-3, "object {id} bends down by {}", bottom(&s, id) - from);
    }
}

/// A mesh point of a turned key slides to the canvas place it is sent to, along its line.
#[test]
fn a_mesh_point_of_a_turned_key_slides_to_where_it_is_sent() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    s.execute("object.mesh.create", &json!({"ids": [bar.0], "rows": 2, "cols": 4})).unwrap();
    let mesh = s.doc().unwrap().selection.objects[0];
    let point = |s: &Session| match &drawn_object(&s.doc().unwrap().doc, mesh).unwrap().kind {
        NodeKind::Mesh(m) => m.points[6].p,
        _ => panic!("not a mesh"),
    };
    // A quarter of the bar from its start: the row is drawn from the top down.
    assert_at(&[point(&s)], &[Point::new(250.0, 235.0)], "the drawn point");
    let p = json!({"id": mesh.0, "index": 6, "x": 250, "y": 240, "line": "row", "drawn": true});
    s.execute("object.mesh.slidePoint", &p).unwrap();
    let at = point(&s);
    assert!(at.distance(Point::new(250.0, 240.0)) < 0.1, "{at:?}");
}

/// Mesh points of a turned key and of a mesh outside the blend move by one offset on the canvas.
#[test]
fn one_offset_moves_mesh_points_of_keys_placed_in_different_ways() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let meshes: Vec<NodeId> = [bar, plain]
        .into_iter()
        .map(|id| {
            let made = s.execute("object.mesh.create", &json!({"ids": [id.0], "rows": 1, "cols": 1})).unwrap();
            made["ids"].as_array().and_then(|ids| ids.first()).and_then(Value::as_u64).map_or_else(|| id_of(&made), NodeId)
        })
        .collect();
    let points = |s: &Session, id: NodeId| match &drawn_object(&s.doc().unwrap().doc, id).unwrap().kind {
        NodeKind::Mesh(m) => m.points.iter().map(|q| q.p).collect::<Vec<_>>(),
        _ => panic!("not a mesh"),
    };
    let at: Vec<Vec<Point>> = meshes.iter().map(|id| points(&s, *id)).collect();
    // The points drawn lowest, whose edge moves along the spine.
    let lowest: Vec<Vec<usize>> = at
        .iter()
        .map(|at| {
            let y = at.iter().map(|p| p.y).fold(f64::MIN, f64::max);
            at.iter().enumerate().filter(|(_, p)| y - p.y < 1e-6).map(|(i, _)| i).collect()
        })
        .collect();
    let items: Vec<Value> = meshes.iter().zip(&lowest).map(|(id, points)| json!({"id": id.0, "points": points})).collect();
    let steps = undo_steps(&s);
    s.execute("object.mesh.movePoints", &json!({"items": items, "dx": 0, "dy": 24, "drawn": true})).unwrap();
    for ((id, at), moved) in meshes.iter().zip(&at).zip(&lowest) {
        assert_at(&points(&s, *id), &with_moved(at, moved, (0.0, 24.0)), "the picked points");
    }
    assert_eq!(undo_steps(&s), steps + 1);
}

mod objects;

/// Align to a key anchor of a turned key puts the other points where the canvas marks that anchor.
/// A point of the key that is drawn level with it stays exactly as it is stored.
#[test]
fn align_takes_points_to_where_the_key_anchor_of_a_turned_key_is_drawn() {
    for (params, picked, to) in [
        (json!({"horizontal": "left"}), &[1][..], Point::new(260.0, 320.0)),
        (json!({"vertical": "top"}), &[1, 2], Point::new(520.0, 280.0)),
        (json!({"horizontal": "center", "vertical": "center", "to": "auto"}), &[1], Point::new(260.0, 280.0)),
    ] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
        let mut want = drawn(&s, plain);
        want[2] = to;
        pick(&mut s, &[(bar, picked), (plain, &[2])]);
        s.execute("select.key", &json!({"id": bar.0, "anchor": [0, 1]})).unwrap();
        let (before, steps) = (stored(&s, bar), undo_steps(&s));
        s.execute("object.align", &params).unwrap();
        assert_at(&drawn(&s, plain), &want, &format!("{params}"));
        assert_eq!((stored(&s, bar), undo_steps(&s)), (before, steps + 1), "{params}");
    }
}

/// Points of a turned key align to a key anchor outside the blend, to each other and to the
/// artboard by where they are drawn, and the rest of the key stays in place.
#[test]
fn align_moves_the_points_of_a_turned_key_on_the_canvas() {
    for (params, y) in [
        (json!({"vertical": "top"}), 320.0),
        (json!({"vertical": "bottom", "to": "selection"}), 320.0),
        (json!({"vertical": "bottom", "to": "artboard", "artboard": 0}), 600.0),
    ] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
        let at = drawn(&s, bar);
        pick(&mut s, &[(bar, &[1, 2]), (plain, &[2])]);
        s.execute("select.key", &json!({"id": plain.0, "anchor": [0, 2]})).unwrap();
        let (before, steps) = (stored(&s, bar), undo_steps(&s));
        s.execute("object.align", &params).unwrap();
        assert_at(&drawn(&s, bar), &with_moved(&at, &[1, 2], (0.0, y - 280.0)), &format!("{params}"));
        assert_eq!(undo_steps(&s), steps + 1, "{params}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(stored(&s, bar), before, "one undo step");
    }
}

/// Both Distribute commands space the points of a turned key and of a path outside the blend by
/// where they are drawn, evenly or from the key anchor.
#[test]
fn distribute_spaces_the_points_of_a_turned_key_on_the_canvas() {
    for (command, params, key, [bar_y, plain_y]) in [
        ("object.distribute", json!({"vertical": "top"}), false, [270.0, 320.0]),
        ("object.distributeSpacing", json!({"axis": "vertical"}), false, [270.0, 320.0]),
        ("object.distribute", json!({"vertical": "top", "spacing": 30}), true, [250.0, 280.0]),
        ("object.distributeSpacing", json!({"axis": "vertical", "spacing": 30}), true, [250.0, 280.0]),
    ] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
        let (mut bar_at, mut plain_at) = (drawn(&s, bar), drawn(&s, plain));
        assert_at(&bar_at[..2], &[Point::new(260.0, 220.0), Point::new(260.0, 280.0)], "the drawn right edge");
        (bar_at[1].y, plain_at[2].y) = (bar_y, plain_y);
        pick(&mut s, &[(bar, &[0, 1]), (plain, &[2])]);
        if key {
            s.execute("select.key", &json!({"id": bar.0, "anchor": [0, 0]})).unwrap();
        }
        let steps = undo_steps(&s);
        s.execute(command, &params).unwrap();
        assert_at(&drawn(&s, bar), &bar_at, &format!("{command} {params}: the turned key"));
        assert_at(&drawn(&s, plain), &plain_at, &format!("{command} {params}: the other path"));
        assert_eq!(undo_steps(&s), steps + 1, "{command} {params}");
    }
}

/// Distribute from a key anchor outside the blend moves an edge of a turned key, whose other edge
/// stays in place. One undo step takes it back.
#[test]
fn distribute_leaves_the_rest_of_a_turned_key_in_place() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
    let mut want = drawn(&s, bar);
    (want[1].y, want[2].y) = (300.0, 310.0);
    pick(&mut s, &[(bar, &[1, 2]), (plain, &[2])]);
    s.execute("select.key", &json!({"id": plain.0, "anchor": [0, 2]})).unwrap();
    let before = stored(&s, bar);
    s.execute("object.distribute", &json!({"vertical": "top", "spacing": 10})).unwrap();
    assert_at(&drawn(&s, bar), &want, "10 pt apart above the key anchor at 320");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(stored(&s, bar), before, "one undo step");
}

/// With a turned key as the key object, points align to its drawn edges and are spaced from them.
#[test]
fn points_align_to_a_key_object_where_its_blend_draws_it() {
    for (command, params, to) in [
        ("object.align", json!({"horizontal": "left", "bounds": "geometric"}), Point::new(240.0, 320.0)),
        ("object.align", json!({"vertical": "bottom", "bounds": "geometric"}), Point::new(520.0, 280.0)),
        ("object.distributeSpacing", json!({"axis": "vertical", "spacing": 10, "bounds": "geometric"}), Point::new(520.0, 290.0)),
    ] {
        let mut s = session();
        let bar = quarter_turned_bar(&mut s);
        let plain = rect(&mut s, (500.0, 300.0), (40.0, 40.0));
        let mut want = drawn(&s, plain);
        want[2] = to;
        pick(&mut s, &[(plain, &[2])]);
        s.execute("select.add", &json!({"ids": [bar.0]})).unwrap();
        s.execute("select.key", &json!({"id": bar.0})).unwrap();
        let before = stored(&s, bar);
        s.execute(command, &params).unwrap();
        assert_at(&drawn(&s, plain), &want, &format!("{command} {params}"));
        assert_eq!(stored(&s, bar), before, "{command} {params}");
    }
}

/// Measure Closest Distance measures a turned key where the canvas draws it: the bar drawn from
/// x 240 is 30 pt from a path that ends at 210, and its stored outline 10 pt.
#[test]
fn the_closest_distance_to_a_turned_key_is_the_one_on_the_canvas() {
    let mut s = session();
    let bar = quarter_turned_bar(&mut s);
    let beside = rect(&mut s, (205.0, 250.0), (10.0, 10.0));
    let v = s.execute("addon.pathtools.closestDistance", &json!({"ids": [bar.0, beside.0]})).unwrap();
    assert!((v["distance"].as_f64().unwrap() - 30.0).abs() < 1e-6, "{v}");
}

/// Align to Artboard without a named one takes the artboard under the place an object inside a
/// turned key is drawn at.
#[test]
fn points_of_a_turned_key_align_to_the_artboard_they_are_drawn_on() {
    let mut s = session();
    let a = rect(&mut s, (50.0, 50.0), (20.0, 20.0));
    let large = rect(&mut s, (250.0, 250.0), (100.0, 100.0));
    let small = rect(&mut s, (270.0, 250.0), (10.0, 10.0));
    let key = id_of(&s.execute("object.group", &json!({"ids": [large.0, small.0]})).unwrap());
    blend_round(&mut s, (a, Point::new(50.0, 50.0)), (key, Point::new(250.0, 250.0)), &[Point::new(250.0, 50.0)]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mut below = doc.artboards[0].clone();
    doc.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 800.0, 260.0);
    below.rect = craft_geom::Rect::new(0.0, 260.0, 800.0, 600.0);
    doc.artboards.push(below);
    // Stored around (270, 250), drawn around (250, 270).
    let mut want = drawn(&s, small);
    assert_at(&want[..2], &[Point::new(255.0, 265.0), Point::new(255.0, 275.0)], "the drawn right edge");
    want[..2].iter_mut().for_each(|p| p.y = 260.0);
    pick(&mut s, &[(small, &[0, 1])]);
    s.execute("object.align", &json!({"vertical": "top", "to": "artboard"})).unwrap();
    assert_at(&drawn(&s, small), &want, "the top of the second artboard");
}
