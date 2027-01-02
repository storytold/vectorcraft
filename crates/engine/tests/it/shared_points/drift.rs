//! An edge of two shapes whose handles are a little apart counts as shared, and the edges that the pointer is over or
//! that are selected are marked in every shape.

use super::joined::quarters;
use super::*;
use craft_geom::{AnchorKind, CubicBez, ParamCurve};
use vectorcraft_tools::Overlay;

const NONE: Mods = Mods { alt: false, shift: false, cmd: false, ctrl: false, space: false };

/// [`quarters`] with the handles of the shapes to the right, to the left and below up to 1 pt off those of the same
/// curves of the shape they lie beside.
fn drifted() -> (Session, [NodeId; 4]) {
    let (mut s, [above, right, left, below]) = quarters();
    for (id, anchor, which, x, y) in [
        (right, 0, "out", 360.5, 270.8),
        (right, 1, "in", 440.125, 270.0),
        (left, 0, "out", 240.0, 329.0),
        (left, 1, "in", 160.6, 330.6),
        (below, 0, "out", 330.6, 360.6),
        (below, 2, "out", 210.0, 441.0),
    ] {
        run(&mut s, "path.setHandle", json!({"id": id, "anchor": anchor, "which": which, "x": x, "y": y, "independent": true}));
    }
    ready(&mut s);
    (s, [above, right, left, below])
}

/// The handles at the common point of [`drifted`] that lie on one curve end at one place.
fn one_handle_per_curve(s: &Session, [above, right, left, below]: [NodeId; 4]) {
    near(anchor(s, right, 0).h_out, anchor(s, above, 1).h_out.into());
    near(anchor(s, left, 0).h_out, anchor(s, above, 1).h_in.into());
    assert!(anchor(s, right, 0).h_in.distance(anchor(s, below, 0).h_out) <= 1.0);
}

/// A click on the common point picks it in each shape, and one handle there takes along those on the same curves.
#[test]
fn a_handle_drag_moves_every_handle_on_the_same_curves() {
    let (mut s, ids) = drifted();
    click(&mut s, (300.0, 300.0), NONE);
    assert_eq!(picked(&s, &ids), [[(0, 1)], [(0, 0)], [(0, 0)], [(0, 0)]]);
    let undo = undo_len(&s);
    drag(&mut s, (360.0, 270.0), (340.0, 360.0));
    assert!(anchor(&s, ids[0], 1).h_out.distance(Point::new(340.0, 360.0)) <= 1.0);
    assert!(anchor(&s, ids[0], 1).h_in.y < 290.0, "the other handle turns");
    one_handle_per_curve(&s, ids);
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
}

/// A bend moves the curve in both shapes, and the curve that the smooth point turns stays on its neighbor's.
#[test]
fn a_bend_keeps_the_curves_of_a_smooth_point_on_their_neighbors() {
    let (mut s, ids) = drifted();
    let was = anchor(&s, ids[0], 1);
    drag(&mut s, (400.0, 277.5), (400.0, 340.0));
    let now = anchor(&s, ids[0], 1);
    assert!(now.h_in.distance(was.h_in) > 5.0 && now.h_out.distance(was.h_out) > 5.0, "{now:?}");
    near(anchor(&s, ids[2], 0).h_out, now.h_in.into());
    assert!(anchor(&s, ids[1], 0).h_out.distance(now.h_out) <= 1.5);
}

fn drifted_curves(s: &Session, [above, right, _, _]: [NodeId; 4]) -> [CubicBez; 2] {
    [(above, 1), (right, 0)].map(|(id, seg)| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].segment(seg))
}

fn assert_shared_bend(before: [CubicBez; 2], after: [CubicBez; 2]) {
    let handles = |[a, b]: [CubicBez; 2]| [(a.p1, b.p1), (a.p2, b.p2)];
    for ((a, b), (moved_a, moved_b)) in handles(before).into_iter().zip(handles(after)) {
        assert!(moved_a.distance(a) > 5.0 && moved_b.distance(b) > 5.0);
        assert!(moved_a.distance(moved_b) <= a.distance(b) + 1e-6);
    }
}

