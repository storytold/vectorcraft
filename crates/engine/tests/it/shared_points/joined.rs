//! Shapes that touch stay together: the handles that neighbors share follow a turned one, and a shape moved whole
//! takes the points of its neighbors along.

use super::*;
use craft_geom::AnchorKind;

const NONE: Mods = Mods { alt: false, shift: false, cmd: false, ctrl: false, space: false };

/// Four shapes that meet at (300, 300), above, right, left and below. The one above has a smooth anchor there, and
/// its two curves there are shared with the ones to the right and to the left. Those have corners there and share
/// their other curves with the one below.
pub(super) fn quarters() -> (Session, [NodeId; 4]) {
    let mut s = session();
    let shapes = [
        json!([
            {"x": 100, "y": 300, "out": [160, 330]}, {"x": 300, "y": 300, "in": [240, 330], "out": [360, 270], "smooth": true},
            {"x": 500, "y": 300, "in": [440, 270]}, {"x": 500, "y": 100}, {"x": 100, "y": 100},
        ]),
        json!([
            {"x": 300, "y": 300, "in": [330, 360], "out": [360, 270]}, {"x": 500, "y": 300, "in": [440, 270]},
            {"x": 500, "y": 500}, {"x": 400, "y": 500, "out": [390, 440]},
        ]),
        json!([
            {"x": 300, "y": 300, "in": [270, 360], "out": [240, 330]}, {"x": 100, "y": 300, "in": [160, 330]},
            {"x": 100, "y": 500}, {"x": 200, "y": 500, "out": [210, 440]},
        ]),
        json!([
            {"x": 300, "y": 300, "in": [270, 360], "out": [330, 360]}, {"x": 400, "y": 500, "in": [390, 440]},
            {"x": 200, "y": 500, "out": [210, 440]},
        ]),
    ];
    let ids = shapes.map(|anchors| shape(&mut s, anchors));
    ready(&mut s);
    (s, ids)
}

/// Each curve that leaves the common point of [`quarters`] has its ends and handles at the same places in both shapes
/// that share it.
fn quarters_meet(s: &Session, ids: [NodeId; 4]) {
    let [above, right, left, below] = ids.map(|id| s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.clone());
    for (a, b) in [
        (above[1].p, right[0].p),
        (above[1].p, left[0].p),
        (above[1].p, below[0].p),
        (above[1].h_out, right[0].h_out),
        (above[2].h_in, right[1].h_in),
        (above[2].p, right[1].p),
        (above[1].h_in, left[0].h_out),
        (above[0].h_out, left[1].h_in),
        (above[0].p, left[1].p),
        (right[0].h_in, below[0].h_out),
        (right[3].h_out, below[1].h_in),
        (left[0].h_in, below[0].h_in),
        (left[3].h_out, below[2].h_out),
    ] {
        near(a, b.into());
    }
}

/// A handle dragged at the common point turns the other handle of the smooth anchor there, and the shape that shares
/// that curve follows, as one undo step.
#[test]
fn a_dragged_handle_keeps_every_curve_at_a_smooth_point_shared() {
    let (mut s, ids) = quarters();
    quarters_meet(&s, ids);
    click(&mut s, (300.0, 300.0), NONE);
    let (before, undo) = (document(&s), undo_len(&s));
    drag(&mut s, (360.0, 270.0), (340.0, 360.0));
    let a = anchor(&s, ids[0], 1);
    near(a.h_out, (340.0, 360.0));
    let length = 4500.0_f64.sqrt() / 5200.0_f64.sqrt();
    near(a.h_in, (300.0 - 40.0 * length, 300.0 - 60.0 * length));
    assert_eq!(a.kind, AnchorKind::Smooth);
    near(anchor(&s, ids[3], 0).h_out, (330.0, 360.0));
    quarters_meet(&s, ids);
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(document(&s), before);
}

/// Alt moves one handle of the smooth anchor, and the curve on its other side stays in both shapes.
#[test]
fn an_alt_drag_of_a_handle_turns_no_other() {
    let (mut s, ids) = quarters();
    click(&mut s, (300.0, 300.0), NONE);
    pointer(&mut s, PointerKind::Down, (360.0, 270.0), NONE);
    pointer(&mut s, PointerKind::Drag, (340.0, 360.0), ALT);
    pointer(&mut s, PointerKind::Up, (340.0, 360.0), ALT);
    near(anchor(&s, ids[1], 0).h_out, (340.0, 360.0));
    near(anchor(&s, ids[2], 0).h_out, (240.0, 330.0));
    assert_eq!(anchor(&s, ids[0], 1).kind, AnchorKind::Corner);
    quarters_meet(&s, ids);
}

/// A bend of either curve of the smooth anchor turns its handle on the other curve, which stays shared.
#[test]
fn a_bent_curve_keeps_the_next_curve_of_a_smooth_point_shared() {
    for (from, to) in [((400.0, 277.5), (400.0, 340.0)), ((200.0, 322.5), (190.0, 250.0))] {
        let (mut s, ids) = quarters();
        let was = anchor(&s, ids[0], 1);
        let undo = undo_len(&s);
        drag(&mut s, from, to);
        let a = anchor(&s, ids[0], 1);
        assert!(a.h_in.distance(was.h_in) > 5.0 && a.h_out.distance(was.h_out) > 5.0, "both handles turn: {a:?}");
        assert_eq!(a.kind, AnchorKind::Smooth);
        quarters_meet(&s, ids);
        assert_eq!(undo_len(&s), undo + 1, "one undo step");
    }
}

/// Escape during a bend puts every shape back, and a shape locked before it keeps its curve.
#[test]
fn a_bend_is_taken_back_by_escape_and_leaves_locked_shapes() {
    let (mut s, _) = quarters();
    let (before, undo) = (document(&s), undo_len(&s));
    pointer(&mut s, PointerKind::Down, (400.0, 277.5), NONE);
    pointer(&mut s, PointerKind::Drag, (400.0, 340.0), NONE);
    assert_ne!(document(&s), before, "the drag shows the bend");
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
    assert_eq!((document(&s), undo_len(&s)), (before, undo));

    let (mut s, ids) = quarters();
    run(&mut s, "layer.setProps", json!({"id": ids[2], "locked": true}));
    ready(&mut s);
    drag(&mut s, (400.0, 277.5), (400.0, 340.0));
    near(anchor(&s, ids[1], 0).h_out, anchor(&s, ids[0], 1).h_out.into());
    assert_eq!(stayed(&s, &quarters().0, &ids[2..3]), [[0, 1, 2, 3]]);
}

