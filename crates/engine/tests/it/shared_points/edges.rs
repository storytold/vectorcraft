//! An anchor that lies on another shape's edge moves that edge too, an anchor on an edge that changes keeps its place on
//! it, and a press after a move acts on what is pressed.

use super::*;
use craft_geom::{ParamCurve, PathData};

const SHIFT: Mods = Mods { alt: false, shift: true, cmd: false, ctrl: false, space: false };

/// An open path through `points`.
fn line(s: &mut Session, points: &[(f64, f64)]) -> NodeId {
    let anchors: Vec<Value> = points.iter().map(|(x, y)| json!({"x": x, "y": y})).collect();
    NodeId(run(s, "path.create", json!({"anchors": anchors, "closed": false}))["id"].as_u64().unwrap())
}

/// The square from (100, 100) to (200, 200). Its edge 1 is the right one.
fn square(s: &mut Session) -> NodeId {
    shape(s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 200, "y": 200}, {"x": 100, "y": 200}]))
}

/// The [`square`] and a line whose first end is in the middle of its right edge, nothing selected.
fn square_and_line() -> (Session, [NodeId; 2]) {
    let mut s = session();
    let ids = [square(&mut s), line(&mut s, &[(200.0, 150.0), (300.0, 160.0)])];
    ready(&mut s);
    (s, ids)
}

fn path(s: &Session, id: NodeId) -> PathData {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
}

/// A session in which the journal of `s` was replayed.
fn replayed(s: &Session) -> Session {
    let mut again = Session::new();
    for (command, params) in &s.journal {
        again.replay(command, params).unwrap();
    }
    again
}

/// After a drag or an arrow key moved an edge, a press on the corner that a neighbor has at its end moves that corner in
/// each shape, and the rest of the edge and of the neighbor stays.
#[test]
fn a_press_after_an_edge_moved_acts_on_what_is_pressed() {
    let ways: [fn(&mut Session); _] = [
        |s| drag(s, (200.0, 150.0), (205.0, 150.0)),
        |s| {
            click(s, (200.0, 150.0), Mods::default());
            nudge(s, 5.0);
        },
    ];
    for (i, way) in ways.into_iter().enumerate() {
        let (mut s, ids) = map();
        way(&mut s);
        near(anchor(&s, ids[2], 1).p, (205.0, 200.0));
        assert_eq!(picked(&s, &ids[2..]), [vec![]], "way {i}: the corner below only moved along");
        drag(&mut s, (205.0, 200.0), (215.0, 230.0));
        for (id, corner) in ids.into_iter().zip([2, 3, 1]) {
            near(anchor(&s, id, corner).p, (215.0, 230.0));
        }
        near(anchor(&s, ids[0], 1).p, (205.0, 100.0));
        near(anchor(&s, ids[1], 0).p, (205.0, 100.0));
        assert_eq!(picked(&s, &ids), [[(0, 2)], [(0, 3)], [(0, 1)]], "way {i}");
    }
}

/// A neighbor with an edge of its own selected keeps just that one selected when a corner of it moves along.
#[test]
fn a_corner_that_moves_along_does_not_join_its_shapes_selected_edge() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 150.0), Mods::default());
    click(&mut s, (300.0, 250.0), SHIFT);
    drag(&mut s, (200.0, 150.0), (220.0, 150.0));
    near(anchor(&s, ids[2], 1).p, (220.0, 200.0));
    near(anchor(&s, ids[2], 2).p, (320.0, 200.0));
    near(anchor(&s, ids[1], 2).p, (320.0, 200.0));
    assert_eq!(picked(&s, &ids), [vec![(0, 1), (0, 2)], vec![(0, 0), (0, 3)], vec![(0, 2), (0, 3)]]);
    assert_eq!(s.doc().unwrap().selection.segments.get(&ids[2]), Some(&[(0, 2)].into()));
}