/// A long bend keeps both edges close enough for another drag to move them together.
#[test]
fn keeping_handle_angles_does_not_pull_shared_curves_apart() {
    let (mut s, ids) = drifted();
    run(&mut s, "prefs.set", json!({"key": "reshapeKeepsHandleAngles", "value": true}));
    for dy in [100.0, 25.0] {
        let before = drifted_curves(&s, ids);
        let p = before[1].eval(0.5);
        drag(&mut s, p.into(), (p.x, p.y + dy));
        assert_shared_bend(before, drifted_curves(&s, ids));
    }
}

#[test]
fn keep_angles_turns_the_opposite_handle_of_a_smooth_follower() {
    let (mut s, ids) = drifted();
    let before = anchor(&s, ids[0], 1);
    run(
        &mut s,
        "path.reshapeSegment",
        json!({
            "id": ids[1], "segment": 0, "t": 0.5, "dx": 0, "dy": -60, "keepAngles": true,
            "with": [{"id": ids[0], "segment": 1}]
        }),
    );
    let after = anchor(&s, ids[0], 1);
    assert_eq!(after.kind, AnchorKind::Smooth);
    assert!(after.h_in.distance(before.h_in) > 0.1);
    let (incoming, outgoing) = (after.h_in - after.p, after.h_out - after.p);
    assert!(incoming.cross(outgoing).abs() < 1e-6 && incoming.dot(outgoing) < 0.0);
}

/// A nudge keeps the handle gaps from growing on a selected edge.
#[test]
fn nudging_a_shared_curve_does_not_pull_it_apart() {
    let (mut s, ids) = drifted();
    let before = drifted_curves(&s, ids);
    run(&mut s, "select.segments", json!({"id": ids[1], "segments": [[0, 0]], "mode": "add"}));
    run(&mut s, "object.nudge", json!({"dx": 100, "with": [{"id": ids[0], "segments": [[0, 1]]}]}));
    assert_shared_bend(before, drifted_curves(&s, ids));
}

/// A smooth follower turns its opposite handle until its moving handle flips.
#[test]
fn nudging_a_smooth_follower_turns_or_keeps_its_opposite_handle() {
    for dx in [20.0, -100.0] {
        let (mut s, [above, right, ..]) = drifted();
        let before = anchor(&s, above, 1);
        run(&mut s, "select.segments", json!({"id": right, "segments": [[0, 0]], "mode": "set"}));
        run(&mut s, "object.nudge", json!({"dx": dx, "with": [{"id": above, "segments": [[0, 1]]}]}));
        let after = anchor(&s, above, 1);
        let outgoing = after.h_out - after.p;
        let forward = outgoing.dot(before.h_out - before.p) > 0.0;
        assert_eq!(forward, dx > 0.0);
        if forward {
            let incoming = after.h_in - after.p;
            assert_eq!(after.kind, AnchorKind::Smooth);
            assert!(after.h_in.distance(before.h_in) > 0.01);
            assert!(incoming.cross(outgoing).abs() < 1e-6 && incoming.dot(outgoing) < 0.0);
        } else {
            assert_eq!((after.h_in, after.kind), (before.h_in, AnchorKind::Corner));
        }
    }
}

/// The last curve takes its neighbor's settled motion, including when the picked curve holds it still.
#[test]
fn a_nudge_follows_a_chain_of_nearby_curves() {
    for (dx, dy) in [(50, 0), (0, 50)] {
        let mut s = session();
        let curve = |y| json!([{"x": 100, "y": 100, "out": [160.0, y]}, {"x": 300, "y": 200, "in": [240, 200]}, {"x": 300, "y": 300}]);
        let [middle, last, picked] = [101.0, 102.0, 100.0].map(|y| shape(&mut s, curve(y)));
        let tips = |s: &Session| [picked, middle, last].map(|id| anchor(s, id, 0).h_out);
        run(&mut s, "select.segments", json!({"id": picked, "segments": [[0, 0]], "mode": "set"}));
        let before = tips(&s);
        let undo = undo_len(&s);
        run(
            &mut s,
            "object.nudge",
            json!({"dx": dx, "dy": dy, "with": [
                {"id": last, "segments": [[0, 0]]}, {"id": middle, "segments": [[0, 0]]}
            ]}),
        );
        let after = tips(&s);
        if dx == 0 {
            assert_eq!((after, undo_len(&s)), (before, undo));
        } else {
            let by = after[0] - before[0];
            assert!(by.hypot() > 1.0);
            for i in [1, 2] {
                near(after[i], (before[i] + by).into());
            }
        }
    }
}