/// With both curves of a smooth anchor shared with one other shape, whose anchor there is a corner, a bend of one
/// curve keeps the other one shared too.
#[test]
fn a_bent_curve_keeps_both_curves_of_two_shapes_shared() {
    let mut s = session();
    let above = json!([
        {"x": 100, "y": 300}, {"x": 300, "y": 300, "in": [240, 330], "out": [360, 270], "smooth": true},
        {"x": 500, "y": 300}, {"x": 300, "y": 100},
    ]);
    let below = json!([
        {"x": 500, "y": 300}, {"x": 300, "y": 300, "in": [360, 270], "out": [240, 330]}, {"x": 100, "y": 300}, {"x": 300, "y": 500},
    ]);
    let ids = [above, below].map(|anchors| shape(&mut s, anchors));
    ready(&mut s);
    run(
        &mut s,
        "path.reshapeSegment",
        json!({"id": ids[0], "segment": 1, "dx": 0, "dy": 40, "with": [{"id": ids[1], "segment": 0, "reversed": true}]}),
    );
    let (a, b) = (anchor(&s, ids[0], 1), anchor(&s, ids[1], 1));
    assert!(a.h_in.distance(Point::new(240.0, 330.0)) > 5.0, "the bend turns the other handle");
    near(b.h_in, a.h_out.into());
    near(b.h_out, a.h_in.into());
}

/// Listed followers move with an anchor and its handle, and turn with a group of moved handles.
#[test]
fn followers_go_with_moved_anchors_and_handles() {
    let (mut s, ids) = quarters();
    let at_point = |ids: &[NodeId]| json!(ids.iter().map(|id| json!({"id": id, "anchors": [[0, 0]]})).collect::<Vec<_>>());
    let twin = json!([{"id": ids[1], "anchor": 0, "which": "out"}]);
    let p = json!({"id": ids[0], "anchor": 1, "which": "out", "x": 380, "y": 280, "at": [320, 310], "with": twin, "follow": at_point(&ids[2..])});
    run(&mut s, "path.setHandle", p);
    near(anchor(&s, ids[3], 0).p, (320.0, 310.0));
    near(anchor(&s, ids[3], 0).h_in, (290.0, 370.0));
    quarters_meet_at_point(&s, ids);

    let (mut s, ids) = quarters();
    let undo = undo_len(&s);
    let handles = json!([{"id": ids[0], "anchor": 1, "which": "out"}, {"id": ids[1], "anchor": 0, "which": "out"}]);
    run(&mut s, "path.moveHandles", json!({"handles": handles, "dx": -20, "dy": 90, "shared": true, "follow": at_point(&ids[2..])}));
    near(anchor(&s, ids[0], 1).h_out, (340.0, 360.0));
    quarters_meet(&s, ids);
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
}

#[test]
fn edited_anchors_keep_their_opposite_handles_shared() {
    for command in ["path.setHandle", "path.moveHandles"] {
        let mut s = session();
        let ids = [(0, [260, 280]), (1, [240, 300]), (2, [240, 300])].map(|(i, incoming)| {
            shape(
                &mut s,
                json!([
                    {"x": 300, "y": 300, "in": incoming, "out": [360, 300], "smooth": i == 2},
                    {"x": 400, "y": 300}, {"x": 300, "y": 400 + 20 * i},
                ]),
            )
        });
        let handles = ids.map(|id| json!({"id": id, "anchor": 0, "which": "out"}));
        assert_eq!(anchor(&s, ids[1], 0).kind, AnchorKind::Corner);
        assert_eq!(anchor(&s, ids[2], 0).kind, AnchorKind::Smooth);
        let params = if command == "path.setHandle" {
            json!({"id": ids[0], "anchor": 0, "which": "out", "x": 300, "y": 360, "with": &handles[1..]})
        } else {
            json!({"handles": handles, "dx": -60, "dy": 60, "shared": true})
        };
        run(&mut s, command, params);
        assert_eq!(ids.map(|id| anchor(&s, id, 0).h_out), [Point::new(300.0, 360.0); 3]);
        assert_eq!(ids.map(|id| anchor(&s, id, 0).h_in), [Point::new(260.0, 280.0), Point::new(300.0, 240.0), Point::new(300.0, 240.0)], "{command}");
    }
}

#[test]
fn independent_handle_moves_only_update_listed_handles_on_edited_anchors() {
    let mut s = session();
    let [first, second, follower] = [([240, 330], [360, 270]), ([330, 360], [360, 270]), ([270, 360], [330, 360])].map(|(incoming, outgoing)| {
        shape(&mut s, json!([{"x": 300, "y": 300, "in": incoming, "out": outgoing, "smooth": false}, {"x": 500, "y": 300}, {"x": 300, "y": 500}]))
    });
    let mut expected = [anchor(&s, first, 0), anchor(&s, second, 0)];
    assert_eq!(expected.map(|a| a.kind), [AnchorKind::Corner; 2]);
    run(
        &mut s,
        "path.moveHandles",
        json!({
            "handles": [{"id": first, "anchor": 0, "which": "out"}, {"id": second, "anchor": 0, "which": "in"}],
            "dx": -20, "dy": 90, "shared": false, "independent": true,
            "follow": [{"id": follower, "anchors": [[0, 0]]}]
        }),
    );
    expected[0].h_out = Point::new(340.0, 360.0);
    expected[1].h_in = Point::new(310.0, 450.0);
    assert_eq!([anchor(&s, first, 0), anchor(&s, second, 0)], expected);
    assert_eq!(anchor(&s, follower, 0).h_out, Point::new(310.0, 450.0));
}

/// An independent edit leaves the other handle of each listed anchor, also one that ended where a moved handle did.
#[test]
fn an_independent_edit_leaves_an_unlisted_handle_that_met_a_moved_one() {
    for command in ["path.setHandle", "path.moveHandles"] {
        let mut s = session();
        let ids = [([240, 300], [360, 300]), ([360, 300], [330, 240])].map(|(incoming, outgoing)| {
            shape(&mut s, json!([{"x": 300, "y": 300, "in": incoming, "out": outgoing}, {"x": 500, "y": 300}, {"x": 300, "y": 500}]))
        });
        let handles = ids.map(|id| json!({"id": id, "anchor": 0, "which": "out"}));
        let (params, moved) = if command == "path.setHandle" {
            let params = json!({"id": ids[0], "anchor": 0, "which": "out", "x": 360, "y": 360, "independent": true, "with": &handles[1..]});
            (params, [(360.0, 360.0); 2])
        } else {
            (json!({"handles": handles, "dx": 0, "dy": 60, "independent": true, "shared": true}), [(360.0, 360.0), (330.0, 300.0)])
        };
        let undo = undo_len(&s);
        run(&mut s, command, params);
        assert_eq!(ids.map(|id| anchor(&s, id, 0).h_out), moved.map(Point::from), "{command}");
        assert_eq!(ids.map(|id| anchor(&s, id, 0).h_in), [Point::new(240.0, 300.0), Point::new(360.0, 300.0)], "{command}");
        assert_eq!(undo_len(&s), undo + 1, "{command}");
    }
}