/// Shift adds the pressed corner to the edge selected before, and corners picked with a marquee move together.
#[test]
fn what_is_selected_together_moves_together() {
    let (mut s, ids) = map();
    drag(&mut s, (200.0, 150.0), (220.0, 150.0));
    click(&mut s, (300.0, 100.0), SHIFT);
    drag(&mut s, (220.0, 150.0), (230.0, 150.0));
    near(anchor(&s, ids[0], 1).p, (230.0, 100.0));
    near(anchor(&s, ids[1], 1).p, (310.0, 100.0));

    let (mut s, ids) = map();
    drag(&mut s, (190.0, 90.0), (210.0, 210.0));
    drag(&mut s, (200.0, 200.0), (210.0, 220.0));
    near(anchor(&s, ids[0], 1).p, (210.0, 120.0));
    near(anchor(&s, ids[2], 1).p, (210.0, 220.0));
}

/// The end of a line on a square's edge drags the edge to it with a new anchor there. That is one undo step, and the next
/// drag moves both without another anchor.
#[test]
fn an_anchor_on_an_edge_takes_the_edge_along() {
    let (mut s, ids) = square_and_line();
    let (before, undo) = (document(&s), undo_len(&s));
    drag(&mut s, (200.0, 150.0), (230.0, 170.0));
    near(anchor(&s, ids[1], 0).p, (230.0, 170.0));
    near(anchor(&s, ids[1], 1).p, (300.0, 160.0));
    let corners = |s: &Session| path(s, ids[0]).anchors().map(|(_, _, a)| (a.p.x.round(), a.p.y.round())).collect::<Vec<_>>();
    assert_eq!(corners(&s), [(100.0, 100.0), (200.0, 100.0), (230.0, 170.0), (200.0, 200.0), (100.0, 200.0)]);
    assert_eq!(anchors_at(&s, (230.0, 170.0)), 2);
    assert_eq!(picked(&s, &ids), [[(0, 2)], [(0, 0)]], "both are the point pressed");
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    drag(&mut s, (230.0, 170.0), (240.0, 150.0));
    assert_eq!((counts(&s, ids), anchors_at(&s, (240.0, 150.0))), ([5, 2], 2));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(document(&s), before);
}

/// A click, a drag that ends where it began, Escape and a second finger leave no anchor on the edge.
#[test]
fn an_edge_gets_no_anchor_without_a_move() {
    let ways: [fn(&mut Session); _] = [
        |s| click(s, (200.0, 150.0), Mods::default()),
        |s| {
            for (kind, at) in [
                (PointerKind::Down, (200.0, 150.0)),
                (PointerKind::Drag, (230.0, 170.0)),
                (PointerKind::Drag, (200.0, 150.0)),
                (PointerKind::Up, (200.0, 150.0)),
            ] {
                pointer(s, kind, at, Mods::default());
            }
        },
        |s| {
            pointer(s, PointerKind::Down, (200.0, 150.0), Mods::default());
            pointer(s, PointerKind::Drag, (230.0, 170.0), Mods::default());
            s.tool_key(ToolKey::Escape, Mods::default(), view()).unwrap();
        },
        |s| {
            pointer(s, PointerKind::Down, (200.0, 150.0), Mods::default());
            pointer(s, PointerKind::Drag, (230.0, 170.0), Mods::default());
            s.drop_tool_press(view()).unwrap();
        },
    ];
    for (i, way) in ways.into_iter().enumerate() {
        for real_time in [true, false] {
            let (mut s, _) = square_and_line();
            s.prefs.real_time_drawing = real_time;
            let (before, undo) = (document(&s), undo_len(&s));
            way(&mut s);
            assert_eq!((document(&s), undo_len(&s)), (before, undo), "way {i}, real time {real_time}");
        }
    }
}

/// Both ends of a line on one circle take it along, and Transform Again moves the same points on.
#[test]
fn both_ends_of_a_line_take_one_circle_along() {
    let mut s = session();
    let circle = NodeId(run(&mut s, "shape.ellipse", json!({"x": 100, "y": 100, "width": 200, "height": 200}))["id"].as_u64().unwrap());
    let across = 100.0 * 30f64.to_radians().cos();
    let ends = [(200.0 + across, 150.0), (200.0 - across, 250.0)];
    let chord = line(&mut s, &ends);
    ready(&mut s);
    run(&mut s, "select.set", json!({"ids": [chord]}));
    let undo = undo_len(&s);
    nudge(&mut s, 5.0);
    for (x, y) in ends {
        assert_eq!(anchors_at(&s, (x + 5.0, y)), 2);
    }
    assert_eq!((counts(&s, [circle]), undo_len(&s)), ([6], undo + 1));
    assert_eq!(s.doc().unwrap().selection.objects, [chord]);
    run(&mut s, "object.transformAgain", json!({}));
    for (x, y) in ends {
        assert_eq!(anchors_at(&s, (x + 10.0, y)), 2);
    }
    assert_eq!(counts(&s, [circle]), [6]);
}