#[test]
fn a_stationary_picked_curve_holds_its_listed_neighbor() {
    let mut s = session();
    let curve = |y| json!([{"x": 100, "y": 100, "out": [160.0, y]}, {"x": 300, "y": 200, "in": [240, 200]}, {"x": 300, "y": 300}]);
    let main = shape(&mut s, curve(100.0));
    let listed = shape(&mut s, curve(101.0));
    run(&mut s, "select.segments", json!({"id": main, "segments": [[0, 0]], "mode": "set"}));
    let before = (document(&s), undo_len(&s));
    run(&mut s, "object.nudge", json!({"dy": 50, "with": [{"id": listed, "segments": [[0, 0]]}]}));
    assert_eq!((document(&s), undo_len(&s)), before);
}

#[test]
fn keep_angles_bends_a_distant_reversed_segment_at_its_own_parameter() {
    let (mut s, ids) = drifted();
    let listed = shape(&mut s, json!([{"x": 800, "y": 300, "out": [740, 270]}, {"x": 600, "y": 300, "in": [660, 270]}, {"x": 600, "y": 500}]));
    let handles = |s: &Session| (anchor(s, listed, 0).h_out, anchor(s, listed, 1).h_in);
    let before = handles(&s);
    run(&mut s, "path.reshapeSegment", json!({"id": listed, "segment": 0, "t": 0.75, "dx": 15, "dy": 20, "keepAngles": true}));
    let expected = handles(&s);
    assert_ne!(expected, before);
    run(&mut s, "edit.undo", json!({}));
    run(
        &mut s,
        "path.reshapeSegment",
        json!({
            "id": ids[1], "segment": 0, "t": 0.25, "dx": 15, "dy": 20, "keepAngles": true,
            "with": [{"id": listed, "segment": 0, "reversed": true}]
        }),
    );
    assert_eq!(handles(&s), expected);
}

/// An Alt-click adds the point at one place in both shapes, on curves that run the same way and opposite ways, and the
/// point then moves in both.
#[test]
fn an_added_point_is_one_point_in_both_shapes() {
    // The curve of the shapes above and to the right, then that of the shapes to the right and below.
    for (at, on, i) in [((400.0, 277.5), [0, 1], [2, 1]), ((357.5, 400.0), [1, 3], [4, 1])] {
        let (mut s, ids) = drifted();
        let before = counts(&s, ids);
        let undo = undo_len(&s);
        click(&mut s, at, ALT);
        let mut added = before;
        on.iter().for_each(|&n: &usize| added[n] += 1);
        assert_eq!((counts(&s, ids), undo_len(&s)), (added, undo + 1), "{at:?}");
        let points = |s: &Session| [0, 1].map(|n| anchor(s, ids[on[n]], i[n]).p);
        let [a, b] = points(&s);
        near(a, b.into());
        assert!(a.distance(Point::from(at)) < 2.0, "{a:?}");
        drag(&mut s, a.into(), (a.x + 15.0, a.y - 10.0));
        let [moved, with] = points(&s);
        near(moved, (a.x + 15.0, a.y - 10.0));
        near(with, moved.into());
    }
}

/// Curves with the same ends and handles that are farther apart are two edges.
#[test]
fn a_curve_farther_away_is_another_edge() {
    let (mut s, ids) = quarters();
    run(&mut s, "path.setHandle", json!({"id": ids[1], "anchor": 0, "which": "out", "x": 360, "y": 274, "independent": true}));
    ready(&mut s);
    let before = counts(&s, ids);
    click(&mut s, (400.0, 278.8), ALT);
    assert_eq!(counts(&s, ids).iter().sum::<usize>(), before.iter().sum::<usize>() + 1);
}