/// A symmetric edit mirrors the other handle of each listed anchor, also one that ended where a moved handle did.
#[test]
fn a_symmetric_edit_mirrors_a_handle_that_met_a_moved_one() {
    let mut s = session();
    let ids = [([240, 300], [360, 300]), ([360, 300], [330, 240])].map(|(incoming, outgoing)| {
        shape(&mut s, json!([{"x": 300, "y": 300, "in": incoming, "out": outgoing}, {"x": 500, "y": 300}, {"x": 300, "y": 500}]))
    });
    let with = json!([{"id": ids[1], "anchor": 0, "which": "out"}]);
    let undo = undo_len(&s);
    run(&mut s, "path.setHandle", json!({"id": ids[0], "anchor": 0, "which": "out", "x": 360, "y": 360, "symmetric": true, "with": with}));
    assert_eq!(ids.map(|id| anchor(&s, id, 0).h_out), [Point::new(360.0, 360.0); 2]);
    assert_eq!(ids.map(|id| anchor(&s, id, 0).h_in), [Point::new(240.0, 240.0); 2]);
    assert_eq!(undo_len(&s), undo + 1);
}

/// Where both handles of an anchor ended at one point, a follower takes the end of the one on the curve that both
/// shapes have, also when that is the mirror of the dragged one.
#[test]
fn a_follower_takes_the_handle_of_the_curve_it_shares() {
    for (which, x, followed_to) in [("in", 360, (240.0, 240.0)), ("out", 330, (330.0, 360.0))] {
        let mut s = session();
        let [dragged, follower] = [[360, 300], [300, 240]].map(|incoming| {
            let first = json!({"x": 300, "y": 300, "in": incoming, "out": [360, 300], "smooth": false});
            shape(&mut s, json!([first, {"x": 500, "y": 300}, {"x": 300, "y": 500}]))
        });
        let follow = json!([{"id": follower, "anchors": [[0, 0]]}]);
        run(&mut s, "path.setHandle", json!({"id": dragged, "anchor": 0, "which": which, "x": x, "y": 360, "symmetric": true, "follow": follow}));
        let followed = anchor(&s, follower, 0);
        assert_eq!((followed.h_in, followed.h_out), (Point::new(300.0, 240.0), Point::from(followed_to)), "{which}");
        assert_eq!(followed.h_out, anchor(&s, dragged, 0).h_out, "{which}: the curve is still one");
    }
}

/// The handles at the common point of [`quarters`] are shared, wherever the other ends are.
fn quarters_meet_at_point(s: &Session, ids: [NodeId; 4]) {
    let [above, right, left, below] = [(0, 1), (1, 0), (2, 0), (3, 0)].map(|(n, i): (usize, usize)| anchor(s, ids[n], i));
    for (a, b) in [
        (above.h_out, right.h_out),
        (above.h_in, left.h_out),
        (right.h_in, below.h_out),
        (left.h_in, below.h_in),
        (above.p, right.p),
        (above.p, left.p),
    ] {
        near(a, b.into());
    }
}

/// A bad `follow` is refused, and nothing changes.
#[test]
fn a_bad_follow_is_refused() {
    let (mut s, ids) = quarters();
    let (before, undo) = (document(&s), undo_len(&s));
    let commands = [
        ("path.setHandle", json!({"id": ids[0], "anchor": 1, "which": "out", "x": 340, "y": 360})),
        ("path.moveHandles", json!({"handles": [{"id": ids[0], "anchor": 1, "which": "out"}], "dx": 5, "dy": 5})),
        ("path.reshapeSegment", json!({"id": ids[0], "segment": 1, "dx": 0, "dy": 40})),
    ];
    for (command, mut p) in commands {
        for (follow, message) in [
            (json!(3), "`follow` must be an array"),
            (json!([3]), "follow[0] must be an object"),
            (json!([{"anchors": [[0, 0]]}]), "follow[0]: missing id"),
            (json!([{"id": ids[2], "anchors": [[0, 9]]}]), "follow[0]: no such anchor"),
            (json!([{"id": ids[2], "anchor": 0}]), "unknown parameter `follow[0].anchor`"),
        ] {
            p["follow"] = follow;
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains(message), "{command} {p}: {error}");
            assert_eq!((document(&s), undo_len(&s)), (before.clone(), undo), "{command} {p}");
        }
    }
    let params = json!({"id": ids[0], "anchor": 1, "x": 340, "y": 360});
    let cases = [("follow", json!([{"id": ids[2], "anchors": [[0, 0]]}])), ("with", json!([{"id": ids[1], "anchor": 0, "which": "out"}]))];
    for (key, list) in cases {
        let mut p = params.clone();
        p[key] = list;
        for which in [json!("side"), Value::Null] {
            p["which"] = which;
            let error = s.execute("path.setHandle", &p).unwrap_err();
            assert_eq!(error.to_string(), "invalid parameters for `path.setHandle`: `which` must be one of in, out");
            assert_eq!((document(&s), undo_len(&s)), (before.clone(), undo));
        }
    }
    let mut p = params;
    p["follow"] = json!([{"id": ids[1], "anchors": [[0, 0]]}]);
    run(&mut s, "path.setHandle", p);
    assert_eq!(anchor(&s, ids[0], 1).h_out, Point::new(340.0, 360.0));
    assert_eq!(anchor(&s, ids[1], 0).h_out, Point::new(340.0, 360.0));
}

#[test]
fn a_handle_turn_past_the_canvas_limit_rolls_back_both_paths() {
    let mut s = session();
    let y = s.doc().unwrap().doc.coord_limit() - 20.0;
    let edited = shape(&mut s, json!([{"x": 100, "y": y, "out": [110, y]}, {"x": 200, "y": y}, {"x": 100, "y": y - 10.0}]));
    let follower = shape(
        &mut s,
        json!([
            {"x": 100, "y": y, "in": [-100, y], "out": [110, y], "smooth": true},
            {"x": 200, "y": y}, {"x": 80, "y": y - 10.0},
        ]),
    );
    run(&mut s, "select.none", json!({}));
    let before = document(&s);
    let undo = undo_len(&s);
    let mut p = json!({"id": edited, "anchor": 0, "which": "out", "x": 100, "y": y - 10.0});
    p["follow"] = json!([{"id": follower, "anchors": [[0, 0]]}]);
    let error = s.execute("path.setHandle", &p).unwrap_err();
    assert_eq!(error.to_string(), "result would exceed the canvas (coordinates out of range)");
    assert_eq!((document(&s), undo_len(&s)), (before, undo));

    p["follow"] = Value::Null;
    run(&mut s, "path.setHandle", p);
    assert_eq!(anchor(&s, edited, 0).h_out, Point::new(100.0, y - 10.0));
    assert_eq!(anchor(&s, follower, 0).h_in, Point::new(-100.0, y));
}

#[test]
fn a_locked_follower_is_refused_by_a_command() {
    let (mut s, ids) = quarters();
    let follower = ids[2];
    run(&mut s, "layer.setProps", json!({"id": follower, "locked": true}));
    let before = (document(&s), undo_len(&s));
    let p = json!({"id": ids[0], "anchor": 1, "which": "out", "x": 340, "y": 360, "follow": [{"id": follower, "anchors": [[0, 0]]}]});
    let error = s.execute("path.setHandle", &p).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("invalid parameters for `path.setHandle`: follow[0]: object {follower} is locked, hidden or outside the isolated object")
    );
    assert_eq!((document(&s), undo_len(&s)), before);
}