/// Two lines that end on one edge each get an anchor there, in the order of the edge.
#[test]
fn several_ends_on_one_edge_get_an_anchor_each() {
    let mut s = session();
    let host = square(&mut s);
    let lines = [180.0, 120.0].map(|y| line(&mut s, &[(200.0, y), (300.0, y)]));
    ready(&mut s);
    run(&mut s, "select.anchorsMany", json!({"items": lines.map(|id| json!({"id": id, "anchors": [[0, 0]]}))}));
    nudge(&mut s, 5.0);
    near(anchor(&s, host, 2).p, (205.0, 120.0));
    near(anchor(&s, host, 3).p, (205.0, 180.0));
    assert_eq!((counts(&s, [host]), picked(&s, &[host])), ([6], vec![vec![(0, 2), (0, 3)]]));
}

/// An end a hundredth of a point from a corner of the edge takes that corner along and adds no anchor.
#[test]
fn an_end_next_to_a_corner_takes_that_corner() {
    let mut s = session();
    let ids = [square(&mut s), line(&mut s, &[(200.0, 199.99), (300.0, 210.0)])];
    ready(&mut s);
    run(&mut s, "select.anchors", json!({"id": ids[1], "anchors": [[0, 0]], "mode": "set"}));
    nudge(&mut s, 5.0);
    near(anchor(&s, ids[0], 2).p, (205.0, 200.0));
    assert_eq!(counts(&s, ids), [4, 2]);
}

/// The closing edge of a square, one in a group, one of a compound path, one of a live rectangle and one of a rectangle
/// with Live Corners each get an anchor.
#[test]
fn an_edge_of_every_kind_of_path_gets_an_anchor() {
    let rectangle = |s: &mut Session, radius: u32| {
        run(s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100, "radius": radius}));
    };
    let hosts: [(&str, &dyn Fn(&mut Session)); _] = [
        ("closing edge", &|s| {
            square(s);
        }),
        ("group", &|s| {
            let ids = [square(s), line(s, &[(400.0, 400.0), (500.0, 400.0)])];
            run(s, "select.set", json!({"ids": ids}));
            run(s, "object.group", json!({}));
        }),
        ("compound path", &|s| {
            let ids = [square(s), shape(s, json!([{"x": 140, "y": 130}, {"x": 160, "y": 130}, {"x": 160, "y": 150}]))];
            run(s, "select.set", json!({"ids": ids}));
            run(s, "object.compoundPath.make", json!({}));
        }),
        ("live rectangle", &|s| rectangle(s, 0)),
        ("Live Corners", &|s| rectangle(s, 10)),
    ];
    for (kind, host) in hosts {
        let mut s = session();
        host(&mut s);
        line(&mut s, &[(100.0, 150.0), (50.0, 160.0)]);
        ready(&mut s);
        drag(&mut s, (100.0, 150.0), (90.0, 170.0));
        assert_eq!((anchors_at(&s, (90.0, 170.0)), anchors_at(&s, (100.0, 150.0))), (2, 0), "{kind}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(anchors_at(&s, (100.0, 150.0)), 1, "{kind}: undo takes the new anchor away");
    }
}

/// A path that only crosses the edge, a locked shape and a hidden one get no anchor.
#[test]
fn an_edge_that_takes_no_part_gets_no_anchor() {
    let crossing: &[(f64, f64)] = &[(150.0, 120.0), (200.0, 150.0), (250.0, 180.0)];
    let ending: &[(f64, f64)] = &[(100.0, 40.0), (200.0, 150.0)];
    for (points, props) in [(crossing, json!({"locked": false})), (ending, json!({"locked": true})), (ending, json!({"visible": false}))] {
        let mut s = session();
        let ids = [square(&mut s), line(&mut s, points)];
        let mut p = props;
        p["id"] = json!(ids[0]);
        let host = p.clone();
        run(&mut s, "layer.setProps", p);
        ready(&mut s);
        run(&mut s, "select.anchors", json!({"id": ids[1], "anchors": [[0, 1]], "mode": "set"}));
        nudge(&mut s, 5.0);
        near(anchor(&s, ids[1], 1).p, (205.0, 150.0));
        assert_eq!(path(&s, ids[0]), path(&square_and_line().0, ids[0]), "{host}");
    }
}