/// `matchCurve` gives the listed segment the handles of the main one. A smooth point that is bent by that becomes a
/// corner, and a value that is not true or false is refused.
#[test]
fn match_curve_puts_a_listed_segment_on_the_main_one() {
    let (mut s, ids) = drifted();
    let params = |matches: Value| json!({"id": ids[1], "segment": 0, "t": 0.5, "with": [{"id": ids[0], "segment": 1, "matchCurve": matches}]});
    let before = (document(&s), undo_len(&s));
    let error = s.execute("path.insertAnchor", &params(json!(3))).unwrap_err().to_string();
    assert!(error.contains("`matchCurve` must be true or false"), "{error}");
    assert_eq!((document(&s), undo_len(&s)), before);
    run(&mut s, "path.insertAnchor", params(json!(true)));
    let (listed, main) = (anchor(&s, ids[0], 1), anchor(&s, ids[1], 0));
    near(listed.h_out, main.h_out.into());
    near(anchor(&s, ids[0], 2).p, anchor(&s, ids[1], 1).p.into());
    assert_eq!(listed.kind, AnchorKind::Corner);
    near(listed.h_in, (240.0, 330.0));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "path.insertAnchor", params(json!(false)));
    assert_eq!(anchor(&s, ids[0], 1).kind, AnchorKind::Smooth);
}

#[test]
fn match_curve_refuses_wrong_ends_without_an_edit() {
    let (mut s, ids) = drifted();
    run(&mut s, "edit.undo", json!({}));
    let snapshot = |s: &Session| {
        let st = s.doc().unwrap();
        (document(s), st.selection.clone(), st.history.undo.len(), st.history.redo.len())
    };
    let before = snapshot(&s);
    for (id, segment, reversed) in [(ids[2], 0, false), (ids[0], 1, true)] {
        let error = s
            .execute(
                "path.insertAnchor",
                &json!({
                    "id": ids[1], "segment": 0, "t": 0.5,
                    "with": [{"id": id, "segment": segment, "matchCurve": true, "reversed": reversed}]
                }),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("matchCurve requires coincident segment ends"), "{error}");
        assert_eq!(snapshot(&s), before);
    }
}

/// Matching a rounded path's side expands its Live Corners in the same undo step as the insertion.
#[test]
fn match_curve_warns_when_it_expands_live_corners_and_undo_restores_them() {
    use vectorcraft_doc::NodeKind;

    let mut s = session();
    let listed =
        NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 200, "height": 100, "radius": 10}))["id"].as_u64().unwrap());
    let (segment, side) = {
        let path = s.doc().unwrap().doc.node(listed).unwrap().path_data().unwrap();
        let sp = &path.subpaths[0];
        let segment = (0..sp.segment_count()).find(|&seg| sp.segment_is_line(seg)).unwrap();
        (segment, sp.segment(segment))
    };
    let along = side.p3 - side.p0;
    let handle = side.p0 + craft_geom::Vec2::new(-along.y, along.x) * 0.1;
    let main = shape(
        &mut s,
        json!([
            {"x": side.p0.x, "y": side.p0.y, "out": [handle.x, handle.y]},
            {"x": side.p3.x, "y": side.p3.y},
            {"x": 400, "y": 400}
        ]),
    );
    let live = |s: &Session| matches!(s.doc().unwrap().doc.node(listed).map(|n| &n.kind), Some(NodeKind::Path { live: Some(_), .. }));
    let (before, undo) = (document(&s), undo_len(&s));
    assert!(live(&s));
    let result = run(
        &mut s,
        "path.insertAnchor",
        json!({"id": main, "segment": 0, "t": 0.5,
        "with": [{"id": listed, "segment": segment, "matchCurve": true}]}),
    );
    assert!(result["warning"].is_string(), "{result}");
    assert!(!live(&s));
    assert_eq!(undo_len(&s), undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert!(live(&s));
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
}

/// Invalid segment indices on either path leave the edit and redo history intact.
#[test]
fn match_curve_refuses_missing_segments_without_an_edit() {
    let (mut s, [above, right, ..]) = drifted();
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.segments", json!({"id": right, "segments": [[0, 0]], "mode": "set"}));
    let snapshot = |s: &Session| {
        let st = s.doc().unwrap();
        (document(s), st.selection.clone(), st.history.undo.len(), st.history.redo.len())
    };
    let before = snapshot(&s);
    for (main, listed, message) in [(99, 1, "no such segment"), (0, 99, "no such listed segment")] {
        let error = s
            .execute(
                "path.insertAnchor",
                &json!({
                    "id": right, "segment": main, "t": 0.5, "with": [{"id": above, "segment": listed, "matchCurve": true}]
                }),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains(message), "{error}");
        assert_eq!(snapshot(&s), before);
    }
}