#[test]
fn a_follower_locked_during_a_handle_drag_stays_at_its_original_position() {
    let (mut s, ids) = quarters();
    click(&mut s, (300.0, 300.0), NONE);
    let follower = ids[2];
    let before = anchor(&s, follower, 0);
    pointer(&mut s, PointerKind::Down, (360.0, 270.0), NONE);
    pointer(&mut s, PointerKind::Drag, (270.0, 240.0), NONE);
    assert_eq!(anchor(&s, ids[0], 1).h_out, Point::new(270.0, 240.0));
    assert_eq!(anchor(&s, follower, 0).h_out, anchor(&s, ids[0], 1).h_in);
    assert_ne!(anchor(&s, follower, 0), before);

    run(&mut s, "layer.setProps", json!({"id": follower, "locked": true}));
    assert_eq!(anchor(&s, follower, 0), before);
    pointer(&mut s, PointerKind::Drag, (340.0, 360.0), NONE);
    assert_eq!(anchor(&s, follower, 0), before);
    assert_eq!(anchor(&s, ids[0], 1).h_out, Point::new(340.0, 360.0));
    pointer(&mut s, PointerKind::Up, (340.0, 360.0), NONE);
    assert_eq!(stayed(&s, &quarters().0, &ids[2..3]), [vec![0, 1, 2, 3]]);
    assert_eq!(anchor(&s, ids[0], 1).h_out, Point::new(340.0, 360.0));
    let (_, params) = s.journal.iter().rfind(|(command, _)| command == "path.setHandle").unwrap();
    assert_eq!(params["follow"], json!([{"id": ids[3], "anchors": [[0, 0]]}]));
}

/// The edited path keeps following the pointer, and its edit is kept.
#[test]
fn a_handle_drag_goes_on_after_all_its_followers_are_locked() {
    let (mut s, ids) = quarters();
    click(&mut s, (300.0, 300.0), NONE);
    let followers = &ids[1..4];
    pointer(&mut s, PointerKind::Down, (360.0, 270.0), NONE);
    pointer(&mut s, PointerKind::Drag, (270.0, 240.0), NONE);
    // The shapes to the right and to the left share a curve with the edited path. The one below meets it at the anchor
    // only, and none of its handles move.
    for &follower in &followers[..2] {
        assert_ne!(anchor(&s, follower, 0), anchor(&quarters().0, follower, 0), "setup: the anchor follows");
    }

    for follower in followers {
        run(&mut s, "layer.setProps", json!({"id": follower, "locked": true}));
    }
    pointer(&mut s, PointerKind::Drag, (340.0, 360.0), NONE);
    assert_eq!(anchor(&s, ids[0], 1).h_out, Point::new(340.0, 360.0));
    pointer(&mut s, PointerKind::Up, (340.0, 360.0), NONE);
    assert_eq!(anchor(&s, ids[0], 1).h_out, Point::new(340.0, 360.0));
    assert_eq!(stayed(&s, &quarters().0, followers), [vec![0, 1, 2, 3], vec![0, 1, 2, 3], vec![0, 1, 2]]);
    let (_, params) = s.journal.iter().rfind(|(command, _)| command == "path.setHandle").unwrap();
    for list in ["with", "follow"] {
        assert!(params[list].as_array().is_none_or(Vec::is_empty), "no neighbor is left to follow: {params}");
    }
}

#[test]
fn inserting_before_a_follower_anchor_during_a_handle_drag_ends_the_drag() {
    let (mut s, ids) = quarters();
    let follower = shape(
        &mut s,
        json!([
            {"x": 220, "y": 520}, {"x": 300, "y": 300, "out": [240, 330]},
            {"x": 100, "y": 300, "in": [160, 330]},
        ]),
    );
    ready(&mut s);
    click(&mut s, (300.0, 300.0), NONE);
    pointer(&mut s, PointerKind::Down, (360.0, 270.0), NONE);
    pointer(&mut s, PointerKind::Drag, (270.0, 240.0), NONE);
    assert_eq!(anchor(&s, ids[0], 1).h_out, Point::new(270.0, 240.0));
    assert_eq!(anchor(&s, follower, 1).h_out, anchor(&s, ids[0], 1).h_in);
    assert_ne!(anchor(&s, follower, 1).h_out, Point::new(240.0, 330.0));

    run(&mut s, "path.insertAnchor", json!({"id": follower, "segment": 0, "t": 0.5}));
    let inserted = anchor(&s, follower, 1);
    assert_eq!(inserted.p, Point::new(260.0, 410.0));
    assert_eq!(anchor(&s, follower, 2).p, Point::new(300.0, 300.0));
    let before = document(&s);
    pointer(&mut s, PointerKind::Drag, (340.0, 360.0), NONE);
    assert_eq!(anchor(&s, follower, 1), inserted);
    assert_eq!(document(&s), before);
    pointer(&mut s, PointerKind::Up, (340.0, 360.0), NONE);
    assert_eq!(document(&s), before);
}

/// An action that makes a path and moves its handle keeps the link between those steps when a neighbor that was there
/// before follows.
#[test]
fn an_action_links_a_moved_handle_beside_older_art() {
    let (mut s, ids) = quarters();
    let start = s.journal.len();
    s.journal.hold(Some(start));
    let anchors = json!([{"x": 300, "y": 300, "in": [270, 360], "out": [330, 360]}, {"x": 400, "y": 500}, {"x": 200, "y": 500}]);
    let made = shape(&mut s, anchors);
    let follow = json!([{"id": ids[1], "anchors": [[0, 0]]}]);
    run(&mut s, "path.setHandle", json!({"id": made, "anchor": 0, "which": "out", "x": 340, "y": 370, "follow": follow}));
    near(anchor(&s, ids[1], 0).h_in, (340.0, 370.0));
    let steps = s.journal_for_action(start);
    let step = steps.iter().find(|(id, _)| id == "path.setHandle").unwrap();
    let links: Vec<&String> = step.1["pickedArt"].as_object().unwrap().keys().collect();
    assert_eq!(links, ["/id"], "{step:?}");
}

#[test]
fn an_action_links_both_paths_it_creates_for_a_handle_move() {
    let mut s = session();
    let start = s.journal.len();
    s.journal.hold(Some(start));
    let edited = shape(&mut s, json!([{"x": 100, "y": 100, "out": [120, 100]}, {"x": 200, "y": 100}, {"x": 100, "y": 200}]));
    let follower = shape(&mut s, json!([{"x": 100, "y": 100, "out": [120, 100]}, {"x": 200, "y": 100}, {"x": 100, "y": 50}]));
    run(
        &mut s,
        "path.setHandle",
        json!({"id": edited, "anchor": 0, "which": "out", "x": 130, "y": 120,
        "follow": [{"id": follower, "anchors": [[0, 0]]}]}),
    );
    assert_eq!(anchor(&s, follower, 0).h_out, Point::new(130.0, 120.0));

    let steps = s.journal_for_action(start);
    let mut created = steps.iter().filter(|(id, _)| id == "path.create");
    let mut mark = || created.next().unwrap().1["madeArt"][0].as_str().unwrap();
    let (edited_mark, follower_mark) = (mark(), mark());
    assert_ne!(edited_mark, follower_mark);
    let (_, params) = steps.iter().find(|(id, _)| id == "path.setHandle").unwrap();
    assert_eq!(params["pickedArt"], json!({"/id": format!("{edited_mark}:0/1"), "/follow/0/id": format!("{follower_mark}:0/1")}));
}