/// The curve keeps its shape on both sides of the anchor that it gets.
#[test]
fn a_new_anchor_does_not_bend_the_curve() {
    let mut s = session();
    let [host, _] = curved_edge(&mut s);
    let before = path(&s, host).subpaths[0].segment(1);
    let at = before.eval(0.3);
    let id = line(&mut s, &[at.into(), (400.0, 150.0)]);
    run(&mut s, "select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"}));
    let tiny = 1e-5;
    run(&mut s, "path.moveAnchors", json!({"dx": tiny, "dy": 0, "with": [{"id": host, "splits": [[0, 1, at.x, at.y]]}]}));
    let now = path(&s, host);
    for t in [0.25, 0.5, 0.75] {
        let (first, second) = (now.subpaths[0].segment(1).eval(t), now.subpaths[0].segment(2).eval(t));
        assert!(first.distance(before.eval(0.3 * t)) < 2.0 * tiny, "{t} of the first part: {first:?}");
        assert!(second.distance(before.eval(0.3 + 0.7 * t)) < 2.0 * tiny, "{t} of the second part: {second:?}");
    }
}

/// The end of a line on an edge stays in its middle when the edge moves in a drag and with an arrow key, and when one of
/// its corners is dragged. The edge gets no anchor, and the line joins no selection.
#[test]
fn an_end_on_an_edge_that_moves_keeps_its_place() {
    let ways: [(fn(&mut Session), (f64, f64)); _] = [
        (|s| drag(s, (200.0, 120.0), (220.0, 120.0)), (220.0, 150.0)),
        (
            |s| {
                click(s, (200.0, 120.0), Mods::default());
                nudge(s, 5.0);
            },
            (205.0, 150.0),
        ),
        (|s| drag(s, (200.0, 100.0), (220.0, 80.0)), (210.0, 140.0)),
    ];
    for (way, at) in ways {
        let (mut s, ids) = square_and_line();
        let (before, undo) = (document(&s), undo_len(&s));
        way(&mut s);
        near(anchor(&s, ids[1], 0).p, at);
        near(anchor(&s, ids[1], 1).p, (300.0, 160.0));
        assert_eq!((counts(&s, ids), picked(&s, &ids[1..])), ([4, 2], vec![vec![]]), "{at:?}");
        assert_eq!(undo_len(&s), undo + 1, "{at:?}: one undo step");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(document(&s), before, "{at:?}");
    }
}

/// A shape with a curved edge and a line whose first end is in the middle of that edge, nothing selected.
fn curve_and_line() -> (Session, [NodeId; 2]) {
    let mut s = session();
    let curved = json!([{"x": 100, "y": 100}, {"x": 200, "y": 100, "out": [240, 130]}, {"x": 200, "y": 200, "in": [240, 170]}, {"x": 100, "y": 200}]);
    let host = shape(&mut s, curved);
    let id = line(&mut s, &[(230.0, 150.0), (400.0, 150.0)]);
    ready(&mut s);
    (s, [host, id])
}

/// The end of a line in the middle of a curve stays there when the curve is bent and when one of its handles is dragged,
/// and a replay of the journal gives the same drawing.
#[test]
fn an_end_on_a_curve_that_bends_keeps_its_place() {
    let ways: [fn(&mut Session); _] = [
        |s| drag(s, (222.5, 124.0625), (242.5, 124.0625)),
        |s| {
            click(s, (200.0, 100.0), Mods::default());
            drag(s, (240.0, 130.0), (270.0, 110.0));
        },
    ];
    for (i, way) in ways.into_iter().enumerate() {
        let (mut s, [host, id]) = curve_and_line();
        way(&mut s);
        let middle = path(&s, host).subpaths[0].segment(1).eval(0.5);
        assert!(middle.distance(Point::new(230.0, 150.0)) > 5.0, "way {i}: the curve bends");
        near(anchor(&s, id, 0).p, middle.into());
        assert_eq!(counts(&s, [host, id]), [4, 2], "way {i}");
        let again = replayed(&s);
        assert_eq!([host, id].map(|id| path(&again, id)), [host, id].map(|id| path(&s, id)), "way {i}");
    }
}