/// The second shape has both handles of the common point at one place. Of the two, the one on the shared curve follows.
#[test]
fn the_shared_curve_decides_which_of_two_handles_follows() {
    let mut s = session();
    let edited = shape(
        &mut s,
        json!([{"x": 300, "y": 300, "in": [240, 330], "out": [360, 300]}, {"x": 500, "y": 300, "in": [440, 270]}, {"x": 300, "y": 100}]),
    );
    let follower = shape(
        &mut s,
        json!([{"x": 300, "y": 300, "in": [360, 300], "out": [360, 300]}, {"x": 500, "y": 500}, {"x": 500, "y": 300, "out": [440, 270]}]),
    );
    let follow = json!([{"id": follower, "anchors": [[0, 0]]}]);
    run(&mut s, "path.setHandle", json!({"id": edited, "anchor": 0, "which": "out", "x": 350, "y": 250, "follow": follow}));
    let now = anchor(&s, follower, 0);
    assert!(now.h_in.distance((350.0, 250.0).into()) < 1e-6 && now.h_out.distance((360.0, 300.0).into()) < 1e-6, "{now:?}");
}

/// How thick the lines along edges are that `view` shows, thinnest first.
fn edge_marks(s: &mut Session, view: ViewInfo) -> Vec<f32> {
    let mut widths: Vec<f32> =
        s.overlays(view).iter().filter_map(|o| if let Overlay::Path { width, .. } = o { Some(*width) } else { None }).collect();
    widths.sort_by(f32::total_cmp);
    widths
}

/// Two edges on one line that lie on each other from x = 200 to x = 300. The edges are marked that the press picks,
/// adds an anchor to or, with Cmd/Ctrl and Alt, deletes.
#[test]
fn an_edge_that_overlaps_in_part_is_marked_where_the_press_acts_on_it() {
    let mut s = session();
    for (x, y) in [(100, 100), (200, 200)] {
        shape(&mut s, json!([{"x": x, "y": y}, {"x": x + 200, "y": y}, {"x": x + 200, "y": y + 100}, {"x": x, "y": y + 100}]));
    }
    ready(&mut s);
    let both = Mods { cmd: true, ..ALT };
    // One edge right after the other, so that what was found for the first is used again.
    for (at, mods, marked) in [(250.0, NONE, 2), (250.0, both, 1), (250.0, ALT, 2), (350.0, ALT, 1), (350.0, NONE, 2)] {
        pointer(&mut s, PointerKind::Move, (at, 200.0), mods);
        let marks = edge_marks(&mut s, view());
        // The edge that a click deletes has a mark of its own besides.
        assert_eq!(marks.iter().filter(|w| **w == 2.0).count(), marked, "{at}, {mods:?}: {marks:?}");
    }
}

/// The end of a line on another line marks that one while a drag of the end adds an anchor to it. With both selected,
/// the lines move together, and nothing is marked.
#[test]
fn a_line_that_moves_with_the_point_on_it_is_not_marked() {
    for (both, marked) in [(false, 1), (true, 0)] {
        let mut s = session();
        let [across, down] = [[(100, 150), (360, 150)], [(200, 150), (200, 300)]].map(|[a, b]| {
            let anchors = json!([{"x": a.0, "y": a.1}, {"x": b.0, "y": b.1}]);
            run(&mut s, "path.create", json!({"anchors": anchors, "closed": false}))["id"].clone()
        });
        ready(&mut s);
        run(&mut s, "select.set", json!({"ids": [across]}));
        if both {
            run(&mut s, "select.anchorsMany", json!({"items": [{"id": down, "anchors": [[0, 0]]}], "mode": "add"}));
        }
        pointer(&mut s, PointerKind::Move, (200.0, 150.0), NONE);
        let marks = edge_marks(&mut s, view());
        assert_eq!(marks.iter().filter(|w| **w == 2.0).count(), marked, "both selected: {both}: {marks:?}");
    }
}