/// An arrow key that bends a shared curve keeps the direction of its handles, so the next curve stays shared.
#[test]
fn an_arrow_key_keeps_the_next_curve_of_a_smooth_point_shared() {
    let (mut s, ids) = quarters();
    click(&mut s, (400.0, 277.5), NONE);
    nudge(&mut s, 5.0);
    assert_ne!(anchor(&s, ids[0], 1).h_out, Point::new(360.0, 270.0));
    quarters_meet(&s, ids);
}

/// [`map`] after a drag of the left square's fill, or an arrow key, by (`x`, `y`): the square moves, the points of the
/// others that touch it move with it, and their other points stay.
fn left_moved(s: &Session, ids: [NodeId; 3], (x, y): (f64, f64)) {
    for (id, i, at) in [
        (ids[0], 0, (100.0, 100.0)),
        (ids[0], 1, (200.0, 100.0)),
        (ids[0], 2, (200.0, 200.0)),
        (ids[0], 3, (100.0, 200.0)),
        (ids[1], 0, (200.0, 100.0)),
        (ids[1], 3, (200.0, 200.0)),
        (ids[2], 0, (100.0, 200.0)),
        (ids[2], 1, (200.0, 200.0)),
    ] {
        near(anchor(s, id, i).p, (at.0 + x, at.1 + y));
    }
    assert_eq!(stayed(s, &map().0, &ids), [vec![], vec![1, 2], vec![2, 3, 4]]);
}

/// [`map`] with the shape on the left selected whole.
fn left_selected() -> (Session, [NodeId; 3]) {
    let (mut s, ids) = map();
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    (s, ids)
}

/// What is selected: the objects, and how many anchors and segments of each path.
fn selected(s: &Session) -> (Vec<NodeId>, Vec<usize>) {
    let sel = &s.doc().unwrap().selection;
    (sel.objects.clone(), sel.anchors.values().map(|set| set.len()).chain(sel.segments.values().map(|set| set.len())).collect())
}

/// With nothing selected, a drag that starts on a fill selects and moves nothing, with any modifier.
#[test]
fn a_fill_drag_with_nothing_selected_does_nothing() {
    for mods in [NONE, ALT, CMD, Mods { shift: true, ..NONE }] {
        let (mut s, _) = map();
        let (before, undo) = (document(&s), undo_len(&s));
        pointer(&mut s, PointerKind::Down, (150.0, 150.0), mods);
        pointer(&mut s, PointerKind::Drag, (170.0, 160.0), mods);
        pointer(&mut s, PointerKind::Up, (170.0, 160.0), mods);
        assert_eq!((document(&s), undo_len(&s)), (before, undo), "{mods:?}");
        assert!(s.doc().unwrap().selection.is_empty(), "{mods:?}");
    }
}

/// A drag moves the selected edge or anchor in every shape that has it, from the fill of a shape that has none of
/// it, from that of a selected one and from the fill of a shape with nothing beside it.
#[test]
fn a_fill_drag_moves_the_selected_edge_or_anchor() {
    for from in [(150.0, 150.0), (250.0, 260.0), (550.0, 450.0)] {
        for (at, moved) in [((200.0, 150.0), [vec![1, 2], vec![0, 3], vec![1]]), ((200.0, 200.0), [vec![2], vec![3], vec![1]])] {
            let (mut s, ids) = map();
            shape(&mut s, json!([{"x": 500, "y": 400}, {"x": 600, "y": 400}, {"x": 600, "y": 500}, {"x": 500, "y": 500}]));
            ready(&mut s);
            click(&mut s, at, NONE);
            let undo = undo_len(&s);
            drag(&mut s, from, (from.0 + 20.0, from.1 + 10.0));
            let start = map().0;
            for (id, moved) in ids.into_iter().zip(&moved) {
                for &i in moved {
                    let was = anchor(&start, id, i).p;
                    near(anchor(&s, id, i).p, (was.x + 20.0, was.y + 10.0));
                }
            }
            let still: Vec<usize> = stayed(&s, &start, &ids).iter().map(Vec::len).collect();
            assert_eq!(still, [4 - moved[0].len(), 4 - moved[1].len(), 5 - moved[2].len()], "{at:?} from {from:?}");
            assert_eq!(undo_len(&s), undo + 1, "one undo step");
        }
    }
}

/// A click on a fill deselects without an edit, as one on the empty canvas does. With Shift it keeps the selection.
#[test]
fn a_click_on_a_fill_deselects_and_a_shift_click_keeps_the_selection() {
    let (mut s, _) = map();
    click(&mut s, (200.0, 150.0), NONE);
    let (before, undo, picked) = (document(&s), undo_len(&s), selected(&s));
    click(&mut s, (150.0, 150.0), Mods { shift: true, ..NONE });
    assert_eq!((document(&s), undo_len(&s), selected(&s)), (before.clone(), undo, picked));
    click(&mut s, (150.0, 150.0), NONE);
    assert_eq!((document(&s), undo_len(&s), selected(&s)), (before, undo, (vec![], vec![])));
}

#[test]
fn a_fill_click_releases_a_ruler_guide_but_a_drag_or_cancel_keeps_it() {
    let (mut s, _) = map();
    let index = run(&mut s, "guide.add", json!({"vertical": true, "pos": 400}))["index"].clone();
    run(&mut s, "guide.select", json!({"indexes": [index]}));
    let guides = |s: &Session| s.doc().unwrap().selection.guides.clone();
    let picked = guides(&s);
    assert_eq!(picked.len(), 1);
    let (start, end) = ((150.0, 150.0), (170.0, 160.0));
    let before = (document(&s), undo_len(&s));
    for cancel in [true, false] {
        pointer(&mut s, PointerKind::Down, start, NONE);
        assert_eq!(guides(&s), picked);
        pointer(&mut s, PointerKind::Drag, end, NONE);
        assert_eq!(guides(&s), picked);
        if cancel {
            s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
        }
        pointer(&mut s, PointerKind::Up, end, NONE);
        assert_eq!(guides(&s), picked);
    }
    assert_eq!((document(&s), undo_len(&s)), before);
    pointer(&mut s, PointerKind::Down, start, NONE);
    assert_eq!(guides(&s), picked);
    pointer(&mut s, PointerKind::Up, start, NONE);
    assert!(guides(&s).is_empty());
}