/// A drag that adds an anchor to an edge replays from the journal.
#[test]
fn a_drag_that_adds_an_anchor_replays() {
    let (mut s, ids) = square_and_line();
    drag(&mut s, (200.0, 150.0), (230.0, 170.0));
    let again = replayed(&s);
    assert_eq!(anchors_at(&again, (230.0, 170.0)), 2);
    assert_eq!(ids.map(|id| path(&again, id)), ids.map(|id| path(&s, id)));
}

/// A line that ends on a line that ends on the edge goes along with it.
#[test]
fn ends_on_edges_that_follow_keep_their_places_too() {
    let mut s = session();
    let host = square(&mut s);
    let first = line(&mut s, &[(200.0, 150.0), (300.0, 150.0)]);
    let second = line(&mut s, &[(250.0, 150.0), (250.0, 250.0)]);
    ready(&mut s);
    drag(&mut s, (200.0, 120.0), (220.0, 120.0));
    near(anchor(&s, first, 0).p, (220.0, 150.0));
    near(anchor(&s, second, 0).p, (260.0, 150.0));
    near(anchor(&s, second, 1).p, (250.0, 250.0));
    assert_eq!(counts(&s, [host, first, second]), [4, 2, 2]);
}

/// An anchor found in the first round also records an edge that starts following in a later round.
#[test]
fn a_follower_lists_edges_found_in_later_rounds() {
    let mut s = session();
    let host = square(&mut s);
    let first = line(&mut s, &[(200.0, 150.0), (300.0, 150.0)]);
    let other = line(&mut s, &[(250.0, 100.0), (250.0, 200.0)]);
    let second = line(&mut s, &[(250.0, 150.0), (260.0, 160.0)]);
    ready(&mut s);
    let items = json!([
        {"id": host, "anchors": [[0, 1], [0, 2]]},
        {"id": other, "anchors": [[0, 0]]}
    ]);
    run(&mut s, "select.anchorsMany", json!({"items": items}));
    let with = s.tool_nudged_along(view());
    let item = with.iter().find(|item| item["id"] == json!(second)).unwrap();
    let entries = item["onEdges"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.contains(&json!([0, 0, other, 0, 0])));
    assert!(entries.contains(&json!([0, 0, first, 0, 0])));
}

/// Of two anchors that one shape gets, only the one listed to join the selection is selected.
#[test]
fn a_shape_with_two_new_anchors_joins_with_one() {
    let (mut s, [host, id]) = square_and_line();
    run(&mut s, "select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"}));
    let with = json!([{"id": host, "splits": [[0, 1, 200, 150]]}, {"id": host, "splits": [[0, 3, 100, 150]], "select": false}]);
    run(&mut s, "path.moveAnchors", json!({"dx": 5, "dy": 0, "with": with}));
    near(anchor(&s, host, 2).p, (205.0, 150.0));
    near(anchor(&s, host, 5).p, (105.0, 150.0));
    assert_eq!(picked(&s, &[host]), [[(0, 2)]]);
}

/// Transform Again of an arrow key that added an anchor to an edge adds one for another point selected then.
#[test]
fn transform_again_adds_an_anchor_for_the_point_selected_then() {
    let mut s = session();
    let host = square(&mut s);
    let ids = [120.0, 180.0].map(|y| line(&mut s, &[(200.0, y), (300.0, y)]));
    ready(&mut s);
    run(&mut s, "select.anchors", json!({"id": ids[0], "anchors": [[0, 0]], "mode": "set"}));
    nudge(&mut s, 5.0);
    assert_eq!(counts(&s, [host]), [5]);
    // A quarter of the way from the corner that stays to the new anchor.
    near(anchor(&s, ids[1], 0).p, (201.25, 180.0));
    run(&mut s, "select.anchors", json!({"id": ids[1], "anchors": [[0, 0]], "mode": "set"}));
    run(&mut s, "object.transformAgain", json!({}));
    assert_eq!((counts(&s, [host]), anchors_at(&s, (206.25, 180.0))), ([6], 2));
}