/// Alt marks an edge only where its clip group shows the insertion point.
#[test]
fn add_hover_agrees_with_insertion_on_a_clipped_shared_edge() {
    for bottom in [200, 250] {
        let mut s = session();
        let clipped = shape(&mut s, json!([{"x": 200, "y": 100}, {"x": 300, "y": 100}, {"x": 300, "y": bottom}, {"x": 200, "y": bottom}]));
        let mask = shape(&mut s, json!([{"x": 180, "y": 90}, {"x": 320, "y": 90}, {"x": 320, "y": 150}, {"x": 180, "y": 150}]));
        run(&mut s, "select.set", json!({"ids": [clipped, mask]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        let front = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]));
        ready(&mut s);

        for (y, shown) in [(125.0, 2), (175.0, 1), (125.0, 2), (175.0, 1)] {
            pointer(&mut s, PointerKind::Move, (200.0, y), ALT);
            assert_eq!(edge_marks(&mut s, view()).len(), shown, "bottom={bottom}, y={y}");
        }
        click(&mut s, (200.0, 175.0), ALT);
        assert_eq!(counts(&s, [front, clipped]), [5, 4]);
        run(&mut s, "edit.undo", json!({}));
        click(&mut s, (200.0, 125.0), ALT);
        assert_eq!(counts(&s, [front, clipped]), [5, 5]);
    }
}

#[test]
fn add_hover_checks_the_clip_at_the_actual_insertion_point() {
    for (offset, added) in [(0.001, 0), (0.5, 1)] {
        let mut s = session();
        let clipped = shape(
            &mut s,
            json!([
                {"x": 300, "y": 200, "out": [240, 180]}, {"x": 100, "y": 100, "in": [160.0, 120.0 + offset]},
                {"x": 100, "y": 300}, {"x": 300, "y": 300}
            ]),
        );
        let mask = shape(&mut s, json!([{"x": 90, "y": 90}, {"x": 310, "y": 90}, {"x": 310, "y": 150.0002}, {"x": 90, "y": 150.0002}]));
        run(&mut s, "select.set", json!({"ids": [clipped, mask]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        let front = shape(
            &mut s,
            json!([
                {"x": 100, "y": 100, "out": [160, 120]}, {"x": 300, "y": 200, "in": [240, 180]},
                {"x": 300, "y": 90}, {"x": 100, "y": 90}
            ]),
        );
        ready(&mut s);

        let at = (200.0, 150.0);
        pointer(&mut s, PointerKind::Move, at, ALT);
        assert_eq!(edge_marks(&mut s, view()).len(), 1 + added, "offset={offset}");
        click(&mut s, at, ALT);
        assert_eq!(counts(&s, [front, clipped]), [5, 4 + added], "offset={offset}");
    }
}

/// The pointer over an edge marks it in every shape that has it. Selected edges have a thicker line in each shape.
/// Neither shows over a fill, with the edges hidden or with Direct Selection.
#[test]
fn hovered_and_selected_edges_are_marked_in_every_shape() {
    for (mut s, at) in [(map().0, (200.0, 150.0)), (drifted().0, (400.0, 277.5))] {
        pointer(&mut s, PointerKind::Move, at, NONE);
        let hovered = edge_marks(&mut s, view());
        assert_eq!(hovered.len(), 2, "{at:?}");
        assert!(edge_marks(&mut s, ViewInfo { edges: false, ..view() }).is_empty(), "{at:?}: the edges are hidden");
        pointer(&mut s, PointerKind::Move, (250.0, 250.0), NONE);
        assert!(edge_marks(&mut s, view()).is_empty(), "{at:?}: over a fill");
        click(&mut s, at, NONE);
        pointer(&mut s, PointerKind::Move, (250.0, 250.0), NONE);
        let selected = edge_marks(&mut s, view());
        assert_eq!(selected.len(), 2, "{at:?}");
        assert!(hovered.iter().all(|w| *w > 1.0 && *w < selected[0]), "{hovered:?} and {selected:?}");
        assert!(edge_marks(&mut s, ViewInfo { edges: false, ..view() }).is_empty(), "{at:?}: the edges are hidden");
        s.select_tool("directSelection", view()).unwrap();
        pointer(&mut s, PointerKind::Move, at, NONE);
        assert!(edge_marks(&mut s, view()).is_empty(), "{at:?}: with Direct Selection");
    }
}