/// Alt held from the press or later in a drag from a fill makes no copy of the shape or of the selected edge.
#[test]
fn alt_during_a_fill_drag_makes_no_copy() {
    for (whole, press) in [(true, NONE), (false, NONE), (true, ALT), (false, ALT)] {
        let (mut s, ids) = left_selected();
        if !whole {
            run(&mut s, "select.none", json!({}));
            click(&mut s, (200.0, 150.0), NONE);
        }
        // An Alt-click there edits nothing and keeps the selection.
        let (before, picked) = (document(&s), selected(&s));
        click(&mut s, (150.0, 150.0), ALT);
        assert_eq!((document(&s), selected(&s)), (before, picked));
        pointer(&mut s, PointerKind::Down, (150.0, 150.0), press);
        pointer(&mut s, PointerKind::Drag, (160.0, 155.0), ALT);
        pointer(&mut s, PointerKind::Drag, (170.0, 160.0), ALT);
        pointer(&mut s, PointerKind::Up, (170.0, 160.0), ALT);
        let mut paths = 0;
        s.doc().unwrap().doc.walk(|n| paths += usize::from(n.path_data().is_some()));
        assert_eq!(paths, 3, "whole: {whole}, {press:?}");
        near(anchor(&s, ids[0], 1).p, (220.0, 110.0));
        near(anchor(&s, ids[1], 0).p, (220.0, 110.0));
    }
}

#[test]
fn alt_from_a_hidden_fill_moves_the_selection() {
    for mods in [NONE, ALT] {
        let (mut s, ids) = map();
        let mask = shape(&mut s, json!([{"x": 90, "y": 90}, {"x": 130, "y": 90}, {"x": 130, "y": 210}, {"x": 90, "y": 210}]));
        run(&mut s, "select.set", json!({"ids": [ids[0], mask]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        ready(&mut s);
        run(&mut s, "select.set", json!({"ids": [ids[0]]}));
        let undo = undo_len(&s);
        pointer(&mut s, PointerKind::Down, (150.0, 150.0), mods);
        pointer(&mut s, PointerKind::Drag, (170.0, 160.0), mods);
        pointer(&mut s, PointerKind::Up, (170.0, 160.0), mods);
        near(anchor(&s, ids[0], 1).p, (220.0, 110.0));
        assert_eq!(undo_len(&s), undo + 1);
    }
}

/// A drag from a fill takes the points of a selected shape's neighbors along in one undo step. The neighbors stay out
/// of the selection, and Transform Again moves the shape with them again.
#[test]
fn a_fill_drag_takes_the_neighbors_points_along() {
    let (mut s, ids) = left_selected();
    let before = document(&s);
    let undo = undo_len(&s);
    drag(&mut s, (150.0, 150.0), (170.0, 160.0));
    left_moved(&s, ids, (20.0, 10.0));
    assert_eq!(s.doc().unwrap().selection.objects, [ids[0]]);
    assert_eq!(picked(&s, &ids), [[], [], []]);
    run(&mut s, "object.transformAgain", json!({}));
    left_moved(&s, ids, (40.0, 20.0));
    assert_eq!(s.doc().unwrap().selection.objects, [ids[0]]);
    run(&mut s, "object.transformAgain", json!({}));
    left_moved(&s, ids, (60.0, 30.0));
    // A repeat on a shape with no neighbors in between keeps that.
    let square = shape(&mut s, json!([{"x": 500, "y": 400}, {"x": 600, "y": 400}, {"x": 600, "y": 500}, {"x": 500, "y": 500}]));
    run(&mut s, "object.transformAgain", json!({}));
    near(anchor(&s, square, 0).p, (520.0, 410.0));
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    run(&mut s, "object.transformAgain", json!({}));
    left_moved(&s, ids, (80.0, 40.0));
    while undo_len(&s) > undo {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(document(&s), before);
}

/// The Selection and Direct Selection tools move the shape alone.
#[test]
fn other_tools_move_a_shape_alone() {
    for tool in ["selection", "directSelection"] {
        let (mut s, ids) = map();
        s.select_tool(tool, view()).unwrap();
        drag(&mut s, (150.0, 150.0), (170.0, 160.0));
        near(anchor(&s, ids[0], 0).p, (120.0, 110.0));
        assert_eq!(stayed(&s, &map().0, &ids), [vec![], vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]], "{tool}");
        assert!(s.tool_nudged_along(view()).is_empty(), "{tool}");
    }
}

/// Alt copies the shape without its neighbors, also when it goes down or up during the drag.
#[test]
fn an_alt_drag_of_a_selected_shape_by_its_edge_copies_it_alone() {
    let (mut s, ids) = left_selected();
    pointer(&mut s, PointerKind::Down, (100.0, 150.0), NONE);
    pointer(&mut s, PointerKind::Drag, (110.0, 155.0), NONE);
    left_moved(&s, ids, (10.0, 5.0));
    pointer(&mut s, PointerKind::Drag, (120.0, 160.0), ALT);
    pointer(&mut s, PointerKind::Up, (120.0, 160.0), ALT);
    assert_eq!(stayed(&s, &map().0, &ids), [vec![0, 1, 2, 3], vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]]);
    let copies = s.doc().unwrap().selection.objects.clone();
    assert_eq!(copies.len(), 1);
    near(anchor(&s, copies[0], 0).p, (120.0, 110.0));

    let (mut s, ids) = left_selected();
    pointer(&mut s, PointerKind::Down, (100.0, 150.0), NONE);
    pointer(&mut s, PointerKind::Drag, (110.0, 155.0), ALT);
    pointer(&mut s, PointerKind::Drag, (120.0, 160.0), NONE);
    pointer(&mut s, PointerKind::Up, (120.0, 160.0), NONE);
    left_moved(&s, ids, (20.0, 10.0));
}

/// Shift holds a fill's drag to one axis, and Escape puts the shape and its neighbors back.
#[test]
fn shift_and_escape_work_on_a_fill_drag_with_neighbors() {
    let shift = Mods { shift: true, ..NONE };
    let (mut s, ids) = left_selected();
    let (before, undo) = (document(&s), undo_len(&s));
    pointer(&mut s, PointerKind::Down, (150.0, 150.0), NONE);
    // 25 pt away, less than half of 45 degrees off the axis.
    pointer(&mut s, PointerKind::Drag, (174.0, 157.0), shift);
    left_moved(&s, ids, (25.0, 0.0));
    s.tool_key(ToolKey::Escape, NONE, view()).unwrap();
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
}

/// Several selected shapes move together with the points of the others.
#[test]
fn a_fill_drag_of_several_shapes_takes_the_others_points_along() {
    let (mut s, ids) = map();
    run(&mut s, "select.set", json!({"ids": [ids[0], ids[1]]}));
    drag(&mut s, (150.0, 150.0), (150.0, 130.0));
    assert_eq!(stayed(&s, &map().0, &ids), [vec![], vec![], vec![3, 4]]);
    for (i, x) in [(0, 100.0), (1, 200.0), (2, 300.0)] {
        near(anchor(&s, ids[2], i).p, (x, 180.0));
    }
    near(anchor(&s, ids[1], 2).p, (300.0, 180.0));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 2);
}

/// Locked and hidden neighbors stay when a shape moves whole, and one locked during the drag goes back.
#[test]
fn locked_and_hidden_neighbors_stay_when_a_shape_moves() {
    let (mut s, ids) = map();
    run(&mut s, "layer.setProps", json!({"id": ids[1], "locked": true}));
    run(&mut s, "layer.setProps", json!({"id": ids[2], "visible": false}));
    ready(&mut s);
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    drag(&mut s, (150.0, 150.0), (170.0, 160.0));
    near(anchor(&s, ids[0], 0).p, (120.0, 110.0));
    assert_eq!(stayed(&s, &map().0, &ids[1..]), [vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]]);

    let (mut s, ids) = left_selected();
    pointer(&mut s, PointerKind::Down, (150.0, 150.0), NONE);
    pointer(&mut s, PointerKind::Drag, (160.0, 155.0), NONE);
    left_moved(&s, ids, (10.0, 5.0));
    run(&mut s, "layer.setProps", json!({"id": ids[1], "locked": true}));
    pointer(&mut s, PointerKind::Drag, (170.0, 160.0), NONE);
    pointer(&mut s, PointerKind::Up, (170.0, 160.0), NONE);
    assert_eq!(stayed(&s, &map().0, &ids), [vec![], vec![0, 1, 2, 3], vec![2, 3, 4]]);
}