/// A selected split found in Outline view makes Transform Again look behind clipping masks too.
#[test]
fn transform_again_repeats_a_selected_split_in_outline_view() {
    let (mut s, [first, first_tip]) = square_and_line();
    let clipped = shape(&mut s, json!([{"x": 300, "y": 300}, {"x": 400, "y": 300}, {"x": 400, "y": 400}, {"x": 300, "y": 400}]));
    let mask = shape(&mut s, json!([{"x": 310, "y": 310}, {"x": 380, "y": 310}, {"x": 380, "y": 390}, {"x": 310, "y": 390}]));
    run(&mut s, "select.set", json!({"ids": [clipped, mask]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    let second_tip = line(&mut s, &[(400.0, 350.0), (450.0, 350.0)]);
    ready(&mut s);

    run(&mut s, "select.anchors", json!({"id": first_tip, "anchors": [[0, 0]], "mode": "set"}));
    let outline = ViewInfo { outline: true, ..view() };
    let with = s.tool_nudged_along(outline);
    run(&mut s, "object.nudge", json!({"dx": 5, "dy": 0, "with": with}));
    assert_eq!(counts(&s, [first, clipped]), [5, 4]);
    assert_eq!(picked(&s, &[first]), [[(0, 2)]]);

    run(&mut s, "select.anchors", json!({"id": second_tip, "anchors": [[0, 0]], "mode": "set"}));
    assert!(s.tool_nudged_along(view()).is_empty());
    run(&mut s, "object.transformAgain", json!({}));
    assert_eq!(counts(&s, [clipped]), [5]);
    let tip = anchor(&s, second_tip, 0).p;
    near(tip, (405.0, 350.0));
    near(anchor(&s, clipped, 2).p, tip.into());
}

/// An anchor listed twice follows its named edge once.
#[test]
fn an_anchor_follows_the_edge_it_lies_on_once() {
    let (mut s, [host, id]) = square_and_line();
    run(&mut s, "select.anchors", json!({"id": host, "anchors": [[0, 1], [0, 2]], "mode": "set"}));
    let on_edges = json!([[0, 0, host, 0, 1]]);
    let with = json!([{"id": id, "onEdges": on_edges}, {"id": id, "onEdges": on_edges, "select": false}]);
    run(&mut s, "path.moveAnchors", json!({"dx": 10, "dy": 0, "with": with}));
    near(anchor(&s, id, 0).p, (210.0, 150.0));
}

/// A follower stays on the stationary side of a rectangle a tenth of a point wide.
#[test]
fn a_follower_stays_on_its_side_of_a_thin_rectangle() {
    let mut s = session();
    let host = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 100.1, "y": 100}, {"x": 100.1, "y": 200}, {"x": 100, "y": 200}]));
    let id = line(&mut s, &[(100.0, 150.0), (50.0, 150.0)]);
    run(&mut s, "select.anchors", json!({"id": host, "anchors": [[0, 1], [0, 2]], "mode": "set"}));
    let with = json!([{"id": id, "onEdges": [[0, 0, host, 0, 3]]}]);
    run(&mut s, "path.moveAnchors", json!({"dx": 10, "dy": 0, "with": with}));
    near(anchor(&s, host, 1).p, (110.1, 100.0));
    near(anchor(&s, id, 0).p, (100.0, 150.0));
}

/// The follower is within reach of the original edge and keeps its place between the two cuts.
#[test]
fn an_anchor_follows_the_piece_between_two_splits() {
    let mut s = session();
    let host = square(&mut s);
    let picked = line(&mut s, &[(300.0, 150.0), (400.0, 150.0)]);
    let follower = line(&mut s, &[(200.015, 150.0), (220.0, 150.0)]);
    run(&mut s, "select.anchors", json!({"id": picked, "anchors": [[0, 0]], "mode": "set"}));
    let with = json!([
        {"id": host, "splits": [[0, 1, 200, 120], [0, 1, 200, 180]]},
        {"id": follower, "onEdges": [[0, 0, host, 0, 1]]}
    ]);
    run(&mut s, "path.moveAnchors", json!({"dx": 10, "dy": 0, "with": with}));
    assert_eq!(counts(&s, [host]), [6]);
    near(anchor(&s, host, 2).p, (210.0, 120.0));
    near(anchor(&s, host, 3).p, (210.0, 180.0));
    near(anchor(&s, follower, 0).p, (210.015, 150.0));
}