/// A shape takes along the ends of a straight edge that lies on a part of its own, and a shared curve keeps its form.
#[test]
fn edges_and_curves_beside_a_moved_shape_stay_on_it() {
    for (n, from) in [(0, (150.0, 250.0)), (1, (250.0, 200.0))] {
        let (mut s, ids) = tall_and_small();
        run(&mut s, "select.set", json!({"ids": [ids[n]]}));
        drag(&mut s, from, (from.0 + 20.0, from.1));
        for (id, i, y) in [(ids[0], 1, 100.0), (ids[0], 2, 400.0), (ids[1], 0, 150.0), (ids[1], 3, 250.0)] {
            near(anchor(&s, id, i).p, (220.0, y));
        }
        let still = if n == 0 { [vec![], vec![1, 2]] } else { [vec![0, 3], vec![]] };
        assert_eq!(stayed(&s, &tall_and_small().0, &ids), still);
    }
    let mut s = session();
    let ids = curved_edge(&mut s);
    ready(&mut s);
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    drag(&mut s, (150.0, 150.0), (170.0, 160.0));
    near(anchor(&s, ids[1], 0).h_in, (260.0, 140.0));
    near(anchor(&s, ids[1], 1).p, (300.0, 100.0));
    curve_is_shared(&s, ids);
}

/// An arrow key moves a shape selected whole with its neighbors' points, and Transform Again repeats that.
#[test]
fn an_arrow_key_takes_the_neighbors_of_a_shape_along() {
    let (mut s, ids) = map();
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    let undo = undo_len(&s);
    nudge(&mut s, 5.0);
    left_moved(&s, ids, (5.0, 0.0));
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    assert_eq!((s.doc().unwrap().selection.objects.clone(), picked(&s, &ids)), (vec![ids[0]], vec![vec![]; 3]));
    run(&mut s, "object.transformAgain", json!({}));
    left_moved(&s, ids, (10.0, 0.0));
}

#[test]
fn an_empty_with_list_nudges_a_whole_shape_like_no_with() {
    let (mut s, ids) = map();
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    let undo = undo_len(&s);
    run(&mut s, "object.nudge", json!({"dx": 5, "dy": 0, "typeAreas": true}));
    assert_eq!(anchor(&s, ids[0], 0).p, Point::new(105.0, 100.0));
    let moved = document(&s);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "object.nudge", json!({"dx": 5, "dy": 0, "typeAreas": true, "with": []}));
    assert_eq!((document(&s), undo_len(&s)), (moved, undo + 1));
}