/// A split right at an end of the edge moves the corner there.
#[test]
fn a_split_at_an_end_takes_the_corner() {
    for (y, corner) in [(100, 1), (200, 2)] {
        let (mut s, [host, id]) = square_and_line();
        run(&mut s, "select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"}));
        run(&mut s, "path.moveAnchors", json!({"dx": 5, "dy": 0, "with": [{"id": host, "splits": [[0, 1, 200, y]]}]}));
        near(anchor(&s, host, corner).p, (205.0, f64::from(y)));
        assert_eq!(counts(&s, [host]), [4]);
    }
}

/// An end on the side of a rectangle with Live Corners stays on that side when a corner next to it becomes straight.
#[test]
fn an_end_beside_a_live_corner_that_straightens_stays_on_its_side() {
    let mut s = session();
    let host = NodeId(run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100, "radius": 10}))["id"].as_u64().unwrap());
    let id = line(&mut s, &[(200.0, 150.0), (300.0, 160.0)]);
    let arc: Vec<[usize; 2]> =
        path(&s, host).anchors().filter(|(_, _, a)| a.p.distance(Point::new(200.0, 100.0)) < 15.0).map(|(si, ai, _)| [si, ai]).collect();
    assert_eq!(arc.len(), 2);
    let sp = &path(&s, host).subpaths[0];
    let edge =
        (0..sp.segment_count()).find(|&seg| vectorcraft_tools::shared::place_on_edge(&sp.segment(seg), Point::new(200.0, 150.0)).is_some()).unwrap();
    run(&mut s, "select.anchors", json!({"id": host, "anchors": arc, "mode": "set"}));
    // The corner goes to the middle of the line between the corners beside it.
    run(&mut s, "path.moveAnchors", json!({"dx": -50, "dy": 50, "with": [{"id": id, "onEdges": [[0, 0, host, 0, edge]], "select": false}]}));
    assert!(path(&s, host).anchors().count() < 8, "the corner has no arc");
    let end = anchor(&s, id, 0).p;
    assert!((end.x - end.y).abs() < 1e-6 && (150.0..200.0).contains(&end.x), "{end:?}");
}

/// Points on both sides of an edge at one place get one anchor.
#[test]
fn points_across_an_edge_get_one_anchor() {
    let (mut s, [host, id]) = square_and_line();
    run(&mut s, "select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"}));
    let with = json!([{"id": host, "splits": [[0, 1, 200.015, 150], [0, 1, 199.985, 150]]}]);
    run(&mut s, "path.moveAnchors", json!({"dx": 5, "dy": 0, "with": with}));
    assert_eq!(counts(&s, [host]), [5]);
}

/// The edge that a dragged point pulls along does not attract the point.
#[test]
fn a_dragged_point_does_not_snap_to_the_edge_it_pulls() {
    let mut s = session();
    let host = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 300, "y": 180}, {"x": 100, "y": 260}]));
    let id = line(&mut s, &[(200.0, 140.0), (260.0, 60.0)]);
    ready(&mut s);
    let guided = ViewInfo { smart_guides: true, ..view() };
    // 2 pt from the edge.
    let to = (249.26, 161.86);
    for (kind, (x, y)) in [(PointerKind::Down, (200.0, 140.0)), (PointerKind::Drag, (225.0, 155.0)), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        s.pointer(&PointerEvent::new(kind, x, y), guided).unwrap();
    }
    near(anchor(&s, id, 0).p, to);
    near(anchor(&s, host, 1).p, to);
}