/// The points of a neighbor that a clipping mask hides stay, in a drag and for Transform Again.
#[test]
fn a_neighbor_hidden_by_a_mask_stays() {
    let (mut s, ids) = map();
    // The mask shows the right half of the shape to the right, away from the edge it shares.
    let mask = shape(&mut s, json!([{"x": 250, "y": 90}, {"x": 310, "y": 90}, {"x": 310, "y": 210}, {"x": 250, "y": 210}]));
    run(&mut s, "select.set", json!({"ids": [ids[1], mask]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    ready(&mut s);
    run(&mut s, "select.set", json!({"ids": [ids[0]]}));
    drag(&mut s, (150.0, 150.0), (160.0, 155.0));
    near(anchor(&s, ids[0], 1).p, (210.0, 105.0));
    near(anchor(&s, ids[2], 1).p, (210.0, 205.0));
    assert_eq!(stayed(&s, &map().0, &ids[1..2]), [vec![0, 1, 2, 3]]);
    run(&mut s, "object.transformAgain", json!({}));
    near(anchor(&s, ids[0], 1).p, (220.0, 110.0));
    near(anchor(&s, ids[2], 1).p, (220.0, 210.0));
    assert_eq!(stayed(&s, &map().0, &ids[1..2]), [vec![0, 1, 2, 3]]);
}

/// The neighbors of a selected clip group stay where its mask hides the shape's points and edge, or where masks show
/// different stretches of the edge they share.
#[test]
fn a_clip_group_leaves_the_neighbors_that_its_mask_hides_it_from() {
    let rect = |x0: i32, y0: i32, x1: i32, y1: i32| json!([{"x": x0, "y": y0}, {"x": x1, "y": y0}, {"x": x1, "y": y1}, {"x": x0, "y": y1}]);
    // The left half of the left shape. Then the upper part of the left shape and the lower part of the right one.
    for masks in [vec![(0, rect(90, 90, 160, 190))], vec![(0, rect(90, 90, 210, 140)), (1, rect(190, 160, 310, 210))]] {
        let (mut s, ids) = map();
        let mut groups = vec![];
        for (i, mask) in &masks {
            let mask = shape(&mut s, mask.clone());
            run(&mut s, "select.set", json!({"ids": [ids[*i], mask]}));
            run(&mut s, "object.clippingMask.make", json!({}));
            groups.extend(s.doc().unwrap().selection.objects.clone());
        }
        ready(&mut s);
        run(&mut s, "select.set", json!({"ids": [groups[0]]}));
        nudge(&mut s, 5.0);
        near(anchor(&s, ids[0], 1).p, (205.0, 100.0));
        assert_eq!(stayed(&s, &map().0, &ids[1..]), [vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]], "{masks:?}");
    }
}

/// Of an edge that a clipping mask shows a part of, only the ends that the mask shows move.
#[test]
fn a_hidden_end_of_an_edge_shown_in_part_stays() {
    for (top, moved) in [(180, vec![]), (140, vec![0])] {
        let (mut s, ids) = tall_and_small();
        let mask = shape(&mut s, json!([{"x": 190, "y": top}, {"x": 310, "y": top}, {"x": 310, "y": 220}, {"x": 190, "y": 220}]));
        run(&mut s, "select.set", json!({"ids": [ids[1], mask]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        ready(&mut s);
        run(&mut s, "select.set", json!({"ids": [ids[0]]}));
        drag(&mut s, (150.0, 150.0), (160.0, 155.0));
        near(anchor(&s, ids[0], 1).p, (210.0, 105.0));
        let still: Vec<usize> = (0..4).filter(|i| !moved.contains(i)).collect();
        assert_eq!(stayed(&s, &tall_and_small().0, &ids[1..]), [still], "a mask from {top}");
        for i in moved {
            near(anchor(&s, ids[1], i).p, (210.0, 155.0));
        }
    }
}

/// Outline view shows the points that a clipping mask hides, so a move there takes them along, and Transform Again of
/// it does too: after a move on a shape without neighbors in between, and when the journal is replayed.
#[test]
fn transform_again_of_a_move_in_outline_view_takes_masked_neighbors_along() {
    let outline = ViewInfo { outline: true, ..view() };
    for by_key in [false, true] {
        let (mut s, ids) = map();
        let far = shape(&mut s, json!([{"x": 500, "y": 400}, {"x": 600, "y": 400}, {"x": 600, "y": 500}, {"x": 500, "y": 500}]));
        let mask = shape(&mut s, json!([{"x": 250, "y": 90}, {"x": 310, "y": 90}, {"x": 310, "y": 210}, {"x": 250, "y": 210}]));
        run(&mut s, "select.set", json!({"ids": [ids[1], mask]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        ready(&mut s);
        run(&mut s, "select.set", json!({"ids": [ids[0]]}));
        if by_key {
            let with = s.tool_nudged_along(outline);
            run(&mut s, "object.nudge", json!({"dx": 5, "dy": 0, "with": with}));
        } else {
            // Outline view has no fill to press: the left edge, which no other shape has, moves the shape too.
            for (kind, x) in [(PointerKind::Down, 100.0), (PointerKind::Drag, 103.0), (PointerKind::Drag, 105.0), (PointerKind::Up, 105.0)] {
                s.pointer(&PointerEvent::new(kind, x, 150.0), outline).unwrap();
            }
        }
        left_moved(&s, ids, (5.0, 0.0));
        run(&mut s, "object.transformAgain", json!({}));
        left_moved(&s, ids, (10.0, 0.0));
        run(&mut s, "select.set", json!({"ids": [far]}));
        run(&mut s, "object.transformAgain", json!({}));
        near(anchor(&s, far, 0).p, (505.0, 400.0));
        run(&mut s, "select.set", json!({"ids": [ids[0]]}));
        run(&mut s, "object.transformAgain", json!({}));
        left_moved(&s, ids, (15.0, 0.0));
        let mut replay = Session::new();
        for (id, params) in &s.journal {
            replay.replay(id, params).unwrap();
        }
        left_moved(&replay, ids, (15.0, 0.0));
    }
}

/// A bend does not turn the handles of a shape whose point there a clipping mask hides.
#[test]
fn a_bend_leaves_a_neighbor_hidden_by_a_mask() {
    let (mut s, ids) = quarters();
    let before = anchor(&s, ids[2], 0);
    let mask = shape(&mut s, json!([{"x": 90, "y": 400}, {"x": 210, "y": 400}, {"x": 210, "y": 510}, {"x": 90, "y": 510}]));
    run(&mut s, "select.set", json!({"ids": [ids[2], mask]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    ready(&mut s);
    // The middle of the curve that the shapes above and to the right share.
    drag(&mut s, (400.0, 277.5), (400.0, 330.0));
    assert_ne!(anchor(&s, ids[0], 1).h_in, Point::new(240.0, 330.0));
    near(anchor(&s, ids[0], 1).h_out, anchor(&s, ids[1], 0).h_out.into());
    assert_eq!(anchor(&s, ids[2], 0), before);
}

#[test]
fn listing_no_anchors_or_a_whole_moved_path_keeps_an_ordinary_repeat() {
    for whole in [false, true] {
        let (mut s, ids) = map();
        run(&mut s, "select.set", json!({"ids": [ids[0]]}));
        let (id, anchors) = if whole { (ids[0], json!([[0, 0]])) } else { (ids[1], json!([])) };
        run(&mut s, "path.moveAnchors", json!({"dx": 5, "dy": 0, "with": [{"id": id, "anchors": anchors, "select": false}]}));
        run(&mut s, "object.transformAgain", json!({}));
        assert_eq!(anchor(&s, ids[0], 0).p, Point::new(110.0, 100.0));
        assert_eq!(stayed(&s, &map().0, &ids[1..]), [vec![0, 1, 2, 3], vec![0, 1, 2, 3, 4]]);
    }
}

#[test]
fn a_neighbor_moved_past_the_canvas_limit_rolls_back_both_paths() {
    let mut s = session();
    let x = s.doc().unwrap().doc.coord_limit() - 20.0;
    let neighbor = shape(&mut s, json!([{"x": x, "y": 100}, {"x": x - 10.0, "y": 200}, {"x": x - 10.0, "y": 100}]));
    let selected = shape(&mut s, json!([{"x": 100, "y": 100}, {"x": 200, "y": 100}, {"x": 100, "y": 200}]));
    assert_eq!(s.doc().unwrap().selection.objects, [selected]);
    let selection = s.doc().unwrap().selection.clone();
    let (before, undo) = (document(&s), undo_len(&s));
    let p = json!({"dx": 40, "dy": 0, "with": [{"id": neighbor, "anchors": [[0, 0]], "select": false}]});
    let error = s.execute("path.moveAnchors", &p).unwrap_err();
    assert_eq!(error.to_string(), "invalid parameters for `path.moveAnchors`: result would exceed the canvas (coordinates out of range)");
    assert_eq!((document(&s), undo_len(&s)), (before, undo));
    assert_eq!(s.doc().unwrap().selection, selection);
}

/// `select: false` moves the anchors of a path outside the selection, also those of a path with picked anchors.
#[test]
fn a_listed_path_can_move_without_joining_the_selection() {
    let (mut s, ids) = map();
    run(&mut s, "select.anchorsMany", json!({"items": [{"id": ids[0], "anchors": [[0, 0]]}, {"id": ids[1], "anchors": [[0, 1]]}]}));
    let with = json!([{"id": ids[1], "anchors": [[0, 2]], "select": false}, {"id": ids[2], "anchors": [[0, 3]], "select": false}]);
    run(&mut s, "path.moveAnchors", json!({"dx": 5, "dy": 0, "with": with}));
    assert_eq!(stayed(&s, &map().0, &ids), [vec![1, 2, 3], vec![0, 3], vec![0, 1, 2, 4]]);
    assert_eq!(picked(&s, &ids), [vec![(0, 0)], vec![(0, 1)], vec![]]);
    let error = s.execute("path.moveAnchors", &json!({"dx": 5, "dy": 0, "with": [{"id": ids[2], "anchors": [[0, 3]], "select": 1}]})).unwrap_err();
    assert!(error.to_string().contains("`select` must be true or false"), "{error}");
}

/// A Shift-click on a second shared edge adds it in each shape that has it.
#[test]
fn a_shift_click_adds_a_second_shared_edge() {
    let (mut s, ids) = map();
    click(&mut s, (200.0, 150.0), NONE);
    click(&mut s, (150.0, 200.0), Mods { shift: true, ..NONE });
    let segments = &s.doc().unwrap().selection.segments;
    let picked = ids.map(|id| segments.get(&id).into_iter().flatten().copied().collect::<Vec<_>>());
    assert_eq!(picked, [vec![(0, 1), (0, 2)], vec![(0, 3)], vec![(0, 0)]]);
}