/// Bad `splits` and `onEdges` are refused, and nothing changes.
#[test]
fn bad_lists_of_edges_are_refused() {
    let (mut s, [host, id]) = square_and_line();
    run(&mut s, "select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"}));
    let (before, undo) = (document(&s), undo_len(&s));
    for (mut item, message) in [
        (json!({"splits": 3}), "`splits` must be an array"),
        (json!({"splits": [[0, 1, 200]]}), "`splits` must be an array"),
        (json!({"splits": [[0, 1, 200, "150"]]}), "`splits` must be an array"),
        (json!({"splits": [[0, 9, 200, 150]]}), "with[0]: no such segment"),
        (json!({"splits": [[0, 1, 205, 150]]}), "is not on segment 1"),
        (json!({"onEdges": 3}), "`onEdges` must be an array"),
        (json!({"onEdges": [[0, 9, host, 0, 1]]}), "with[0]: no such anchor in `onEdges`"),
        (json!({"onEdges": [[0, 1, host, 0, 9]]}), "with[0]: no such edge in `onEdges`"),
        (json!({"split": []}), "unknown parameter `with[0].split`"),
    ] {
        item["id"] = json!(host);
        for command in ["path.moveAnchors", "object.nudge"] {
            let p = json!({"dx": 5, "dy": 0, "with": [item]});
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains(message), "{command} {p}: {error}");
            assert_eq!((document(&s), undo_len(&s)), (before.clone(), undo), "{command} {p}");
        }
    }
    let p = json!({"id": host, "segment": 1, "dx": 10, "dy": 0, "follow": [{"id": id, "onEdges": [[0, 9, host, 0, 1]]}]});
    let error = s.execute("path.reshapeSegment", &p).unwrap_err().to_string();
    assert!(error.contains("follow[0]: no such anchor in `onEdges`"), "{error}");
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
}

#[test]
fn a_follower_off_its_named_edge_is_refused() {
    let (mut s, [host, id]) = square_and_line();
    run(&mut s, "select.anchors", json!({"id": host, "anchors": [[0, 1], [0, 2]], "mode": "set"}));
    let (before, undo) = (document(&s), undo_len(&s));
    let with = json!([{"id": id, "onEdges": [[0, 0, host, 0, 3]]}]);
    let error = s.execute("path.moveAnchors", &json!({"dx": 10, "dy": 0, "with": with})).unwrap_err().to_string();
    assert!(error.contains("anchor in `onEdges` is not on segment"), "{error}");
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
    s.begin_interaction("Move").unwrap();
    s.preview("path.moveAnchors", &json!({"dx": 10, "dy": 0, "with": with})).unwrap();
    s.commit_interaction().unwrap();
    near(anchor(&s, host, 1).p, (210.0, 100.0));
    near(anchor(&s, id, 0).p, (200.0, 150.0));
    assert_eq!(document(&replayed(&s)), document(&s));
}

#[test]
fn an_item_missing_anchors_is_refused_beside_a_valid_split() {
    let (mut s, [host, id]) = square_and_line();
    run(&mut s, "select.anchors", json!({"id": id, "anchors": [[0, 0]], "mode": "set"}));
    let (before, undo) = (document(&s), undo_len(&s));
    let with = json!([{"id": host, "splits": [[0, 1, 200, 150]]}, {"id": id}]);
    let error = s.execute("path.moveAnchors", &json!({"dx": 10, "dy": 0, "with": with})).unwrap_err().to_string();
    assert!(error.contains("anchors"), "{error}");
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
}

/// A move that the pixel grid takes back leaves the edges that it lists alone.
#[test]
fn a_move_the_pixel_grid_takes_back_changes_no_edge() {
    let mut s = session();
    let [selected, joined] = [100, 200].map(|x| run(&mut s, "shape.rectangle", json!({"x": x, "y": 100, "width": 100, "height": 100}))["id"].clone());
    run(&mut s, "object.setPixelAligned", json!({"ids": [selected, joined]}));
    let top = json!([[0, 0], [0, 1]]);
    run(&mut s, "select.anchors", json!({"id": selected, "anchors": top, "mode": "set"}));
    let (before, undo) = (document(&s), undo_len(&s));
    // The point is next to a corner, which takes its place.
    let with = json!([{"id": joined, "anchors": top, "splits": [[0, 0, 200.01, 100]]}]);
    run(&mut s, "path.moveAnchors", json!({"dx": 0, "dy": 0.2, "with": with}));
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
}
