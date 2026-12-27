//! Live Corners: `object.setLiveShape` rounds the given corners of a live rectangle, the
//! Direct-Selected ones or all four, sets corner kinds, and keeps selected corners selected; and
//! does the same on any path's corners: a star, a live polygon, a pen path (#511).

use std::collections::BTreeSet;

use craft_geom::shapes::CornerKind;
use craft_geom::{Affine, ParamCurve, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{AnchorRef, LiveCorners, LiveShape, NodeKind};

use crate::*;

#[test]
fn an_edge_length_sizes_every_polygon_or_star_edge() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    for align in [false, true] {
        s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": align})).unwrap();
        for (command, params) in [
            ("shape.polygon", json!({"cx": 100, "cy": 100, "sides": 5, "edgeLength": 24})),
            ("shape.star", json!({"cx": 200, "cy": 200, "points": 6, "radius1": 30, "radius2": 10, "edgeLength": 24})),
        ] {
            let id = NodeId(s.execute(command, &params).unwrap()["id"].as_u64().unwrap());
            let (path, live) = node_path(&s, id);
            let anchors = &path.subpaths[0].anchors;
            for (a, b) in anchors.iter().zip(anchors.iter().cycle().skip(1)) {
                assert!((a.p.distance(b.p) - 24.0).abs() < 1e-9, "{command} with pixel alignment {align}: {a:?} to {b:?}");
            }
            if let Some(LiveShape::Star { r1, r2, .. }) = live {
                assert!((r1 / r2 - 3.0).abs() < 1e-9);
            }
            assert!(!s.doc().unwrap().doc.node(id).unwrap().extras().pixel_aligned);
            assert!(s.execute(command, &json!({"cx": 0, "cy": 0, "edgeLength": 0})).is_err());
        }
    }
}

#[test]
fn optional_edge_length_parameters_reject_null_and_omission_keeps_the_radius() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("document.setup", &json!({"alignNewObjectsToPixelGrid": true})).unwrap();
    for (command, mut params) in [
        ("shape.polygon", json!({"cx": 100, "cy": 100, "radius": 30, "edgeLength": null})),
        ("shape.star", json!({"cx": 100, "cy": 100, "radius1": 30, "edgeLength": null})),
    ] {
        let before = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        let error = s.execute(command, &params).unwrap_err().to_string();
        assert!(error.contains("edgeLength"), "{error}");
        assert!(s.doc().unwrap().doc == before);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
        params.as_object_mut().unwrap().remove("edgeLength");
        let id = NodeId(s.execute(command, &params).unwrap()["id"].as_u64().unwrap());
        assert!(s.doc().unwrap().doc.node(id).unwrap().extras().pixel_aligned);
        params["edgeLength"] = json!("24");
        assert!(s.execute(command, &params).is_err());
    }

    assert!(s.execute("shape.star", &json!({"cx": 100, "cy": 100, "edgeLength": 24, "radius1": null})).is_err());
    let id = NodeId(s.execute("shape.star", &json!({"cx": 100, "cy": 100, "edgeLength": 24})).unwrap()["id"].as_u64().unwrap());
    let (_, Some(LiveShape::Star { r1, r2, .. })) = node_path(&s, id) else { panic!("expected a live star") };
    assert!((r1 / r2 - 2.0).abs() < 1e-9);
}

/// A 100 × 60 pt live rectangle at (10, 10), selected.
fn session() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
    (s, NodeId(id))
}

fn run(s: &mut Session, p: Value) {
    s.execute("object.setLiveShape", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
}

fn corners(s: &Session, id: NodeId) -> ([f64; 4], [CornerKind; 4], usize) {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    let NodeKind::Path { live: Some(l), path, .. } = &n.kind else { panic!("not a live shape") };
    let LiveShape::Rectangle { radii, kinds, .. } = &**l else { panic!("not a live rectangle") };
    (*radii, *kinds, path.anchor_count())
}

fn selected_anchors(s: &Session, id: NodeId) -> Option<BTreeSet<AnchorRef>> {
    s.doc().unwrap().selection.partial(id).cloned()
}

fn anchors(v: &[usize]) -> BTreeSet<AnchorRef> {
    v.iter().map(|ai| (0, *ai)).collect()
}

#[test]
fn a_whole_rectangle_rounds_all_corners_and_given_corners_alone() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 8}));
    assert_eq!(corners(&s, id), ([8.0; 4], [CornerKind::Round; 4], 8));
    run(&mut s, json!({"id": id.0, "radius": 0}));
    // One corner: only it rounds, and the path gains one anchor (one undo step).
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, json!({"ids": [id.0], "corners": [1], "radius": 12}));
    assert_eq!(corners(&s, id), ([0.0, 12.0, 0.0, 0.0], [CornerKind::Round; 4], 5));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert!((b.x1 - 110.0).abs() < 1e-9 && (b.y0 - 10.0).abs() < 1e-9, "the shape keeps its bounds: {b:?}");
    // Kinds alone, then both; the others stay as they were.
    run(&mut s, json!({"corners": [1, 3], "kind": "chamfer"}));
    run(&mut s, json!({"corners": [3], "radius": 5, "kind": "invertedRound"}));
    assert_eq!(corners(&s, id), ([0.0, 12.0, 0.0, 5.0], [CornerKind::Round, CornerKind::Chamfer, CornerKind::Round, CornerKind::InvertedRound], 6));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(corners(&s, id).1[3], CornerKind::Chamfer);
}

/// The Corner menus of Rectangle Properties: a kind for all four corners or one, set on corners
/// with no radius too and leaving the radii as they are, in one undo step; the kind the corners
/// already have adds no step.
#[test]
fn rectangle_kind_menu_targets_all_or_one_corner_and_skips_noop_undo() {
    let (mut s, id) = session();
    run(&mut s, json!({"corners": [1], "radius": 12}));
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let undo = steps(&s);
    run(&mut s, json!({"corners": [0, 1, 2, 3], "kind": "invertedRound"}));
    assert_eq!(corners(&s, id).0, [0.0, 12.0, 0.0, 0.0]);
    assert_eq!(corners(&s, id).1, [CornerKind::InvertedRound; 4]);
    assert_eq!(steps(&s), undo + 1);
    run(&mut s, json!({"corners": [0, 1, 2, 3], "kind": "invertedRound"}));
    run(&mut s, json!({"corners": [2], "kind": "invertedRound"}));
    assert_eq!(steps(&s), undo + 1, "no step when nothing changes");
    run(&mut s, json!({"corners": [2], "kind": "chamfer"}));
    assert_eq!(corners(&s, id).1, [CornerKind::InvertedRound, CornerKind::InvertedRound, CornerKind::Chamfer, CornerKind::InvertedRound]);
    assert_eq!(corners(&s, id).0, [0.0, 12.0, 0.0, 0.0]);
    assert_eq!(steps(&s), undo + 2);
}

/// A kind the corners already have leaves a rectangle saved stretched by an older version as it
/// is, alone or beside a rectangle the kind changes: its scale stays in its transform.
#[test]
fn a_kind_the_corners_have_leaves_a_stretched_rectangle() {
    let (mut s, id) = session();
    let other = NodeId(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap());
    let stretched = LiveShape::Rectangle {
        w: 50.0,
        h: 60.0,
        radii: [10.0; 4],
        kinds: [CornerKind::Chamfer; 4],
        radii_relative: false,
        xf: Affine::translate((10.0, 10.0)) * Affine::scale_non_uniform(2.0, 1.0),
    };
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, live: Some(live), .. } = &mut d.node_mut(id).unwrap().kind else { panic!("not live") };
        **live = stretched.clone();
        *path = live.to_path();
    }
    let live = |s: &Session| node_path(s, id).1;
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let undo = steps(&s);
    run(&mut s, json!({"ids": [id.0], "kind": "chamfer"}));
    assert_eq!(live(&s), Some(stretched.clone()));
    assert_eq!(steps(&s), undo, "no step when nothing changes");
    run(&mut s, json!({"ids": [id.0, other.0], "kind": "chamfer"}));
    assert_eq!(live(&s), Some(stretched));
    assert_eq!(corners(&s, other).1, [CornerKind::Chamfer; 4]);
    assert_eq!(steps(&s), undo + 1);
}

/// A radius is stored on a corner that stores a larger radius drawn at the new value, alone or
/// beside another rectangle; the radius every target already stores adds no undo step.
#[test]
fn a_radius_reaches_a_rectangle_that_already_draws_it() {
    let (mut s, id) = session();
    let other = NodeId(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap());
    // 80 pt on every corner draws at 30 pt, half the 60 pt side.
    run(&mut s, json!({"ids": [id.0], "radius": 80}));
    assert_eq!(corners(&s, id).0, [80.0; 4]);
    let (path, live) = node_path(&s, id);
    let drawn = LiveCorners::new(&path, live.as_ref()).unwrap().drawn_radius(0);
    assert!((drawn - 30.0).abs() < 1e-9, "draws at {drawn}");
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let undo = steps(&s);
    run(&mut s, json!({"ids": [id.0], "corners": [1], "radius": 30}));
    assert_eq!(corners(&s, id).0, [80.0, 30.0, 80.0, 80.0]);
    assert_eq!(steps(&s), undo + 1);
    run(&mut s, json!({"ids": [id.0, other.0], "corners": [0], "radius": 30}));
    assert_eq!(corners(&s, id).0[0], 30.0);
    assert_eq!(corners(&s, other).0[0], 30.0);
    // The radius both already store adds no step.
    run(&mut s, json!({"ids": [id.0, other.0], "corners": [0], "radius": 30}));
    assert_eq!(steps(&s), undo + 2);
}

/// `rectanglesOnly` sets the live rectangles among the selection and leaves a polygon as it is; an
/// action that records it holds no ids, so playing it sets the rectangles selected then.
#[test]
fn rectangles_only_sets_the_selected_rectangles_when_an_action_plays() {
    let (mut s, id) = session();
    let polygon = NodeId(s.execute("shape.polygon", &json!({"cx": 300, "cy": 300, "radius": 40, "sides": 6})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0, polygon.0]})).unwrap();
    let start = s.journal.len();
    run(&mut s, json!({"rectanglesOnly": true, "corners": [0], "kind": "chamfer"}));
    assert_eq!(corners(&s, id).1[0], CornerKind::Chamfer);
    let NodeKind::Path { live: Some(l), .. } = &s.doc().unwrap().doc.node(polygon).unwrap().kind else { panic!("not live") };
    let LiveShape::Polygon { kinds, .. } = &**l else { panic!("not a polygon") };
    assert!(kinds.iter().all(|k| *k == CornerKind::Round), "the polygon keeps its corners: {kinds:?}");
    let action = s.journal_for_action(start);
    assert_eq!(action.len(), 1);
    assert_eq!(action[0].1.get("ids"), None);
    let other = NodeId(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [other.0, polygon.0]})).unwrap();
    s.replay(&action[0].0, &action[0].1).unwrap();
    assert_eq!(corners(&s, other).1[0], CornerKind::Chamfer);
}

/// #938: `items` rounds several objects in one step, each its own corners (or all of them).
#[test]
fn items_round_several_objects_each_its_own_corners() {
    let (mut s, a) = session();
    let b = NodeId(s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap());
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, json!({"items": [{"id": a.0, "corners": [2]}, {"id": b.0}], "radius": 6}));
    assert_eq!(corners(&s, a).0, [0.0, 0.0, 6.0, 0.0]);
    assert_eq!(corners(&s, b).0, [6.0; 4]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one step");
    for p in [
        json!({"items": 3, "radius": 1}),
        json!({"items": [{"corners": [1]}], "radius": 1}),
        json!({"items": [{"id": a.0, "corners": [9]}], "radius": 1}),
    ] {
        assert!(s.execute("object.setLiveShape", &p).is_err(), "{p}");
    }
}

#[test]
fn bad_corners_and_kinds_are_errors() {
    let (mut s, id) = session();
    for p in
        [json!({"corners": [4], "radius": 5}), json!({"corners": ["a"]}), json!({"corners": 1}), json!({"corners": [-1]}), json!({"kind": "wavy"})]
    {
        assert!(s.execute("object.setLiveShape", &p).is_err(), "{p}");
    }
    assert_eq!(corners(&s, id), ([0.0; 4], [CornerKind::Round; 4], 4), "nothing changed");
}

/// A side count that isn't a whole number from 3 to 1000, a negative radius and an unknown key
/// (at the top level or in one of `items`) are errors naming the key; the shapes and the undo
/// history stay as they were. A radius of 0 and the ends of the side range still work.
#[test]
fn bad_sides_radii_and_keys_are_errors() {
    let (mut s, id) = session();
    let poly = NodeId(s.execute("shape.polygon", &json!({"cx": 200, "cy": 200, "radius": 80, "sides": 6})).unwrap()["id"].as_u64().unwrap());
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (corners(s, id), st.doc.node(poly).unwrap().clone(), st.history.undo.len())
    };
    let before = state(&s);
    for (p, key) in [
        (json!({"ids": [poly.0], "sides": 2.5}), "`sides` must be a whole number from 3 to 1000, not 2.5"),
        (json!({"ids": [poly.0], "sides": -1}), "`sides` must be a whole number from 3 to 1000, not -1"),
        (json!({"ids": [poly.0], "sides": 2}), "`sides` must be a whole number from 3 to 1000, not 2"),
        (json!({"ids": [poly.0], "sides": 1001}), "`sides` must be a whole number from 3 to 1000, not 1001"),
        (json!({"ids": [id.0, poly.0], "radius": -4}), "`radius` must be a radius of 0 or more, not -4"),
        (json!({"items": [{"id": id.0, "corners": [0]}], "radius": -0.5}), "`radius` must be a radius of 0 or more, not -0.5"),
        (json!({"id": id.0, "path": [[0, 0]], "radius": 5}), "unknown parameter `path`"),
        (json!({"items": [{"id": id.0, "corner": [0]}], "radius": 5}), "unknown parameter `items[0].corner`; did you mean `items[0].corners`?"),
    ] {
        match s.execute("object.setLiveShape", &p) {
            Err(EngineError::BadParams { cmd, msg }) => assert!(cmd == "object.setLiveShape" && msg.starts_with(key), "{p}: {msg}"),
            other => panic!("{p}: {other:?}"),
        }
        assert_eq!(state(&s), before, "{p}");
    }
    run(&mut s, json!({"ids": [poly.0], "sides": 3}));
    assert!(matches!(node_path(&s, poly).1, Some(LiveShape::Polygon { sides: 3, .. })));
    run(&mut s, json!({"ids": [poly.0], "sides": 1000.0}));
    assert!(matches!(node_path(&s, poly).1, Some(LiveShape::Polygon { sides: 1000, .. })));
    run(&mut s, json!({"id": id.0, "radius": 6}));
    run(&mut s, json!({"id": id.0, "radius": 0}));
    assert_eq!(corners(&s, id).0, [0.0; 4]);
}

/// Saved steps play as they did before `sides` and `radius` were checked: a negative radius
/// removes the rounding, a whole side count outside 3 to 1000 is brought into that range, and a
/// fractional or negative side count is ignored.
#[test]
fn saved_steps_with_out_of_range_sides_or_radius_still_play() {
    let (mut s, id) = session();
    let poly = NodeId(s.execute("shape.polygon", &json!({"cx": 200, "cy": 200, "radius": 80, "sides": 6})).unwrap()["id"].as_u64().unwrap());
    let replay = |s: &mut Session, p: Value| s.replay("object.setLiveShape", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    run(&mut s, json!({"id": id.0, "radius": 6}));
    replay(&mut s, json!({"id": id.0, "radius": -4}));
    assert_eq!(corners(&s, id).0, [0.0; 4]);
    let sides = |s: &Session| match node_path(s, poly).1 {
        Some(LiveShape::Polygon { sides, .. }) => sides,
        other => panic!("{other:?}"),
    };
    for (n, want) in [(json!(2), 3), (json!(1001), 1000), (json!(2.5), 1000), (json!(-1), 1000), (json!(5.0), 5)] {
        replay(&mut s, json!({"ids": [poly.0], "sides": n}));
        assert_eq!(sides(&s), want, "{n}");
    }
    // A direct call still refuses them.
    assert!(s.execute("object.setLiveShape", &json!({"id": id.0, "radius": -4})).is_err());
    assert!(s.execute("object.setLiveShape", &json!({"ids": [poly.0], "sides": 2})).is_err());
}

#[test]
fn direct_selected_corners_round_alone_and_stay_selected() {
    let (mut s, id) = session();
    // Direct Selection picks the top-right and bottom-left corners.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 1], [0, 3]], "mode": "set"})).unwrap();
    run(&mut s, json!({"radius": 10}));
    assert_eq!(corners(&s, id), ([0.0, 10.0, 0.0, 10.0], [CornerKind::Round; 4], 6));
    // Anchors: top-left, top-right's two, bottom-right, bottom-left's two.
    assert_eq!(selected_anchors(&s, id), Some(anchors(&[1, 2, 4, 5])));
    // The same corners again (a field in the Properties panel), now with their two anchors each.
    run(&mut s, json!({"kind": "chamfer"}));
    assert_eq!(corners(&s, id).1, [CornerKind::Round, CornerKind::Chamfer, CornerKind::Round, CornerKind::Chamfer]);
    run(&mut s, json!({"radius": 0}));
    assert_eq!(corners(&s, id).2, 4);
    assert_eq!(selected_anchors(&s, id), Some(anchors(&[1, 3])));
    // Undo brings back the selection with the shape.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(selected_anchors(&s, id), Some(anchors(&[1, 2, 4, 5])));
    // Explicit corners win over the selection, which follows its own corners.
    run(&mut s, json!({"corners": [0], "radius": 4}));
    assert_eq!(corners(&s, id).0, [4.0, 10.0, 0.0, 10.0]);
    assert_eq!(selected_anchors(&s, id), Some(anchors(&[1, 2, 4, 5])), "the top-left corner comes first and last");
}

#[test]
fn a_drag_previews_one_corner_and_commits_one_step() {
    let (mut s, id) = session();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 2]], "mode": "set"})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    s.begin_interaction("Corner Radius").unwrap();
    for r in [5.0, 9.0, 14.0] {
        s.preview("object.setLiveShape", &json!({"id": id.0, "radius": r, "corners": [2]})).unwrap();
    }
    s.commit_interaction().unwrap();
    assert_eq!(corners(&s, id), ([0.0, 0.0, 14.0, 0.0], [CornerKind::Round; 4], 5));
    assert_eq!(selected_anchors(&s, id), Some(anchors(&[2, 3])));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

#[test]
fn direct_selection_drags_the_rounded_corner_of_an_expanded_octagon() {
    use vectorcraft_tools::corners::CornerWidgets;
    use vectorcraft_tools::{PointerEvent, PointerKind};

    let (mut s, _) = session();
    let center = Point::new(200.0, 200.0);
    let id = NodeId(s.execute("shape.polygon", &json!({"cx":center.x,"cy":center.y,"radius":100,"sides":8})).unwrap()["id"].as_u64().unwrap());
    run(&mut s, json!({"id": id.0, "radius": 14, "corners": [0, 2, 4, 6]}));
    let corner = BTreeSet::from([0]);
    let before = node_path(&s, id).0.clone();
    let rounded = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let picks = rounded.anchors_of(&corner);
    assert_eq!(picks.len(), 2);
    let initial_radius = rounded.drawn_radius(0);
    assert!(initial_radius > 0.0);
    let ends: Vec<_> = picks.iter().map(|&(_, ai)| before.subpaths[0].anchors[ai].p).collect();
    let bounds = craft_geom::Rect::from_points(ends[0], ends[1]);
    let view = ViewInfo::default();
    s.select_tool("directSelection", view).unwrap();
    s.execute("select.anchors", &json!({"id":id.0,"anchors":picks,"mode":"set"})).unwrap();
    let at = {
        let st = s.doc().unwrap();
        let widgets = CornerWidgets::showing(&st.doc, &st.selection, view.zoom, true, true, 180.0).unwrap();
        let picked: Vec<_> = widgets.visible_on().filter(|&(_, _, picked)| picked).collect();
        assert_eq!(picked.len(), 1);
        picked[0].1
    };
    s.execute("object.expandShape", &json!({})).unwrap();
    assert!(node_path(&s, id).1.is_none(), "the starting outline is expanded");
    s.execute("select.none", &json!({})).unwrap();
    let pointer = |s: &mut Session, kind, point: Point| s.pointer(&PointerEvent::new(kind, point.x, point.y), view).unwrap();
    let from = Point::new(bounds.min_x() - 5.0, bounds.min_y() - 16.0);
    let to = Point::new(bounds.max_x() + 5.0, bounds.max_y() + 5.0);
    pointer(&mut s, PointerKind::Down, from);
    pointer(&mut s, PointerKind::Drag, to);
    pointer(&mut s, PointerKind::Up, to);
    assert_eq!(selected_anchors(&s, id), Some(picks.clone()), "marquee picks the arc's two anchors");

    let undo = s.doc().unwrap().history.undo.len();
    let inward = at + (center - at).normalize() * 12.0;
    pointer(&mut s, PointerKind::Down, at);
    pointer(&mut s, PointerKind::Drag, inward);
    pointer(&mut s, PointerKind::Up, inward);
    let edited = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    assert!(edited.drawn_radius(0) > initial_radius, "dragging the widget increases the radius");
    let after = node_path(&s, id).0;
    assert_eq!(after.anchor_count(), before.anchor_count());
    for (i, (old, new)) in before.subpaths[0].anchors.iter().zip(&after.subpaths[0].anchors).enumerate() {
        if picks.contains(&(0, i)) {
            assert!(old.p.distance(new.p) > 1.0, "the selected arc endpoint moves along its side");
        } else {
            assert!(old.p.distance(new.p) < 1e-8, "anchor {i} stays put: {old:?} to {new:?}");
        }
    }
    assert_eq!(selected_anchors(&s, id), Some(picks));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

/// How far each corner's cut reaches along x and y (top-left, top-right, bottom-right,
/// bottom-left) of a rectangle with four cut corners: equal for a circular arc.
fn spans(s: &Session, id: NodeId) -> Vec<(f64, f64)> {
    let NodeKind::Path { path, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("not a path") };
    let a: Vec<_> = path.subpaths[0].anchors.iter().map(|a| a.p).collect();
    assert_eq!(a.len(), 8, "four cut corners");
    [(7, 0), (1, 2), (3, 4), (5, 6)].iter().map(|(i, j)| ((a[*j].x - a[*i].x).abs(), (a[*j].y - a[*i].y).abs())).collect()
}

fn assert_spans(s: &Session, id: NodeId, want: [f64; 4]) {
    let got = spans(s, id);
    let ok = got.iter().zip(want).all(|((x, y), r)| (x - r).abs() < 1e-9 && (y - r).abs() < 1e-9);
    assert!(ok, "corners span {got:?}, want circles of radii {want:?}");
}

/// #442: on a rectangle that isn't square, every corner is the same circle, also past the limit
/// and on a shape from a file that kept an uneven scale in its transform (before #291).
#[test]
fn corners_of_a_non_square_rectangle_are_alike_circles() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 12}));
    assert_spans(&s, id, [12.0; 4]);
    // Past half the shorter side, every corner stops there.
    run(&mut s, json!({"radius": 45}));
    assert_spans(&s, id, [30.0; 4]);
    // A 50 × 60 rectangle with 10 pt corners, saved stretched to 100 × 60: 20 × 10 ellipses.
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, live: Some(live), .. } = &mut d.node_mut(id).unwrap().kind else { panic!("not live") };
        let xf = Affine::translate((10.0, 10.0)) * Affine::scale_non_uniform(2.0, 1.0);
        **live = LiveShape::Rectangle { w: 50.0, h: 60.0, radii: [10.0; 4], kinds: Default::default(), radii_relative: false, xf };
        *path = live.to_path();
    }
    assert_eq!(spans(&s, id)[0], (20.0, 10.0));
    // Rounding one corner makes every corner a circle: the others of the mean radius.
    run(&mut s, json!({"corners": [1], "radius": 12}));
    let mean = 10.0 * 2f64.sqrt();
    assert_spans(&s, id, [mean, 12.0, mean, mean]);
    let b = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert!((b.x0 - 10.0).abs() < 1e-9 && (b.x1 - 110.0).abs() < 1e-9 && (b.y1 - 70.0).abs() < 1e-9, "same bounds: {b:?}");
    run(&mut s, json!({"radius": 8}));
    assert_spans(&s, id, [8.0; 4]);
}

/// A circle 100 pt across around (100, 100), and a rectangle whose left edge runs through its
/// center.
fn circle_and_rectangle() -> (Session, [NodeId; 2]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let ids = [
        ("shape.ellipse", json!({"x": 50, "y": 50, "width": 100, "height": 100})),
        ("shape.rectangle", json!({"x": 100, "y": 30, "width": 80, "height": 140})),
    ]
    .map(|(command, params)| NodeId(s.execute(command, &params).unwrap()["id"].as_u64().unwrap()));
    (s, ids)
}

/// #14836: the half circle that Minus Front leaves has one anchor at each end of its straight side,
/// so the Round Corners effect and a corner radius round both corners.
#[test]
fn a_half_circle_from_minus_front_rounds_at_both_corners() {
    let (mut s, ids) = circle_and_rectangle();
    s.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
    let made = s.execute("object.pathfinder.minusFront", &json!({})).unwrap();
    let id = NodeId(made["ids"][0].as_u64().unwrap());
    let half = node_path(&s, id).0;
    assert_eq!(half.anchor_count(), 3, "{half:?}");

    let check = |what: &str, rounded: &craft_geom::PathData| {
        assert_eq!(rounded.subpaths.len(), 1, "{what}: {rounded:?}");
        let outline = &rounded.subpaths[0];
        // Two anchors for each of the two corners, and the one in the middle of the arc.
        assert_eq!(outline.anchors.len(), 5, "{what}: {rounded:?}");
        // Each cut starts 15 pt from the corner along the straight side, and the corner is gone.
        for (corner, cut) in [(50.0, 65.0), (150.0, 135.0)] {
            let (corner, cut) = (Point::new(100.0, corner), Point::new(100.0, cut));
            assert!(outline.anchors.iter().all(|a| a.p.distance(corner) > 10.0), "{what}: {corner:?} is still sharp: {rounded:?}");
            // The segment from the cut to the arc bulges toward the corner: a straight chamfer does not.
            let rounding = (0..outline.segment_count())
                .map(|i| outline.segment(i))
                .find(|c| [(c.p0, c.p3), (c.p3, c.p0)].iter().any(|(a, b)| a.distance(cut) < 0.01 && b.x < 99.0))
                .unwrap_or_else(|| panic!("{what}: no rounding from {cut:?}: {rounded:?}"));
            let bulge = rounding.p0.midpoint(rounding.p3).distance(corner) - rounding.eval(0.5).distance(corner);
            assert!(bulge > 3.0, "{what}: the cut at {corner:?} bulges {bulge} pt: {rounded:?}");
        }
    };
    s.execute("effect.apply", &json!({"effect": "stylize.roundCorners", "item": null, "params": {"radius": 15}})).unwrap();
    let effects = s.doc().unwrap().doc.node(id).unwrap().appearance.effects.clone();
    check("Round Corners", &vectorcraft_render::effects::apply_geometry(&effects, &half, half.bounds().unwrap()));
    s.execute("edit.undo", &json!({})).unwrap();
    run(&mut s, json!({"ids": [id.0], "radius": 15}));
    check("a corner radius", &node_path(&s, id).0);
}

/// #14836: Divide, the Shape Builder, Line Cut and the Knife leave one anchor where the cut crosses
/// the circle, in each piece.
#[test]
fn cuts_through_a_circle_leave_one_anchor_at_each_crossing() {
    // The areas of the half circle, the whole rectangle and the rectangle without its half circle.
    let half = std::f64::consts::PI * 50.0 * 50.0 / 2.0;
    let whole = 80.0 * 140.0;
    let rest = whole - half;
    // Both shapes are selected, or the circle alone for a cut along a line. The areas of the pieces
    // are in ascending order, and the rectangle left alone counts as a piece.
    for (command, params, selected, areas) in [
        ("object.pathfinder.divide", json!({}), 2, vec![half, half, rest]),
        ("shapeBuilder.merge", json!({"points": [[125, 100]], "erase": true}), 2, vec![half, rest]),
        ("path.lineCut", json!({"from": [100, 20], "to": [100, 180]}), 1, vec![half, half, whole]),
        ("path.knife", json!({"points": [[100, 20], [100, 180]]}), 1, vec![half, half, whole]),
    ] {
        let (mut s, ids) = circle_and_rectangle();
        s.execute("select.set", &json!({"ids": ids[..selected].iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
        s.execute(command, &params).unwrap();
        let mut outlines = vec![];
        s.doc().unwrap().doc.walk(|n| {
            if let NodeKind::Path { path, .. } = &n.kind {
                outlines.extend(path.subpaths.iter().cloned());
            }
        });
        let mut got: Vec<f64> = outlines.iter().map(|o| o.signed_area().abs()).collect();
        got.sort_by(f64::total_cmp);
        let cut = got.len() == areas.len() && got.iter().zip(&areas).all(|(a, b)| (a - b).abs() < 5.0);
        assert!(cut, "{command}: pieces of {got:?} pt², want {areas:?}: {outlines:?}");
        for outline in &outlines {
            for (i, a) in outline.anchors.iter().enumerate() {
                let near = outline.anchors.iter().skip(i + 1).find(|b| a.p.distance(b.p) < 1.0);
                assert!(near.is_none(), "{command}: two anchors on one spot, {a:?} and {near:?}");
            }
        }
    }
}

/// A selected five-pointed live star at (200, 200) of radii 60 and 30.
fn star(s: &mut Session) -> NodeId {
    NodeId(s.execute("shape.star", &json!({"cx": 200, "cy": 200, "radius1": 60, "radius2": 30})).unwrap()["id"].as_u64().unwrap())
}

fn node_path(s: &Session, id: NodeId) -> (craft_geom::PathData, Option<LiveShape>) {
    let NodeKind::Path { path, live, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("not a path") };
    (path.clone(), live.as_deref().cloned())
}

/// The radius and kind every corner of `id` shares, and how many corners it has.
fn style(s: &Session, id: NodeId) -> (Option<f64>, Option<CornerKind>, usize) {
    let c = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let (r, k) = c.style(&c.all());
    (r, k, c.corners.len())
}

/// The radius set on each of the first `N` corners of `id`.
fn radii<const N: usize>(s: &Session, id: NodeId) -> [f64; N] {
    let c = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    std::array::from_fn(|k| c.radius(k))
}

/// #511: a live star rounds all ten corners as one step, keeps them editable (a new radius cuts
/// the outline again rather than the cut path), and is the sharp star again at 0.
#[test]
fn a_star_rounds_its_corners_and_keeps_them_live() {
    let (mut s, _) = session();
    let id = star(&mut s);
    let (sharp, _) = node_path(&s, id);
    assert_eq!(style(&s, id), (Some(0.0), Some(CornerKind::Round), 10));
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, json!({"radius": 4}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let (path, live) = node_path(&s, id);
    assert_eq!(path.anchor_count(), 20);
    assert!(matches!(&live, Some(l @ LiveShape::Star { points: 5, .. }) if l.polygon_outline() == sharp), "{live:?}");
    assert_eq!(style(&s, id), (Some(4.0), Some(CornerKind::Round), 10));
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().kind_label(), "Star");
    run(&mut s, json!({"radius": 6, "kind": "chamfer"}));
    assert_eq!((node_path(&s, id).0.anchor_count(), style(&s, id)), (20, (Some(6.0), Some(CornerKind::Chamfer), 10)));
    run(&mut s, json!({"radius": 0, "kind": "round"}));
    let (path, live) = node_path(&s, id);
    assert_eq!(path, sharp);
    assert!(matches!(&live, Some(LiveShape::Star { radii, kinds, .. }) if radii.is_empty() && kinds.is_empty()), "{live:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(style(&s, id).0, Some(6.0));
}

/// #4339: a live star takes a new point count and ratio from `object.setLiveShape` in one undo
/// step each, keeps the corner radius its corners shared, and records nothing when the values
/// are the ones it has. A count or ratio out of range is an error that changes nothing.
#[test]
fn a_live_star_takes_a_new_point_count_and_ratio() {
    let (mut s, _) = session();
    let id = star(&mut s);
    assert_eq!(node_path(&s, id).0.anchor_count(), 10);
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, json!({"points": 8}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let (path, live) = node_path(&s, id);
    assert_eq!(path.anchor_count(), 16);
    assert_eq!(live.as_ref().and_then(LiveShape::star_points), Some(8));
    // The same count again: no undo step.
    run(&mut s, json!({"points": 8}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    run(&mut s, json!({"ratio": 0.25}));
    let (_, live) = node_path(&s, id);
    assert!(matches!(live, Some(LiveShape::Star { r1, r2, .. }) if r1 == 60.0 && (r2 - 15.0).abs() < 1e-9));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 2);
    // The shared corner radius spreads to the new corners.
    run(&mut s, json!({"radius": 3}));
    run(&mut s, json!({"points": 6}));
    assert_eq!(style(&s, id), (Some(3.0), Some(CornerKind::Round), 12));
    for bad in [
        json!({"points": 1}),
        json!({"points": 1001}),
        json!({"points": 5.5}),
        json!({"ratio": 1.5}),
        json!({"ratio": -0.1}),
        json!({"ratio": 0}),
        json!({"points": 7, "radius": 2}),
    ] {
        let before = node_path(&s, id);
        assert!(s.execute("object.setLiveShape", &bad).is_err(), "{bad}");
        assert_eq!(node_path(&s, id), before, "{bad}");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let (path, live) = node_path(&s, id);
    assert_eq!(path.anchor_count(), 10);
    assert_eq!(live.as_ref().and_then(LiveShape::star_points), Some(5));
    // Anchors selected on the old layout are dropped with a new point count.
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 8]], "mode": "set"})).unwrap();
    run(&mut s, json!({"id": id.0, "points": 3}));
    assert_eq!(selected_anchors(&s, id), None);
    // A star whose outer radius is 0 has no ratio to set.
    let flat = NodeId(s.execute("shape.star", &json!({"cx": 50, "cy": 50, "radius1": 0, "radius2": 10})).unwrap()["id"].as_u64().unwrap());
    let before = node_path(&s, flat);
    assert!(s.execute("object.setLiveShape", &json!({"id": flat.0, "ratio": 0.5})).is_err());
    assert_eq!(node_path(&s, flat), before);
}

/// A ratio that changes how many anchors a rounded star draws can't come with a radius: the
/// corners selected before it would no longer name the same corners. A ratio alone still drops
/// the stale anchor selection.
#[test]
fn a_ratio_that_relays_a_rounded_star_is_not_set_with_a_radius() {
    let (mut s, _) = session();
    // At this ratio the inner points lie on the lines between the outer ones.
    let flat = 36f64.to_radians().cos();
    let id = star(&mut s);
    run(&mut s, json!({"id": id.0, "radius": 4}));
    let rounded = node_path(&s, id).0.anchor_count();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    let before = (node_path(&s, id), selected_anchors(&s, id));
    let err = s.execute("object.setLiveShape", &json!({"id": id.0, "ratio": flat, "radius": 6})).unwrap_err();
    assert!(err.to_string().contains("`ratio`"), "{err}");
    assert_eq!((node_path(&s, id), selected_anchors(&s, id)), before);
    // The same ratio alone lays the anchors out again and drops the selection.
    run(&mut s, json!({"id": id.0, "ratio": flat}));
    assert_ne!(node_path(&s, id).0.anchor_count(), rounded);
    assert_eq!(selected_anchors(&s, id), None);
    // A ratio that keeps the anchors still goes with a radius.
    let other = star(&mut s);
    run(&mut s, json!({"id": other.0, "radius": 4}));
    run(&mut s, json!({"id": other.0, "ratio": 0.4, "radius": 5}));
    assert_eq!(style(&s, other).0, Some(5.0));
}

/// Each corner stops at its own limit: its cut reaches halfway along its shorter side, so a
/// star's neighbouring corners meet without overlapping.
#[test]
fn star_corners_stop_at_their_own_limit() {
    let (mut s, _) = session();
    let id = star(&mut s);
    run(&mut s, json!({"radius": 1000}));
    let (path, live) = node_path(&s, id);
    let Some(l @ LiveShape::Star { .. }) = live else { panic!("live corners") };
    let base = l.polygon_outline();
    // Every cut ends at the middle of a side: each side's two cuts meet there.
    let sp = &base.subpaths[0];
    for (i, a) in sp.anchors.iter().enumerate() {
        let mid = a.p.midpoint(sp.anchors[(i + 1) % 10].p);
        assert!(path.anchors().any(|(_, _, b)| b.p.distance(mid) < 1e-9), "a cut ends at {mid:?}");
    }
    assert_eq!(style(&s, id).0, Some(1000.0), "the radius set is kept; it draws as large as fits");
}

/// #511: Direct Selection picks one of the star's anchors: that corner alone rounds, and both of
/// its new anchors stay selected.
#[test]
fn a_direct_selected_star_anchor_rounds_its_corner_alone() {
    let (mut s, _) = session();
    let id = star(&mut s);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    run(&mut s, json!({"radius": 5}));
    assert_eq!(node_path(&s, id).0.anchor_count(), 11);
    // The top tip's cut ends the path and starts it.
    assert_eq!(selected_anchors(&s, id), Some(anchors(&[0, 10])));
    assert_eq!(radii::<2>(&s, id), [5.0, 0.0]);
    // Explicit corners, as MCP and the widgets give them.
    run(&mut s, json!({"id": id.0, "corners": [1, 3], "radius": 2}));
    assert_eq!(radii::<4>(&s, id), [5.0, 2.0, 0.0, 2.0]);
    // Past the outline's last anchor is an error, and nothing changes.
    assert!(s.execute("object.setLiveShape", &json!({"id": id.0, "corners": [10], "radius": 1})).is_err());
    assert_eq!(node_path(&s, id).0.anchor_count(), 13);
}

/// A live polygon stays live with cut corners, which keep their radius as its sides change and
/// stay circular when it is scaled unevenly (the radius scales by the mean scale).
#[test]
fn a_polygon_keeps_its_corners_through_sides_and_scales() {
    let (mut s, _) = session();
    let id = NodeId(s.execute("shape.polygon", &json!({"cx": 200, "cy": 200, "radius": 80, "sides": 6})).unwrap()["id"].as_u64().unwrap());
    run(&mut s, json!({"radius": 10}));
    let (path, live) = node_path(&s, id);
    assert_eq!(path.anchor_count(), 12);
    assert!(matches!(live, Some(LiveShape::Polygon { sides: 6, .. })));
    run(&mut s, json!({"sides": 8}));
    assert_eq!((node_path(&s, id).0.anchor_count(), style(&s, id)), (16, (Some(10.0), Some(CornerKind::Round), 8)));
    s.execute("object.scale", &json!({"sx": 400, "sy": 100, "corners": true})).unwrap();
    assert!(matches!(node_path(&s, id).1, Some(LiveShape::Polygon { .. })));
    assert!((style(&s, id).0.unwrap() - 20.0).abs() < 1e-9);
    // Every cut is a circle of that radius: its ends are as far from its centre.
    let path = node_path(&s, id).0;
    let c = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    for k in &c.corners {
        let centre = k.on_bisector(20.0 / k.sin());
        let ends = path.anchors().filter(|(_, _, a)| (a.p.distance(centre) - 20.0).abs() < 1e-6).count();
        assert_eq!(ends, 2, "corner {} is circular", k.index);
    }
}

/// #511: a pen path's corners round; its ends don't. An ellipse has no corners to round.
#[test]
fn a_pen_path_rounds_its_corners_but_not_its_ends() {
    let (mut s, _) = session();
    let pen = json!({"anchors": [{"x": 10, "y": 200}, {"x": 110, "y": 100}, {"x": 210, "y": 200}, {"x": 310, "y": 100}]});
    let id = NodeId(s.execute("path.create", &pen).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    run(&mut s, json!({"radius": 8}));
    let path = node_path(&s, id).0;
    assert_eq!(path.anchor_count(), 6);
    let sp = &path.subpaths[0];
    assert_eq!((sp.anchors[0].p.x, sp.anchors[5].p.x), (10.0, 310.0), "the ends stay");
    let e = NodeId(s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 50, "height": 30})).unwrap()["id"].as_u64().unwrap());
    let before = node_path(&s, e);
    run(&mut s, json!({"id": e.0, "radius": 8}));
    assert_eq!(node_path(&s, e), before);
}

/// #812: an ellipse's Pie Start and End Angle cut it as a pie; Invert Pie shows the other part;
/// one undo step each; a bad angle is an error.
#[test]
fn an_ellipse_takes_pie_angles_and_inverts() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let id = NodeId(s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap());
    let pie = |s: &Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Path { live: Some(l), path, .. } => match &**l {
            LiveShape::Ellipse { pie, .. } => (*pie, path.bounds().unwrap()),
            k => panic!("{k:?}"),
        },
        k => panic!("{k:?}"),
    };
    s.execute("object.setLiveShape", &json!({"pieStart": 0, "pieEnd": 90})).unwrap();
    let (p, b) = pie(&s);
    assert_eq!(p, (0.0, 90.0));
    assert!((b.x0 - 100.0).abs() < 1e-6 && (b.y1 - 50.0).abs() < 1e-6, "the quarter up and right of the centre: {b:?}");
    s.execute("object.setLiveShape", &json!({"invertPie": true})).unwrap();
    let (p, b) = pie(&s);
    assert_eq!(p, (90.0, 360.0));
    assert!(b.x0.abs() < 1e-6 && (b.y1 - 100.0).abs() < 1e-6, "the other three quarters: {b:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pie(&s).0, (0.0, 90.0));
    // 0 to 360 (or an end of 0) is the whole ellipse again.
    s.execute("object.setLiveShape", &json!({"pieStart": 0, "pieEnd": 0})).unwrap();
    assert_eq!(pie(&s).0, (0.0, 360.0));
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchor_count(), 4);
    assert!(s.execute("object.setLiveShape", &json!({"pieStart": "half"})).is_err());
}

/// Constrain Pie Angle (`constrainPie`): a new Pie Start or End Angle moves the other angle by as
/// much, so each selected ellipse keeps its own span, across 0° too; a whole ellipse stays whole;
/// after Invert Pie the inverted span is kept; one undo step for all of them; the angle each
/// already has records nothing; and `constrainPie` with both angles, with neither, with Invert Pie
/// or as text is an error that changes nothing.
#[test]
fn constrain_pie_keeps_each_ellipses_span() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
    let [a, b, c] = [0, 100, 200].map(|y| id(s.execute("shape.ellipse", &json!({"x": 0, "y": y, "width": 200, "height": 80})).unwrap()));
    run(&mut s, json!({"ids": [a.0], "pieStart": 300, "pieEnd": 60}));
    run(&mut s, json!({"ids": [b.0], "pieStart": 0, "pieEnd": 90}));
    let pies = |s: &Session| {
        [a, b, c].map(|i| match &s.doc().unwrap().doc.node(i).unwrap().kind {
            NodeKind::Path { live: Some(l), .. } => match &**l {
                LiveShape::Ellipse { pie, .. } => *pie,
                k => panic!("{k:?}"),
            },
            k => panic!("{k:?}"),
        })
    };
    let near = |p: (f64, f64), q: (f64, f64)| (p.0 - q.0).abs() < 1e-9 && (p.1 - q.1).abs() < 1e-9;
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let n = undo(&s);
    // 300° to 60° spans 120°, through 0°; 0° to 90° spans 90°; the third ellipse is whole.
    run(&mut s, json!({"ids": [a.0, b.0, c.0], "pieStart": 350, "constrainPie": true}));
    let [pa, pb, pc] = pies(&s);
    assert!(near(pa, (350.0, 110.0)) && near(pb, (350.0, 80.0)), "{pa:?} {pb:?}");
    assert!(near(pc, (350.0, 350.0)), "{pc:?}");
    assert_eq!(s.doc().unwrap().doc.node(c).unwrap().path_data().unwrap().anchor_count(), 4, "the whole ellipse stays whole");
    assert_eq!(undo(&s), n + 1, "one undo step");
    run(&mut s, json!({"ids": [a.0, b.0], "pieEnd": 20, "constrainPie": true}));
    let [pa, pb, _] = pies(&s);
    assert!(near(pa, (260.0, 20.0)) && near(pb, (290.0, 20.0)), "{pa:?} {pb:?}");
    let n = undo(&s);
    run(&mut s, json!({"ids": [a.0, b.0], "pieEnd": 380, "constrainPie": true}));
    assert_eq!(undo(&s), n, "the end each already has: no undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    let [pa, pb, _] = pies(&s);
    assert!(near(pa, (350.0, 110.0)) && near(pb, (350.0, 80.0)), "{pa:?} {pb:?}");
    // Inverted, 80° to 350° spans 270°, and a linked edit keeps that.
    run(&mut s, json!({"ids": [b.0], "invertPie": true}));
    run(&mut s, json!({"ids": [b.0], "pieStart": 0, "constrainPie": true}));
    assert!(near(pies(&s)[1], (0.0, 270.0)), "{:?}", pies(&s)[1]);
    let before = (undo(&s), pies(&s));
    for (p, want) in [
        (json!({"ids": [b.0], "pieStart": 10, "pieEnd": 20, "constrainPie": true}), "needs one of"),
        (json!({"ids": [b.0], "constrainPie": true}), "needs one of"),
        (json!({"ids": [b.0], "pieStart": 10, "constrainPie": true, "invertPie": true}), "needs one of"),
        (json!({"ids": [b.0], "pieStart": 10, "constrainPie": "yes"}), "`constrainPie` must be true or false"),
    ] {
        let r = s.execute("object.setLiveShape", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains(want)), "{p}: {r:?}");
        assert_eq!((undo(&s), pies(&s)), before, "{p}");
    }
    // Off, each angle is set on its own, as before.
    run(&mut s, json!({"ids": [b.0], "pieStart": 90, "constrainPie": false}));
    assert!(near(pies(&s)[1], (90.0, 270.0)), "{:?}", pies(&s)[1]);
}

/// Invert Pie and Make Sides Equal given as text or as another value that is not true or false are
/// an error naming the key: the ellipse's pie, the polygon and the undo history stay as they were.
/// So is a null. True makes the change, and false leaves the shape as it is.
#[test]
fn invert_pie_and_make_sides_equal_refuse_a_boolean_given_as_text() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
    let ellipse = id(s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 200, "height": 100})).unwrap());
    run(&mut s, json!({"id": ellipse.0, "pieStart": 0, "pieEnd": 90}));
    let polygon = id(s.execute("shape.polygon", &json!({"cx": 200, "cy": 200, "radius": 50, "sides": 6})).unwrap());
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    let shapes = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        [ellipse, polygon].map(|i| match &d.node(i).unwrap().kind {
            NodeKind::Path { live: Some(l), .. } => (**l).clone(),
            k => panic!("{k:?}"),
        })
    };
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = (undo(&s), shapes(&s));
    for (key, p) in [
        ("invertPie", json!({"id": ellipse.0, "invertPie": "true"})),
        ("invertPie", json!({"id": ellipse.0, "pieEnd": 180, "invertPie": 1})),
        ("makeSidesEqual", json!({"id": polygon.0, "makeSidesEqual": "true"})),
        ("makeSidesEqual", json!({"id": polygon.0, "sides": 5, "makeSidesEqual": [true]})),
        ("makeSidesEqual", json!({"id": polygon.0, "makeSidesEqual": null})),
    ] {
        let r = s.execute("object.setLiveShape", &p);
        let want = format!("`{key}` must be true or false");
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{p}: {r:?}");
        assert_eq!((undo(&s), shapes(&s)), before, "{p}");
    }
    for p in [json!({"id": ellipse.0, "invertPie": false}), json!({"id": polygon.0, "makeSidesEqual": false})] {
        run(&mut s, p);
    }
    assert_eq!((undo(&s), shapes(&s)), before);
    run(&mut s, json!({"id": ellipse.0, "invertPie": true}));
    run(&mut s, json!({"id": polygon.0, "makeSidesEqual": true}));
    let [LiveShape::Ellipse { pie, .. }, l] = shapes(&s) else { panic!("an ellipse and a polygon") };
    assert_eq!(pie, (90.0, 360.0));
    assert!(l.polygon_sides_equal());
}

/// The Selection tool's pie widgets: dragging the End widget from 0° to straight up sets Pie End
/// Angle to 90 in one undo step; on an inverted pie a drag moves only the dragged angle; a
/// double-click on a widget makes the ellipse whole again in one step.
#[test]
fn dragging_and_double_clicking_the_pie_widgets() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let id = NodeId(s.execute("shape.ellipse", &json!({"x": 50, "y": 100, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap());
    let pie = |s: &Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Path { live: Some(l), .. } => match &**l {
            LiveShape::Ellipse { pie, .. } => *pie,
            k => panic!("{k:?}"),
        },
        k => panic!("{k:?}"),
    };
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let gesture = |s: &mut Session, events: &[(PointerKind, f64, f64)]| {
        for (kind, x, y) in events {
            s.pointer(&PointerEvent::new(*kind, *x, *y).with_mods(Mods::default()), v).unwrap();
        }
    };
    // The center is (150, 150); both widgets of the whole ellipse sit 12 pt right of (250, 150).
    let n = steps(&s);
    gesture(&mut s, &[(PointerKind::Down, 262.0, 150.0), (PointerKind::Drag, 150.0, 20.0), (PointerKind::Up, 150.0, 20.0)]);
    assert!(near(pie(&s), (0.0, 90.0)), "{:?}", pie(&s));
    assert_eq!(steps(&s), n + 1);
    // Inverted, the pie runs from 90° to 360°: dragging the End widget (back at 0°) to 270°
    // leaves the start at 90°.
    s.execute("object.setLiveShape", &json!({"invertPie": true})).unwrap();
    assert!(near(pie(&s), (90.0, 360.0)));
    gesture(&mut s, &[(PointerKind::Down, 262.0, 150.0), (PointerKind::Drag, 150.0, 280.0), (PointerKind::Up, 150.0, 280.0)]);
    assert!(near(pie(&s), (90.0, 270.0)), "{:?}", pie(&s));
    // The Start widget sits 12 pt above the top of the outline, at 90°.
    let n = steps(&s);
    gesture(
        &mut s,
        &[(PointerKind::Down, 150.0, 88.0), (PointerKind::Up, 150.0, 88.0), (PointerKind::Down, 150.0, 88.0), (PointerKind::Up, 150.0, 88.0)],
    );
    assert_eq!(steps(&s), n, "two clicks record no undo step");
    gesture(&mut s, &[(PointerKind::DoubleClick, 150.0, 88.0)]);
    assert_eq!(pie(&s), (0.0, 360.0));
    assert_eq!(steps(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(near(pie(&s), (90.0, 270.0)));
}

/// #812: a polygon's Polygon Properties: its angle, radius and side length, each one undo step;
/// Make Sides Equal after an uneven scale; bad values are errors.
#[test]
fn a_polygon_takes_its_angle_radius_side_length_and_equal_sides() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = NodeId(s.execute("shape.polygon", &json!({"cx": 200, "cy": 200, "radius": 50, "sides": 6})).unwrap()["id"].as_u64().unwrap());
    let live = |s: &Session| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Path { live: Some(l), path, .. } if matches!(**l, LiveShape::Polygon { .. }) => ((**l).clone(), path.bounds().unwrap()),
        k => panic!("{k:?}"),
    };
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
    run(&mut s, json!({"polygonAngle": 90}));
    let (l, b) = live(&s);
    assert!(close(l.polygon_angle().unwrap(), 90.0), "{l:?}");
    // Its first vertex, straight up before, points left now: the hexagon is 100 wide, 86.6 tall.
    assert!(close(b.width(), 100.0) && close(b.height(), 86.602_540_378) && close(b.center().x, 200.0), "{b:?}");
    run(&mut s, json!({"polygonRadius": 80}));
    assert!(close(live(&s).0.polygon_radius().unwrap(), 80.0));
    // A hexagon's side is as long as its radius; with 4 sides the radius is side / √2.
    run(&mut s, json!({"sideLength": 30}));
    assert!(close(live(&s).0.polygon_radius().unwrap(), 30.0));
    run(&mut s, json!({"sides": 4, "sideLength": 30}));
    assert!(close(live(&s).0.polygon_radius().unwrap(), 30.0 / 2f64.sqrt()));
    s.execute("edit.undo", &json!({})).unwrap();
    let LiveShape::Polygon { sides, .. } = live(&s).0 else { panic!("polygon") };
    assert_eq!(sides, 6, "one undo step");
    // Scaled unevenly its sides differ; Make Sides Equal makes them equal again, in place.
    s.execute("object.scale", &json!({"sx": 200, "sy": 100})).unwrap();
    let (l, b) = live(&s);
    assert!(!l.polygon_sides_equal() && l.polygon_angle().is_some());
    run(&mut s, json!({"makeSidesEqual": true}));
    let (l, after) = live(&s);
    assert!(l.polygon_sides_equal() && close(after.center().x, b.center().x) && close(after.center().y, b.center().y), "{b:?} → {after:?}");
    for bad in [json!({"polygonRadius": 0}), json!({"sideLength": -3}), json!({"polygonRadius": "big"}), json!({"polygonAngle": "left"})] {
        assert!(s.execute("object.setLiveShape", &bad).is_err(), "{bad}");
    }
}

/// Rectangle Angle and Ellipse Angle: `rectangleAngle` and `ellipseAngle` turn each selected live
/// rectangle or ellipse about its own center, keeping its size, corners and pie, as one undo step.
/// The angle it already has records no step, each key leaves the other kind as it is, and a value
/// that is not a number is an error.
#[test]
fn a_rectangle_and_an_ellipse_take_their_angle() {
    let (mut s, rect) = session();
    run(&mut s, json!({"radius": 8}));
    let ellipse = NodeId(s.execute("shape.ellipse", &json!({"x": 200, "y": 200, "width": 120, "height": 80})).unwrap()["id"].as_u64().unwrap());
    run(&mut s, json!({"pieStart": 30, "pieEnd": 120}));
    let live = |s: &Session, id: NodeId| {
        let n = s.doc().unwrap().doc.node(id).unwrap();
        (n.live_shape().unwrap().clone(), n.geometric_bounds().unwrap())
    };
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let angle = |s: &Session, id: NodeId| live(s, id).0.shape_angle().unwrap();
    // The ellipse's center: the middle of its untransformed box, wherever its pie leaves the path.
    let ellipse_center = |s: &Session| match live(s, ellipse).0 {
        LiveShape::Ellipse { w, h, xf, .. } => xf * craft_geom::Point::new(w / 2.0, h / 2.0),
        l => panic!("{l:?}"),
    };
    let center = ellipse_center(&s);

    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    let n = steps(&s);
    run(&mut s, json!({"rectangleAngle": 90}));
    let (l, b) = live(&s, rect);
    assert!(close(angle(&s, rect), 90.0), "{l:?}");
    // 100 × 60 at (10, 10) turned about (60, 40): 60 wide, 100 tall, same center.
    assert!(close(b.width(), 60.0) && close(b.height(), 100.0) && close(b.center().x, 60.0) && close(b.center().y, 40.0), "{b:?}");
    let LiveShape::Rectangle { w, h, radii, .. } = &l else { panic!("{l:?}") };
    assert!(close(*w, 100.0) && close(*h, 60.0) && *radii == [8.0; 4], "{w} {h} {radii:?}");
    assert_eq!(steps(&s), n + 1, "one undo step");
    for same in [json!({"rectangleAngle": 90}), json!({"rectangleAngle": 450}), json!({"rectangleAngle": -270}), json!({"ellipseAngle": 10})] {
        run(&mut s, same.clone());
        assert_eq!(steps(&s), n + 1, "{same} records no undo step");
    }
    // A turn the field gives back rounded is the angle the shape has: typing it again records no step.
    run(&mut s, json!({"rectangleAngle": 33.3}));
    let now = angle(&s, rect);
    run(&mut s, json!({"rectangleAngle": now}));
    run(&mut s, json!({"rectangleAngle": 33.3}));
    assert_eq!(steps(&s), n + 2);
    for bad in [json!({"rectangleAngle": "left"}), json!({"ellipseAngle": "up"}), json!({"rectangleAngle": true})] {
        assert!(s.execute("object.setLiveShape", &bad).is_err(), "{bad}");
        assert_eq!(steps(&s), n + 2, "{bad} changes nothing");
    }

    // The ellipse turns about its center and keeps its pie.
    s.execute("select.set", &json!({"ids": [ellipse.0]})).unwrap();
    run(&mut s, json!({"ellipseAngle": 90}));
    let (l, b) = live(&s, ellipse);
    assert!(close(angle(&s, ellipse), 90.0), "{l:?}");
    let LiveShape::Ellipse { pie, .. } = &l else { panic!("{l:?}") };
    assert_eq!(*pie, (30.0, 120.0));
    let now = ellipse_center(&s);
    assert!(close(now.x, center.x) && close(now.y, center.y), "{center:?} → {now:?}");
    assert!(b.width() < b.height(), "120 × 80 turned a quarter turn: {b:?}");

    // Both selected: each key turns its own kind only, each about its own center.
    s.execute("select.set", &json!({"ids": [rect.0, ellipse.0]})).unwrap();
    run(&mut s, json!({"rectangleAngle": 45}));
    assert!(close(angle(&s, rect), 45.0) && close(angle(&s, ellipse), 90.0));
    let b = live(&s, rect).1;
    assert!(close(b.center().x, 60.0) && close(b.center().y, 40.0), "{b:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(close(angle(&s, rect), 33.3));

    // A reflected rectangle takes the angle too, about its center.
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
    let before = live(&s, rect).1.center();
    run(&mut s, json!({"rectangleAngle": 20}));
    let after = live(&s, rect).1.center();
    assert!(close(angle(&s, rect), 20.0) && close(before.x, after.x) && close(before.y, after.y), "{before:?} → {after:?}");
}

/// A shape named in `ids` that a turn would take past the coordinate limit (±4,000,000 pt) is an
/// error that changes nothing, whether or not it is selected.
#[test]
fn a_turn_past_the_coordinate_limit_is_an_error() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let mut add = |cmd: &str, p: Value| s.execute(cmd, &p).unwrap()["id"].as_u64().unwrap();
    // Each reaches within 10 pt of the limit and past it when turned.
    let rect = add("shape.rectangle", json!({"x": 3_999_890, "y": 100, "width": 100, "height": 100}));
    let ellipse = add("shape.ellipse", json!({"x": 3_999_950, "y": 100, "width": 40, "height": 100}));
    let polygon = add("shape.polygon", json!({"cx": 3_999_955, "cy": 200, "radius": 50, "sides": 6}));
    for (id, key, angle) in [(rect, "rectangleAngle", 45), (ellipse, "ellipseAngle", 90), (polygon, "polygonAngle", 90)] {
        for selected in [false, true] {
            s.execute("select.set", &json!({"ids": if selected { vec![id] } else { vec![] }})).unwrap();
            let (doc, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
            let e = s.execute("object.setLiveShape", &json!({"ids": [id], key: angle})).unwrap_err();
            assert!(e.to_string().contains("out of range"), "{key}, selected {selected}: {e}");
            assert!(*s.doc().unwrap().doc == *doc && s.doc().unwrap().history.undo.len() == steps, "{key}, selected {selected}: changed");
        }
    }
}

/// A live line's Line Properties: Line Length keeps its first end in place, Line Angle (degrees
/// counterclockwise, any finite value brought into 0 to 360) turns it about its midpoint, the
/// length applies before the angle, every selected line takes them in one undo step, and a value
/// that changes nothing records none.
#[test]
fn a_line_takes_its_length_and_angle() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let line = |s: &mut Session, a: (f64, f64), b: (f64, f64)| {
        NodeId(s.execute("shape.line", &json!({"x1": a.0, "y1": a.1, "x2": b.0, "y2": b.1})).unwrap()["id"].as_u64().unwrap())
    };
    let id = line(&mut s, (100.0, 100.0), (200.0, 100.0));
    let ends = |s: &Session, id: NodeId| match &s.doc().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Path { live: Some(l), path, .. } => {
            let LiveShape::Line { a, b } = **l else { panic!("{l:?}") };
            assert_eq!(*path, l.to_path(), "the path follows the line");
            (a.x, a.y, b.x, b.y)
        }
        k => panic!("{k:?}"),
    };
    let near = |got: (f64, f64, f64, f64), want: (f64, f64, f64, f64)| {
        assert!([got.0 - want.0, got.1 - want.1, got.2 - want.2, got.3 - want.3].iter().all(|d| d.abs() < 1e-9), "{got:?} ≠ {want:?}")
    };
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    run(&mut s, json!({"lineLength": 50}));
    near(ends(&s, id), (100.0, 100.0, 150.0, 100.0));
    // 90° points up the page.
    run(&mut s, json!({"lineAngle": 90}));
    near(ends(&s, id), (125.0, 125.0, 125.0, 75.0));
    let n = steps(&s);
    for same in [json!({"lineAngle": 450}), json!({"lineAngle": -270}), json!({"lineLength": 50}), json!({"lineLength": 50, "lineAngle": 90})] {
        run(&mut s, same.clone());
        assert_eq!(steps(&s), n, "{same} records no undo step");
    }
    near(ends(&s, id), (125.0, 125.0, 125.0, 75.0));
    run(&mut s, json!({"lineLength": 20, "lineAngle": 0}));
    near(ends(&s, id), (115.0, 115.0, 135.0, 115.0));
    assert_eq!(steps(&s), n + 1, "both in one step");
    run(&mut s, json!({"lineAngle": 180}));
    near(ends(&s, id), (135.0, 115.0, 115.0, 115.0));
    run(&mut s, json!({"lineAngle": -90}));
    near(ends(&s, id), (125.0, 105.0, 125.0, 125.0));
    let LiveShape::Line { .. } = s.doc().unwrap().doc.node(id).unwrap().live_shape().unwrap() else { panic!("still live") };
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().live_shape().unwrap().line_angle(), Some(270.0));
    // Several lines: each keeps its own first end, in one undo step.
    let other = line(&mut s, (0.0, 0.0), (0.0, 40.0));
    let n = steps(&s);
    run(&mut s, json!({"ids": [id.0, other.0], "lineLength": 10}));
    near(ends(&s, id), (125.0, 105.0, 125.0, 115.0));
    near(ends(&s, other), (0.0, 0.0, 0.0, 10.0));
    assert_eq!(steps(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    near(ends(&s, id), (125.0, 105.0, 125.0, 125.0));
    near(ends(&s, other), (0.0, 0.0, 0.0, 40.0));
    // Bad values, and a line that would reach past the coordinate limit, change neither line.
    let far = line(&mut s, (3_900_000.0, 0.0), (3_900_100.0, 0.0));
    let n = steps(&s);
    for bad in [
        json!({"ids": [id.0], "lineLength": 0}),
        json!({"ids": [id.0], "lineLength": -3}),
        json!({"ids": [id.0], "lineLength": "long"}),
        json!({"ids": [id.0], "lineAngle": "up"}),
        json!({"ids": [id.0], "lineLength": 1e300}),
        json!({"ids": [id.0, far.0], "lineLength": 200_000}),
    ] {
        assert!(s.execute("object.setLiveShape", &bad).is_err(), "{bad}");
        assert_eq!(steps(&s), n, "{bad}");
    }
    near(ends(&s, id), (125.0, 105.0, 125.0, 125.0));
    near(ends(&s, far), (3_900_000.0, 0.0, 3_900_100.0, 0.0));
    // A length past the coordinate limit is fine while both ends stay inside it.
    let wide = line(&mut s, (-3_500_000.0, 0.0), (3_500_000.0, 0.0));
    run(&mut s, json!({"ids": [wide.0], "lineLength": 6_000_000}));
    near(ends(&s, wide), (-3_500_000.0, 0.0, 2_500_000.0, 0.0));
    // A line whose ends meet reads 0°: an angle leaves it as it is, and a length points it right.
    let dot = line(&mut s, (10.0, 10.0), (10.0, 10.0));
    assert_eq!(s.doc().unwrap().doc.node(dot).unwrap().live_shape().unwrap().line_angle(), Some(0.0));
    let n = steps(&s);
    run(&mut s, json!({"lineAngle": 45}));
    assert_eq!(steps(&s), n);
    run(&mut s, json!({"lineLength": 30}));
    near(ends(&s, dot), (10.0, 10.0, 40.0, 10.0));
    // A very short length is applied.
    let speck = line(&mut s, (20.0, 20.0), (20.0, 20.0));
    let n = steps(&s);
    run(&mut s, json!({"ids": [speck.0], "lineLength": 1e-12}));
    assert_eq!(steps(&s), n + 1, "a length of 1e-12 pt is a change");
    assert!(ends(&s, speck).2 > 20.0, "{:?}", ends(&s, speck));
    // A length so short that the rounded ends do not move records no undo step.
    let dust = line(&mut s, (20.0, 20.0), (20.0, 20.0));
    let n = steps(&s);
    run(&mut s, json!({"ids": [dust.0], "lineLength": 1e-20}));
    assert_eq!(steps(&s), n, "a length of 1e-20 pt changes nothing");
    near(ends(&s, dust), (20.0, 20.0, 20.0, 20.0));
    // Other live shapes ignore the line params.
    let rect = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    let n = steps(&s);
    run(&mut s, json!({"ids": [rect.0], "lineLength": 30, "lineAngle": 45}));
    assert_eq!(steps(&s), n);
}

/// Each live shape edit that moves, turns or scales the shape (Rectangle, Ellipse and Polygon
/// Angle, Polygon Radius, Side Length, Make Sides Equal, Line Length and Line Angle) takes a linked
/// opacity mask and a placed gradient along, so they keep their place in the shape's own frame; a
/// new side count or pie leaves them where they are. Scale Strokes & Effects comes from `strokes`,
/// and the bounding box keeps its angle.
#[test]
fn shape_edits_take_a_linked_mask_and_placed_gradient_along() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let add = |s: &mut Session, cmd: &str, p: Value| NodeId(s.execute(cmd, &p).unwrap()["id"].as_u64().unwrap());
    // Each shape gets a placed linear gradient fill and a linked opacity mask off its center.
    let dress = |s: &mut Session, id: NodeId, start: [f64; 2], end: [f64; 2], mask: [f64; 2]| {
        s.execute("paint.setFill", &json!({"ids": [id.0], "gradient": {"kind": "linear"}})).unwrap();
        s.execute("paint.setGradientGeom", &json!({"ids": [id.0], "start": start, "end": end})).unwrap();
        let m = s.execute("shape.rectangle", &json!({"x": mask[0], "y": mask[1], "width": 20, "height": 12})).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.makeOpacityMask", &json!({"ids": [id.0, m]})).unwrap();
    };
    let rect = add(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 100, "height": 60}));
    dress(&mut s, rect, [20.0, 30.0], [90.0, 50.0], [15.0, 40.0]);
    let ellipse = add(&mut s, "shape.ellipse", json!({"x": 200, "y": 200, "width": 120, "height": 80}));
    dress(&mut s, ellipse, [210.0, 240.0], [300.0, 220.0], [270.0, 205.0]);
    let polygon = add(&mut s, "shape.polygon", json!({"cx": 200, "cy": 100, "radius": 50, "sides": 6}));
    dress(&mut s, polygon, [170.0, 90.0], [230.0, 120.0], [205.0, 70.0]);
    let line = add(&mut s, "shape.line", json!({"x1": 100, "y1": 300, "x2": 200, "y2": 300}));
    dress(&mut s, line, [100.0, 300.0], [200.0, 300.0], [120.0, 290.0]);
    // The shape's own frame: its untransformed unit box, a polygon's unit circle, or a line from 0 to 1 along x.
    let frame = |l: &LiveShape| match l {
        LiveShape::Rectangle { w, h, xf, .. } | LiveShape::Ellipse { w, h, xf, .. } => *xf * Affine::scale_non_uniform(*w, *h),
        LiveShape::Polygon { radius, xf, .. } => *xf * Affine::scale(*radius),
        LiveShape::Line { a, b } => {
            let d = *b - *a;
            Affine::new([d.x, d.y, -d.y, d.x, a.x, a.y])
        }
        l => panic!("{l:?}"),
    };
    // The mask art's center and the gradient's start in the shape's frame, the gradient's value at the
    // frame's origin and its two unit points (a linear gradient's isolines, which a shear keeps but
    // its end point does not), and the mask art's center in the document.
    let local = |s: &Session, id: NodeId| {
        let n = s.doc().unwrap().doc.node(id).unwrap();
        let to_doc = frame(n.live_shape().unwrap());
        let to_local = to_doc.inverse();
        let mask = n.extras().mask.as_deref().unwrap().art.geometric_bounds().unwrap().center();
        let vectorcraft_color::Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("a gradient fill") };
        let geom = g.geom.unwrap();
        let along = geom.end - geom.start;
        let t = |x: f64, y: f64| (to_doc * Point::new(x, y) - geom.start).dot(along) / along.hypot2();
        ([to_local * mask, to_local * geom.start, Point::new(t(0.0, 0.0), t(1.0, 0.0)), Point::new(t(0.0, 1.0), 0.0)], mask)
    };
    let edits = [
        (rect, json!({"rectangleAngle": 30})),
        (ellipse, json!({"ellipseAngle": 50})),
        (polygon, json!({"polygonAngle": 20})),
        (polygon, json!({"polygonRadius": 80})),
        (polygon, json!({"sideLength": 30})),
        (polygon, json!({"makeSidesEqual": true})),
        (line, json!({"lineLength": 50})),
        (line, json!({"lineAngle": 90})),
        (line, json!({"lineLength": 140, "lineAngle": 210})),
    ];
    // Every edit is checked, and the ones that leave the mask or gradient behind are listed together.
    let mut left_behind = Vec::new();
    for (id, edit) in edits {
        if edit.get("makeSidesEqual").is_some() {
            // Scaled unevenly and turned first, so Make Sides Equal has a shear and an uneven scale to drop.
            s.execute("object.scale", &json!({"ids": [polygon.0], "sx": 200, "sy": 100})).unwrap();
            s.execute("object.rotate", &json!({"ids": [polygon.0], "angle": 30})).unwrap();
            s.execute("object.scale", &json!({"ids": [polygon.0], "sx": 100, "sy": 150, "basis": "box"})).unwrap();
        }
        let angle = s.doc().unwrap().doc.node(id).unwrap().bbox_angle;
        let (was, _) = local(&s, id);
        let mut p = edit.clone();
        p["ids"] = json!([id.0]);
        run(&mut s, p);
        let now = local(&s, id).0;
        if now.iter().zip(&was).any(|(now, then)| now.distance(*then) >= 1e-9) {
            left_behind.push(format!("{edit}: {now:?} from {was:?}"));
        }
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().bbox_angle, angle, "{edit}: the bounding box keeps its angle");
    }
    assert!(left_behind.is_empty(), "moved off the shape:\n{}", left_behind.join("\n"));
    // A new side count or pie keeps the shape's place, angle and size: the mask stays where it is.
    for (id, edit) in [(polygon, json!({"sides": 8})), (ellipse, json!({"pieStart": 30, "pieEnd": 200}))] {
        let (_, was) = local(&s, id);
        let mut p = edit.clone();
        p["ids"] = json!([id.0]);
        run(&mut s, p);
        assert_eq!(local(&s, id).1, was, "{edit}");
    }
    // With Scale Strokes & Effects off a new radius keeps the stroke's weight; on, the stroke scales with it.
    let weight = |s: &Session| s.doc().unwrap().doc.node(polygon).unwrap().appearance.stroke_width();
    s.execute("stroke.set", &json!({"ids": [polygon.0], "weight": 4})).unwrap();
    run(&mut s, json!({"ids": [polygon.0], "polygonRadius": 160, "strokes": false}));
    assert!((weight(&s) - 4.0).abs() < 1e-9, "{}", weight(&s));
    run(&mut s, json!({"ids": [polygon.0], "polygonRadius": 320, "strokes": true}));
    assert!((weight(&s) - 8.0).abs() < 1e-9, "the stroke scaled with the shape: {}", weight(&s));
    for bad in [json!({"ids": [polygon.0], "polygonRadius": 50, "strokes": "yes"}), json!({"ids": [polygon.0], "polygonRadius": 50, "patterns": 1})] {
        assert!(s.execute("object.setLiveShape", &bad).is_err(), "{bad}");
    }
    // An object named twice moves once, and a rounded rectangle in its mask keeps its corner radius
    // with Scale Corners on, as the shape's own corners do.
    let star = add(&mut s, "shape.polygon", json!({"cx": 300, "cy": 300, "radius": 40, "sides": 5}));
    s.execute("paint.setFill", &json!({"ids": [star.0], "gradient": {"kind": "linear"}})).unwrap();
    s.execute("paint.setGradientGeom", &json!({"ids": [star.0], "start": [280, 300], "end": [320, 310]})).unwrap();
    let m = add(&mut s, "shape.rectangle", json!({"x": 290, "y": 280, "width": 30, "height": 20, "radius": 5}));
    s.execute("transparency.makeOpacityMask", &json!({"ids": [star.0, m.0]})).unwrap();
    s.prefs.scale_corners = true;
    let (was, _) = local(&s, star);
    run(&mut s, json!({"ids": [star.0, star.0], "polygonRadius": 80}));
    let (now, _) = local(&s, star);
    // test-lint: allow all-unguarded `local` gives the corners as a `[Point; 4]`, never empty
    assert!(now.iter().zip(&was).all(|(now, then)| now.distance(*then) < 1e-9), "moved once: {now:?} from {was:?}");
    let n = s.doc().unwrap().doc.node(star).unwrap();
    let art = &n.extras().mask.as_deref().unwrap().art;
    let rect = match &art.kind {
        NodeKind::Group { children, .. } => &children[0],
        _ => art,
    };
    let Some(LiveShape::Rectangle { radii, xf, w, .. }) = rect.live_shape() else { panic!("a live rectangle in the mask") };
    assert!((w * xf.as_coeffs()[0] - 60.0).abs() < 1e-9, "the mask doubled with the shape: {w}, {xf:?}");
    assert!((radii[0] * xf.as_coeffs()[0] - 5.0).abs() < 1e-9, "the corner keeps its radius: {radii:?}, {xf:?}");
}

/// A pixel-aligned line that a new angle carries off the pixel grid snaps back to it, and with
/// `patterns` on its pattern moves with the snap as well as with the turn; with `patterns` off the
/// pattern stays where it was.
#[test]
fn a_pixel_aligned_line_takes_its_pattern_through_the_snap() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let line = |s: &mut Session, aligned: bool| {
        let id = NodeId(s.execute("shape.line", &json!({"x1": 0, "y1": 0.5, "x2": 100, "y2": 0.5})).unwrap()["id"].as_u64().unwrap());
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
        n.appearance.set_stroke(vectorcraft_color::Paint::Pattern { pattern: "P".into(), xf: Affine::default() });
        n.extras_mut().pixel_aligned = aligned;
        id
    };
    let node = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().clone();
    let pattern = |s: &Session, id: NodeId| match node(s, id).appearance.stroke_paint() {
        vectorcraft_color::Paint::Pattern { xf, .. } => xf,
        p => panic!("a pattern stroke: {p:?}"),
    };
    let origin = |s: &Session, id: NodeId| node(s, id).geometric_bounds().unwrap().origin();
    for patterns in [true, false] {
        let (aligned, free) = (line(&mut s, true), line(&mut s, false));
        run(&mut s, json!({"ids": [aligned.0, free.0], "lineAngle": 90, "patterns": patterns}));
        let snapped = origin(&s, aligned) - origin(&s, free);
        assert!(snapped.hypot() > 1e-6, "the aligned line snapped to the grid: {snapped:?}");
        if patterns {
            let want = Affine::translate(snapped) * pattern(&s, free);
            let got = pattern(&s, aligned);
            let off = got.as_coeffs().iter().zip(want.as_coeffs()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            assert!(off < 1e-9, "the pattern moved with the snap: {got:?}, want {want:?}");
        } else {
            assert_eq!(pattern(&s, aligned), Affine::default(), "the pattern stays where it was");
        }
    }
}

#[test]
fn relative_corner_rounding_keeps_fraction_on_resize() {
    let (mut s, id) = session();
    run(&mut s, json!({"relativeRadii": true}));
    let n = s.doc().unwrap().doc.node(id).unwrap();
    let c = LiveCorners::of(n).unwrap();
    let max = c.corner(0).unwrap().max_radius();
    let want = 0.25;
    run(&mut s, json!({"radius": want * max}));
    let n = s.doc().unwrap().doc.node(id).unwrap();
    let LiveShape::Rectangle { radii, radii_relative, .. } = n.live_shape().unwrap() else { panic!() };
    assert!(radii_relative);
    assert!((radii[0] - want).abs() < 0.02, "stored fraction: {}", radii[0]);
    let drawn = LiveCorners::of(n).unwrap().drawn_radius(0);
    s.execute("object.scale", &json!({"sx": 200, "sy": 200, "corners": true})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap();
    let LiveShape::Rectangle { radii, radii_relative, .. } = n.live_shape().unwrap() else { panic!() };
    assert!(radii_relative);
    assert!((radii[0] - want).abs() < 0.02, "fraction unchanged after scale: {}", radii[0]);
    let c = LiveCorners::of(n).unwrap();
    assert!((c.drawn_radius(0) / drawn - 2.0).abs() < 0.05, "drawn radius doubled with the shape");
}

/// `relativeRadii` on a plain path or an ellipse, which have no Live Corners record, leaves them
/// as they are and adds no undo step.
#[test]
fn relative_rounding_without_live_corners_adds_no_undo_step() {
    let (mut s, id) = session();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.expandShape", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().live_shape().is_none(), "a plain path");
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let n = steps(&s);
    run(&mut s, json!({"ids": [id.0], "relativeRadii": false}));
    run(&mut s, json!({"ids": [id.0], "relativeRadii": true}));
    assert_eq!(steps(&s), n, "a plain path: no change");
    assert!(s.doc().unwrap().doc.node(id).unwrap().live_shape().is_none(), "still a plain path");
    let e = s.execute("shape.ellipse", &json!({"x": 200, "y": 200, "width": 50, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let n = steps(&s);
    run(&mut s, json!({"ids": [e], "relativeRadii": true}));
    assert_eq!(steps(&s), n, "an ellipse: no change");
}

/// With Relative rounding, a radius is compared as the fraction it would store: a radius past the
/// corner's maximum, typed again, and the maximum the field then shows add no undo step, while a
/// smaller one adds one.
#[test]
fn a_relative_radius_that_stores_the_same_fraction_adds_no_undo_step() {
    let (mut s, id) = session();
    run(&mut s, json!({"relativeRadii": true}));
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let max = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().corner(0).unwrap().max_radius();
    let n = steps(&s);
    run(&mut s, json!({"corners": [0], "radius": max + 20.0}));
    assert_eq!(steps(&s), n + 1, "past the maximum: one undo step");
    let c = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    assert!((c.radius(0) - 1.0).abs() < 1e-9, "stored as the whole maximum: {}", c.radius(0));
    run(&mut s, json!({"corners": [0], "radius": max + 20.0}));
    assert_eq!(steps(&s), n + 1, "the same radius again: no undo step");
    run(&mut s, json!({"corners": [0], "radius": max}));
    assert_eq!(steps(&s), n + 1, "the maximum, as shown: no undo step");
    run(&mut s, json!({"corners": [0], "radius": max / 2.0}));
    assert_eq!(steps(&s), n + 2, "a smaller radius: one undo step");
    // On a large shape a small radius is a fraction below 1e-9, and still a change.
    let big = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 3_000_000, "height": 3_000_000})).unwrap()["id"].as_u64().unwrap();
    run(&mut s, json!({"ids": [big], "relativeRadii": true}));
    let n = steps(&s);
    run(&mut s, json!({"ids": [big], "corners": [0], "radius": 0.001}));
    assert_eq!(steps(&s), n + 1, "a small radius on a large shape: one undo step");
}

/// #2898: while a corner widget is pressed or dragged, Up and Down step the corners' kind (round,
/// inverted round, chamfer, in turn) along with the radius, as one undo step with the drag.
#[test]
fn arrows_while_dragging_a_corner_widget_change_the_corner_kind() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let (mut s, id) = session();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let st = s.doc().unwrap();
    let w = vectorcraft_tools::corners::CornerWidgets::showing(&st.doc, &st.selection, v.zoom, false, true, 180.0).expect("corner widgets show");
    let at = w.visible().next().expect("a widget");
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let ptr = |s: &mut Session, kind: PointerKind, x: f64, y: f64| {
        s.pointer(&PointerEvent::new(kind, x, y).with_mods(Mods::default()), v).unwrap();
    };
    let n = steps(&s);
    // Press, Up twice (round → inverted round → chamfer), drag inward, release.
    ptr(&mut s, PointerKind::Down, at.x, at.y);
    s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
    s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
    ptr(&mut s, PointerKind::Drag, at.x + 8.0, at.y + 8.0);
    ptr(&mut s, PointerKind::Up, at.x + 8.0, at.y + 8.0);
    let (radii, kinds, _) = corners(&s, id);
    assert_eq!(kinds, [CornerKind::Chamfer; 4], "every shown corner takes the kind");
    // test-lint: allow all-unguarded `corners` gives an array of four radii
    assert!(radii.iter().all(|r| *r > 0.0), "and the radius: {radii:?}");
    assert_eq!(steps(&s), n + 1, "one undo step");
    // A press and Down without a drag: the previous kind, the radius kept, one more step. A
    // pointer move within the drag threshold after the press leaves the radii alone too.
    let st = s.doc().unwrap();
    let w = vectorcraft_tools::corners::CornerWidgets::showing(&st.doc, &st.selection, v.zoom, false, true, 180.0).unwrap();
    let at = w.visible().next().unwrap();
    ptr(&mut s, PointerKind::Down, at.x, at.y);
    s.tool_key(ToolKey::Down, Mods::default(), v).unwrap();
    ptr(&mut s, PointerKind::Drag, at.x + 1.0, at.y + 1.0);
    ptr(&mut s, PointerKind::Up, at.x + 1.0, at.y + 1.0);
    let (after, kinds, _) = corners(&s, id);
    assert_eq!(kinds, [CornerKind::InvertedRound; 4]);
    assert_eq!(after, radii);
    assert_eq!(steps(&s), n + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(corners(&s, id).1, [CornerKind::Chamfer; 4]);
}

/// An arrow press without a drag changes only the corners' kind: corners with different radii
/// keep each their own (#2898 review).
#[test]
fn an_arrow_press_without_a_drag_keeps_mixed_radii() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let (mut s, id) = session();
    run(&mut s, json!({"id": id.0, "corners": [0], "radius": 5}));
    run(&mut s, json!({"id": id.0, "corners": [2], "radius": 15}));
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("selection", v).unwrap();
    let before = corners(&s, id).0;
    let st = s.doc().unwrap();
    let w = vectorcraft_tools::corners::CornerWidgets::showing(&st.doc, &st.selection, v.zoom, false, true, 180.0).unwrap();
    let at = w.visible().next().unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(Mods::default()), v).unwrap();
    s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(Mods::default()), v).unwrap();
    let (radii, kinds, _) = corners(&s, id);
    assert_eq!(radii, before, "each corner keeps its radius");
    // test-lint: allow all-unguarded `corners` gives an array of four kinds
    assert!(kinds.iter().all(|k| *k == CornerKind::InvertedRound), "{kinds:?}");
}

/// A double-click on a corner widget with the Rectangle tool asks the frontend for the Transform
/// panel, and leaves the document, its undo history, the selection and the tool as they were.
#[test]
fn a_double_click_on_a_corner_widget_with_a_shape_tool_asks_for_the_transform_panel() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let (mut s, id) = session();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("rectangle", v).unwrap();
    let st = s.doc().unwrap();
    let w = vectorcraft_tools::corners::CornerWidgets::showing(&st.doc, &st.selection, v.zoom, false, true, 180.0).expect("corner widgets show");
    let at = w.visible().next().expect("a widget");
    let (doc, selection, steps) = (st.doc.clone(), st.selection.clone(), st.history.undo.len());
    let mut asked = vec![];
    for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
        asked.extend(s.pointer(&PointerEvent::new(kind, at.x, at.y).with_mods(Mods::default()), v).unwrap());
    }
    assert_eq!(asked, vec![UiRequest::Panel("transform".into())]);
    let st = s.doc().unwrap();
    assert!(*st.doc == *doc, "the document is unchanged");
    assert_eq!(st.selection, selection);
    assert_eq!(st.history.undo.len(), steps, "no undo step");
    assert!(st.interaction.is_none());
    assert_eq!(s.tool_id(), "rectangle");
}

/// A double-click on a corner widget of a selected live rectangle with the Selection tool asks
/// the frontend for the Transform panel, and leaves the document, its undo history, the
/// selection and the tool as they were; with Direct Selection it still opens Corners.
#[test]
fn a_double_click_on_a_corner_widget_with_the_selection_tool_asks_for_the_transform_panel() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let (mut s, id) = session();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let v = ViewInfo::default();
    let st = s.doc().unwrap();
    let w = vectorcraft_tools::corners::CornerWidgets::showing(&st.doc, &st.selection, v.zoom, false, true, 180.0).expect("corner widgets show");
    let at = w.visible().next().expect("a widget");
    let (doc, selection, steps) = (st.doc.clone(), st.selection.clone(), st.history.undo.len());
    let double_click = |s: &mut Session, tool: &str| {
        s.select_tool(tool, v).unwrap();
        let mut asked = vec![];
        for kind in [PointerKind::Down, PointerKind::Up, PointerKind::Down, PointerKind::Up, PointerKind::DoubleClick] {
            asked.extend(s.pointer(&PointerEvent::new(kind, at.x, at.y).with_mods(Mods::default()), v).unwrap());
        }
        asked
    };
    assert_eq!(double_click(&mut s, "selection"), vec![UiRequest::Panel("transform".into())]);
    let st = s.doc().unwrap();
    assert!(*st.doc == *doc, "the document is unchanged");
    assert_eq!(st.selection, selection);
    assert_eq!(st.history.undo.len(), steps, "no undo step");
    assert!(st.interaction.is_none());
    assert_eq!(s.tool_id(), "selection");
    // Direct Selection opens Corners for the corner it picked with the first click.
    let asked = double_click(&mut s, "directSelection");
    assert!(matches!(asked.as_slice(), [UiRequest::Dialog(k, _)] if k == vectorcraft_tools::corners::DIALOG), "{asked:?}");
}

/// Live radii of every corner of path `id`, or `None` when it has no Live Corners left.
fn live_radii(s: &Session, id: NodeId) -> Option<Vec<f64>> {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    let lc = LiveCorners::of(n)?;
    let all = lc.all();
    Some(all.iter().map(|k| lc.drawn_radius(*k)).collect())
}

/// #10545: moving an anchor of a rounded rectangle moves its corner and keeps every corner live
/// at its radius, in one undo step.
#[test]
fn moving_an_anchor_keeps_the_corners_live() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 10}));
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": 0, "x": 0, "y": 25})).unwrap();
    assert_eq!(live_radii(&s, id), Some(vec![10.0; 4]));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let n = s.doc().unwrap().doc.node(id).unwrap();
    assert_eq!(n.path_data().unwrap().anchor_count(), 8);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(corners(&s, id), ([10.0; 4], [CornerKind::Round; 4], 8));
}

/// #10545: dragging direct-selected anchors of a rounded rectangle keeps its corners live, and
/// the corner they belong to moves by the drag.
#[test]
fn dragging_selected_anchors_keeps_the_corners_live() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 10}));
    let before = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    // The two ends of the top-left corner's arc.
    let arc: Vec<[usize; 2]> = {
        let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
        lc.anchors_of(&BTreeSet::from([0])).into_iter().map(|(si, ai)| [si, ai]).collect()
    };
    assert_eq!(arc.len(), 2);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": arc, "mode": "set"})).unwrap();
    s.execute("path.moveAnchors", &json!({"dx": -20, "dy": 0})).unwrap();
    assert_eq!(live_radii(&s, id), Some(vec![10.0; 4]));
    let after = s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    assert!(after.x0 < before.x0 - 10.0 && (after.x1 - before.x1).abs() < 1e-6, "{before:?} -> {after:?}");
}

/// Make path `id` draw `path` with the live shape `live`, as a file can hold them.
fn put_shape(s: &mut Session, id: NodeId, path: craft_geom::PathData, live: LiveShape) {
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Path { path: drawn, live: slot, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("not a path") };
    *drawn = path;
    *slot = Some(Box::new(live));
}

/// A sheared 100 × 60 rectangle with a 10 pt radius at twice its size, so 20 pt in the document, or
/// a quarter of each corner's largest radius, and a corner of each kind. Its level sides are on half
/// points, where the pixel grid puts a 1 pt stroke.
fn sheared_rectangle(radii_relative: bool) -> LiveShape {
    let radius = if radii_relative { 0.25 } else { 10.0 };
    let xf = Affine::new([2.0, 0.0, 1.0, 2.0, 10.0, 10.5]);
    LiveShape::Rectangle { w: 100.0, h: 60.0, radii: [radius; 4], kinds: SHEARED_KINDS, radii_relative, xf }
}

/// The corner kinds of [`sheared_rectangle`].
const SHEARED_KINDS: [CornerKind; 4] = [CornerKind::Round, CornerKind::InvertedRound, CornerKind::Chamfer, CornerKind::Round];

/// The path an earlier version saved for an absolute `live` rectangle: its corners cut before its
/// transform, so a shear skews them.
fn skewed_path(live: &LiveShape) -> craft_geom::PathData {
    let LiveShape::Rectangle { w, h, radii, kinds, radii_relative: false, xf } = live else { panic!("{live:?}") };
    craft_geom::shapes::rectangle_with_corners(craft_geom::Rect::new(0.0, 0.0, *w, *h), *radii, *kinds).transformed(*xf)
}

/// Moving an anchor of a sheared rectangle moves its uncut corner and keeps every corner live at
/// its radius, as on a path with the same outline, in one undo step. One saved with skewed
/// corners is cut again with circular ones.
#[test]
fn moving_an_anchor_of_a_sheared_rectangle_keeps_the_corners_live() {
    for (relative, skewed) in [(false, false), (false, true), (true, false)] {
        for command in ["path.moveAnchor", "path.moveAnchors"] {
            let case = format!("{command}, relative: {relative}, skewed: {skewed}");
            let (mut s, id) = session();
            let live = sheared_rectangle(relative);
            let drawn = if skewed { skewed_path(&live) } else { live.to_path() };
            assert_eq!(drawn != live.to_path(), skewed, "{case}");
            put_shape(&mut s, id, drawn.clone(), live.clone());
            let delta = craft_geom::Vec2::new(-20.0, 5.0);
            let target = drawn.subpaths[0].anchors[0].p + delta;
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
            let params = if command == "path.moveAnchor" {
                json!({"id": id.0, "anchor": 0, "x": target.x, "y": target.y})
            } else {
                json!({"dx": delta.x, "dy": delta.y, "interpolate": false})
            };
            let undo = s.doc().unwrap().history.undo.len();
            s.execute(command, &params).unwrap();
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{case}");
            let mut base = live.sheared_rectangle_outline().unwrap().0;
            let corner = base.anchor_mut(0, 0).unwrap();
            *corner = corner.transform(Affine::translate(delta));
            let radii = vec![if relative { 0.25 } else { 20.0 }; 4];
            let want = LiveShape::Path { base, radii, kinds: SHEARED_KINDS.to_vec(), radii_relative: relative };
            assert_eq!(node_path(&s, id), (want.to_path(), Some(want)), "{case}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(node_path(&s, id), (drawn, Some(live)), "{case}");
        }
    }
}

/// Adding an anchor on a side of a sheared rectangle, or removing a corner, keeps the other
/// corners live at the radius they draw and their kind, also on one with relative radii or saved
/// with skewed corners.
#[test]
fn adding_and_removing_anchors_of_a_sheared_rectangle_keeps_the_corners_live() {
    // Each corner's kind and drawn radius, in outline order.
    let drawn_corners = |s: &Session, id: NodeId| -> Vec<(CornerKind, f64)> {
        let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
        lc.corners.iter().map(|c| (lc.kind(c.index), lc.drawn_radius(c.index))).collect()
    };
    let same =
        |a: &[(CornerKind, f64)], b: &[(CornerKind, f64)]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 1e-9);
    for (relative, skewed) in [(false, false), (false, true), (true, false)] {
        let case = format!("relative: {relative}, skewed: {skewed}");
        let (mut s, id) = session();
        let live = sheared_rectangle(relative);
        let drawn = if skewed { skewed_path(&live) } else { live.to_path() };
        put_shape(&mut s, id, drawn.clone(), live);
        let mut want_corners = drawn_corners(&s, id);
        let seg = segment_between(&s, id, 0, 1);
        let want = drawn.subpaths[0].segment(seg).eval(0.5);
        let r = s.execute("path.insertAnchor", &json!({"id": id.0, "segment": seg, "t": 0.5})).unwrap();
        assert!(r.get("warning").is_none(), "{case}, {r}");
        let ai = usize::try_from(r["anchor"].as_u64().unwrap()).unwrap();
        let (path, _) = node_path(&s, id);
        assert!(path.subpaths[0].anchors[ai].p.distance(want) < 1e-6, "{case}");
        let got = drawn_corners(&s, id);
        assert!(same(&got, &want_corners), "{case}, {got:?} vs {want_corners:?}");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node_path(&s, id).0, drawn);
        let (_, ai) = corner_anchors(&s, id, &[1]).into_iter().next().unwrap();
        s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": ai})).unwrap();
        want_corners.remove(1);
        let got = drawn_corners(&s, id);
        assert!(same(&got, &want_corners), "{case}, {got:?} vs {want_corners:?}");
    }
}

/// A nudge of a pixel-aligned sheared rectangle saved with skewed corners that the pixel-grid snap
/// takes back records no undo step and leaves its saved path as it is.
#[test]
fn a_nudge_the_pixel_grid_takes_back_keeps_a_saved_sheared_rectangle() {
    let (mut s, id) = session();
    s.execute("object.setPixelAligned", &json!({"ids": [id.0]})).unwrap();
    let live = sheared_rectangle(false);
    put_shape(&mut s, id, skewed_path(&live), live);
    let top: Vec<[usize; 2]> = corner_anchors(&s, id, &[0, 1]).into_iter().map(|(si, ai)| [si, ai]).collect();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": top, "mode": "set"})).unwrap();
    let (doc, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    s.execute("path.moveAnchors", &json!({"dx": 0, "dy": 0.2})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert_eq!(s.doc().unwrap().doc, doc);
}

/// Moving an anchor of a rectangle saved with an uneven scale, or flattened by a shear, edits the
/// drawn path and makes it a plain path.
#[test]
fn moving_an_anchor_of_a_distorted_rectangle_edits_the_drawn_path() {
    for xf in [Affine::scale_non_uniform(2.0, 1.0), Affine::new([1.0, 0.0, 0.5, 0.0, 10.0, 10.0])] {
        for command in ["path.moveAnchor", "path.moveAnchors"] {
            let (mut s, id) = session();
            let live = LiveShape::Rectangle { w: 50.0, h: 60.0, radii: [10.0; 4], kinds: Default::default(), radii_relative: false, xf };
            let mut expected = skewed_path(&live);
            put_shape(&mut s, id, expected.clone(), live);
            let delta = craft_geom::Vec2::new(-20.0, 5.0);
            let a = expected.anchor_mut(0, 0).unwrap();
            *a = a.transform(Affine::translate(delta));
            let target = a.p;
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
            let params = if command == "path.moveAnchor" {
                json!({"id": id.0, "anchor": 0, "x": target.x, "y": target.y})
            } else {
                json!({"dx": delta.x, "dy": delta.y, "interpolate": false})
            };
            s.execute(command, &params).unwrap();
            let n = s.doc().unwrap().doc.node(id).unwrap();
            assert!(n.live_shape().is_none(), "{command}: {xf:?}");
            assert_eq!(n.path_data().unwrap(), &expected, "{command}: {xf:?}");
        }
    }
}

#[test]
fn a_recut_remaps_the_whole_anchor_selection() {
    for command in ["path.moveAnchor", "path.moveAnchors"] {
        let (mut s, id) = session();
        run(&mut s, json!({"radius": 10}));
        let (selected, moved, target, sources) = {
            let n = s.doc().unwrap().doc.node(id).unwrap();
            let lc = LiveCorners::of(n).unwrap();
            let selected: BTreeSet<_> = [0, 2].into_iter().map(|k| *lc.anchors_of(&BTreeSet::from([k])).first().unwrap()).collect();
            let moved = *lc.anchors_of(&BTreeSet::from([0])).first().unwrap();
            let target = n.path_data().unwrap().subpaths[moved.0].anchors[moved.1].p + craft_geom::Vec2::new(50.0, 30.0);
            (selected, moved, target, lc.sources().to_vec())
        };
        s.doc_mut().unwrap().selection.anchors.insert(id, selected);
        s.doc_mut().unwrap().selection.segments.insert(id, BTreeSet::from([(0, 0)]));
        let before = s.doc().unwrap().selection.clone();
        let params = if command == "path.moveAnchor" {
            json!({"id": id.0, "subpath": moved.0, "anchor": moved.1, "x": target.x, "y": target.y})
        } else {
            json!({"dx": 50, "dy": 30, "interpolate": false})
        };
        s.execute(command, &params).unwrap();
        let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
        assert_ne!(lc.sources(), sources, "{command}: the corner becomes straight");
        assert_eq!(selected_anchors(&s, id), Some(lc.anchors_of(&BTreeSet::from([0, 2]))), "{command}");
        assert!(!s.doc().unwrap().selection.segments.contains_key(&id), "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection, before, "{command}");
    }
}

#[test]
fn a_recut_clears_segments_even_when_selected_anchor_indices_stay_the_same() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 10}));
    let (selected, moved, target, sources) = {
        let n = s.doc().unwrap().doc.node(id).unwrap();
        let lc = LiveCorners::of(n).unwrap();
        let selected = lc.anchors_of(&BTreeSet::from([1]));
        let moved = *lc.anchors_of(&BTreeSet::from([2])).first().unwrap();
        let target = n.path_data().unwrap().subpaths[moved.0].anchors[moved.1].p + craft_geom::Vec2::new(-50.0, -30.0);
        (selected, moved, target, lc.sources().to_vec())
    };
    s.doc_mut().unwrap().selection.anchors.insert(id, selected.clone());
    s.doc_mut().unwrap().selection.segments.insert(id, BTreeSet::from([(0, 1)]));
    s.execute("path.moveAnchor", &json!({"id": id.0, "anchor": moved.1, "x": target.x, "y": target.y})).unwrap();
    let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    assert_ne!(lc.sources(), sources);
    assert_eq!(lc.anchors_of(&BTreeSet::from([1])), selected);
    assert_eq!(selected_anchors(&s, id), Some(selected));
    assert!(!s.doc().unwrap().selection.segments.contains_key(&id));
}

#[test]
fn an_unchanged_corner_layout_keeps_the_selection() {
    for command in ["path.moveAnchor", "path.moveAnchors"] {
        let (mut s, id) = session();
        run(&mut s, json!({"radius": 10}));
        s.doc_mut().unwrap().selection.anchors.insert(id, anchors(&[0, 1, 2]));
        s.doc_mut().unwrap().selection.segments.insert(id, BTreeSet::from([(0, 1)]));
        let before = s.doc().unwrap().selection.clone();
        let n = s.doc().unwrap().doc.node(id).unwrap();
        let sources = LiveCorners::of(n).unwrap().sources().to_vec();
        let target = n.path_data().unwrap().subpaths[0].anchors[4].p + craft_geom::Vec2::new(-20.0, 0.0);
        let params = if command == "path.moveAnchor" {
            json!({"id": id.0, "anchor": 4, "x": target.x, "y": target.y})
        } else {
            json!({"dx": -20, "dy": 0, "interpolate": false})
        };
        s.execute(command, &params).unwrap();
        assert_eq!(LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().sources(), sources);
        assert_eq!(s.doc().unwrap().selection, before, "{command}");
    }
}

#[test]
fn a_recut_keeps_the_key_anchor_on_its_corner() {
    for command in ["path.moveAnchor", "path.moveAnchors"] {
        let (mut s, id) = session();
        run(&mut s, json!({"radius": 10}));
        let (selected, moved, key, target, sources) = {
            let n = s.doc().unwrap().doc.node(id).unwrap();
            let lc = LiveCorners::of(n).unwrap();
            // The top right corner moves to the middle of the rectangle.
            let moved = *lc.anchors_of(&BTreeSet::from([1])).first().unwrap();
            let key = *lc.anchors_of(&BTreeSet::from([3])).first().unwrap();
            let target = n.path_data().unwrap().subpaths[moved.0].anchors[moved.1].p + craft_geom::Vec2::new(-50.0, 30.0);
            (BTreeSet::from([moved, key]), moved, key, target, lc.sources().to_vec())
        };
        let sel = &mut s.doc_mut().unwrap().selection;
        sel.anchors.insert(id, selected);
        sel.key_anchor = Some((id, key));
        let params = if command == "path.moveAnchor" {
            json!({"id": id.0, "subpath": moved.0, "anchor": moved.1, "x": target.x, "y": target.y})
        } else {
            json!({"dx": -50, "dy": 30, "interpolate": false})
        };
        s.execute(command, &params).unwrap();
        let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
        assert_ne!(lc.sources(), sources, "{command}: the corner becomes straight");
        let now = s.doc().unwrap().selection.key_anchor;
        assert_eq!(now, lc.anchors_of(&BTreeSet::from([3])).first().map(|r| (id, *r)), "{command}");
        assert_ne!(now, Some((id, key)), "{command}: the key anchor's index changed with the recut");
    }
}

/// A nudge of a pixel-aligned rounded rectangle's edge that the pixel-grid snap takes back
/// changes nothing and records no undo step.
#[test]
fn a_nudge_the_pixel_grid_takes_back_records_no_undo_step() {
    let (mut s, id) = session();
    s.execute("object.setPixelAligned", &json!({"ids": [id.0]})).unwrap();
    run(&mut s, json!({"radius": 10}));
    let left: Vec<[usize; 2]> = {
        let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
        lc.anchors_of(&BTreeSet::from([0, 3])).into_iter().map(|(si, ai)| [si, ai]).collect()
    };
    assert_eq!(left.len(), 4);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": left, "mode": "set"})).unwrap();
    // A first move by a whole point makes the rectangle a live path; the snap keeps that move.
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("path.moveAnchors", &json!({"dx": 1, "dy": 0})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let doc = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("path.moveAnchors", &json!({"dx": 0.2, "dy": 0})).unwrap();
    assert_eq!(s.doc().unwrap().doc, doc);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// The same nudge on a rounded rectangle that no anchor edit has touched yet records no undo
/// step and leaves it a live rectangle.
#[test]
fn a_nudge_the_pixel_grid_takes_back_keeps_a_live_rectangle() {
    for x in [10, 50, 137] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        let id = NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setPixelAligned", &json!({"ids": [id.0]})).unwrap();
        run(&mut s, json!({"radius": 10}));
        let left: Vec<[usize; 2]> = {
            let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
            lc.anchors_of(&BTreeSet::from([0, 3])).into_iter().map(|(si, ai)| [si, ai]).collect()
        };
        s.execute("select.anchors", &json!({"id": id.0, "anchors": left, "mode": "set"})).unwrap();
        let doc = s.doc().unwrap().doc.clone();
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("path.moveAnchors", &json!({"dx": 0.2, "dy": 0})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "x = {x}");
        assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().live_shape(), Some(LiveShape::Rectangle { .. })), "x = {x}");
        assert_eq!(s.doc().unwrap().doc, doc, "x = {x}");
    }
}

/// The same nudge with a second pixel-aligned rectangle selected whole, which the snap also takes
/// back, records no undo step and leaves the rounded rectangle a live rectangle.
#[test]
fn a_nudge_the_pixel_grid_takes_back_with_an_object_selected_whole_records_no_undo_step() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.setPixelAligned", &json!({"ids": [id.0]})).unwrap();
    run(&mut s, json!({"radius": 10}));
    let whole = NodeId(s.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.setPixelAligned", &json!({"ids": [whole.0]})).unwrap();
    let left: Vec<[usize; 2]> = {
        let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
        lc.anchors_of(&BTreeSet::from([0, 3])).into_iter().map(|(si, ai)| [si, ai]).collect()
    };
    s.execute("select.anchors", &json!({"id": id.0, "anchors": left, "mode": "set"})).unwrap();
    s.execute("select.add", &json!({"ids": [whole.0]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.whole(), vec![whole]);
    let doc = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("path.moveAnchors", &json!({"dx": 0.2, "dy": 0})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().live_shape(), Some(LiveShape::Rectangle { .. })));
    assert_eq!(s.doc().unwrap().doc, doc);
}

/// The segment of path `id` as drawn that runs from a cut of corner `a` of its uncut outline to
/// a cut of corner `b` (the same corner twice: that corner's curve).
fn segment_between(s: &Session, id: NodeId, a: usize, b: usize) -> usize {
    let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let from = &lc.sources()[0];
    (0..from.len()).find(|&i| from[i] == a && from[(i + 1) % from.len()] == b).unwrap_or_else(|| panic!("no segment {a} -> {b} in {from:?}"))
}

/// The anchors of path `id` as drawn that come from `corners` of its uncut outline.
fn corner_anchors(s: &Session, id: NodeId, corners: &[usize]) -> BTreeSet<AnchorRef> {
    let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    lc.anchors_of(&corners.iter().copied().collect())
}

/// Adding an anchor point on a side of a rounded rectangle puts it on that side and keeps every
/// corner live at its radius, in one undo step, with the direct-selected anchors still on their
/// corner. Delete Anchor Point on it leaves the rectangle's outline with its corners still live.
#[test]
fn adding_and_deleting_an_anchor_on_a_side_keeps_the_corners_live() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 10}));
    let before = node_path(&s, id).0;
    let picked: Vec<[usize; 2]> = corner_anchors(&s, id, &[2]).into_iter().map(|(si, ai)| [si, ai]).collect();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": picked, "mode": "set"})).unwrap();
    let seg = segment_between(&s, id, 0, 1);
    let want = before.subpaths[0].segment(seg).eval(0.3);
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("path.insertAnchor", &json!({"id": id.0, "segment": seg, "t": 0.3})).unwrap();
    assert!(r.get("warning").is_none(), "{r}");
    let ai = usize::try_from(r["anchor"].as_u64().unwrap()).unwrap();
    let (path, live) = node_path(&s, id);
    assert!(matches!(live, Some(LiveShape::Path { .. })), "{live:?}");
    assert_eq!(live_radii(&s, id), Some(vec![10.0; 4]));
    assert_eq!(path.anchor_count(), 9);
    assert!(path.subpaths[0].anchors[ai].p.distance(want) < 1e-9, "{:?} vs {want:?}", path.subpaths[0].anchors[ai].p);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    // The new anchor is the outline's anchor 1, so the corner that was 2 is 3 now.
    assert_eq!(selected_anchors(&s, id), Some(corner_anchors(&s, id, &[3])));

    let r = s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": ai})).unwrap();
    assert_eq!(r["removedObject"], false);
    assert_eq!(live_radii(&s, id), Some(vec![10.0; 4]));
    let after = node_path(&s, id).0;
    assert_eq!(after.anchor_count(), 8);
    for (_, _, a) in before.anchors() {
        assert!(after.anchors().any(|(_, _, b)| b.p.distance(a.p) < 1e-9), "{:?} is still drawn", a.p);
    }
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(corners(&s, id), ([10.0; 4], [CornerKind::Round; 4], 8));
}

/// Selected segments of a rounded rectangle stay selected when an anchor point is added on a
/// side: a selected side that is split gives both its halves and the new anchor, and the other
/// selected segments stay on the same sides and curves.
#[test]
fn adding_an_anchor_keeps_the_selected_segments_on_their_sides() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 10}));
    let (top, curve, bottom) = (segment_between(&s, id, 0, 1), segment_between(&s, id, 2, 2), segment_between(&s, id, 2, 3));
    s.execute("select.segments", &json!({"id": id.0, "segments": [[0, top], [0, curve], [0, bottom]], "mode": "set"})).unwrap();
    let r = s.execute("path.insertAnchor", &json!({"id": id.0, "segment": top, "t": 0.5})).unwrap();
    let ai = usize::try_from(r["anchor"].as_u64().unwrap()).unwrap();
    // The new anchor is the outline's anchor 1, so corners 1, 2 and 3 are 2, 3 and 4 now.
    let want: BTreeSet<_> =
        [segment_between(&s, id, 0, 1), segment_between(&s, id, 1, 2), segment_between(&s, id, 3, 3), segment_between(&s, id, 3, 4)]
            .map(|g| (0, g))
            .into();
    let st = s.doc().unwrap();
    assert_eq!(st.selection.segments.get(&id), Some(&want));
    assert!(st.selection.anchors.get(&id).is_some_and(|a| a.contains(&(0, ai))), "{:?}", st.selection.anchors);
}

/// The anchors selected as the ends of selected segments stay just those ends when an anchor
/// point is added on another side: the far anchors of the corners at a selected side's ends are
/// not selected, so an arrow-key nudge does not move them.
#[test]
fn adding_an_anchor_selects_only_the_ends_of_the_selected_segments() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 10}));
    let (top, curve, bottom) = (segment_between(&s, id, 0, 1), segment_between(&s, id, 2, 2), segment_between(&s, id, 2, 3));
    s.execute("select.segments", &json!({"id": id.0, "segments": [[0, top], [0, curve]], "mode": "set"})).unwrap();
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": bottom, "t": 0.5})).unwrap();
    let n = node_path(&s, id).0.subpaths[0].anchors.len();
    // The new anchor is the outline's anchor 3, after the corners at the selected segments' ends.
    let (top, curve) = (segment_between(&s, id, 0, 1), segment_between(&s, id, 2, 2));
    let want: BTreeSet<AnchorRef> = [top, (top + 1) % n, curve, (curve + 1) % n].map(|a| (0, a)).into();
    let st = s.doc().unwrap();
    assert_eq!(st.selection.anchors.get(&id), Some(&want));
    assert_eq!(st.selection.segments.get(&id), Some(&[(0, top), (0, curve)].into()));
}

/// An anchor point added on a corner's curve turns the corners into plain anchor points, as
/// before, and the status bar says so.
#[test]
fn adding_an_anchor_on_a_corners_curve_expands_the_corners_and_warns() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 10}));
    let seg = segment_between(&s, id, 1, 1);
    let r = s.execute("path.insertAnchor", &json!({"id": id.0, "segment": seg, "t": 0.5})).unwrap();
    assert!(r["warning"].as_str().is_some_and(|w| w.contains("Live Corners")), "{r}");
    let (path, live) = node_path(&s, id);
    assert_eq!((path.anchor_count(), live), (9, None));
}

/// Delete Anchor Point on either anchor of a cut corner removes that corner from the outline, and
/// the other corners stay live at their radii.
#[test]
fn deleting_an_anchor_of_a_cut_corner_removes_the_corner_and_keeps_the_rest_live() {
    for end in 0..2 {
        let (mut s, id) = session();
        run(&mut s, json!({"radius": 10}));
        let (_, ai) = corner_anchors(&s, id, &[1]).into_iter().nth(end).unwrap();
        let undo = s.doc().unwrap().history.undo.len();
        s.execute("path.removeAnchor", &json!({"id": id.0, "anchor": ai})).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
        assert_eq!(lc.base.anchor_count(), 3, "end {end}");
        assert!(lc.corners.iter().all(|c| c.at.distance(Point::new(110.0, 10.0)) > 1.0), "the top-right corner went");
        assert_eq!(live_radii(&s, id), Some(vec![10.0; 3]), "end {end}");
        assert_eq!(node_path(&s, id).0.anchor_count(), 6);
    }
}

/// Remove Anchor Points on a cut corner of a rounded rectangle keeps the other corners live and
/// selects an anchor of the next corner along, so the next Remove Anchor Points goes on there.
#[test]
fn remove_anchor_points_on_a_cut_corner_selects_the_next_corner() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 10}));
    let picked: Vec<[usize; 2]> = corner_anchors(&s, id, &[1]).into_iter().map(|(si, ai)| [si, ai]).collect();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": picked, "mode": "set"})).unwrap();
    s.execute("path.removeAnchors", &json!({})).unwrap();
    assert_eq!(live_radii(&s, id), Some(vec![10.0; 3]));
    let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    // The bottom-right corner, which followed the removed one, is the outline's anchor 1 now.
    assert!(lc.base.subpaths[0].anchors[1].p.distance(Point::new(110.0, 70.0)) < 1e-9);
    assert_eq!(selected_anchors(&s, id), lc.drawn_anchor((0, 1)).map(|a| BTreeSet::from([a])));
}

/// Remove Anchor Points with one anchor of every cut corner selected removes every corner, so the
/// path goes, as a plain path with all its anchors removed does.
#[test]
fn removing_an_anchor_of_every_corner_removes_the_path() {
    let (mut s, id) = session();
    run(&mut s, json!({"radius": 10}));
    let lc = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap();
    let picked: Vec<[usize; 2]> = (0..4).filter_map(|k| lc.drawn_anchor((0, k))).map(|(si, ai)| [si, ai]).collect();
    assert_eq!(picked.len(), 4);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": picked, "mode": "set"})).unwrap();
    assert_eq!(s.execute("path.removeAnchors", &json!({})).unwrap()["removedObjects"], 1);
    assert!(s.doc().unwrap().doc.node(id).is_none());
}

/// A relative radius keeps the length it is drawn at when an added anchor shortens the side its
/// corner's largest radius depends on.
#[test]
fn an_added_anchor_keeps_a_relative_radius_at_its_length() {
    let (mut s, id) = session();
    run(&mut s, json!({"relativeRadii": true}));
    let max = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().corner(0).unwrap().max_radius();
    run(&mut s, json!({"radius": 0.25 * max}));
    let drawn = LiveCorners::of(s.doc().unwrap().doc.node(id).unwrap()).unwrap().drawn_radius(0);
    let seg = segment_between(&s, id, 0, 1);
    s.execute("path.insertAnchor", &json!({"id": id.0, "segment": seg, "t": 0.5})).unwrap();
    let n = s.doc().unwrap().doc.node(id).unwrap();
    assert!(matches!(n.live_shape(), Some(LiveShape::Path { radii_relative: true, .. })), "{:?}", n.live_shape());
    let lc = LiveCorners::of(n).unwrap();
    assert!((lc.drawn_radius(0) - drawn).abs() < 1e-9, "{} vs {drawn}", lc.drawn_radius(0));
}

/// #12608: a rounded rectangle saved sheared (its arcs cut before the shear) is cut again on its
/// outline in the document when its radius is set to the one it already has, so the edit is a
/// change with an undo step, not skipped as one that changes nothing.
#[test]
fn setting_the_same_radius_on_a_saved_sheared_rectangle_cuts_circular_corners() {
    let (mut s, id) = session();
    let shear = Affine::translate((10.0, 10.0)) * Affine::new([1.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
    let saved = LiveShape::Rectangle { w: 100.0, h: 60.0, radii: [10.0; 4], kinds: Default::default(), radii_relative: false, xf: shear };
    let circular = saved.to_path();
    let old_path =
        craft_geom::shapes::rectangle_with_corners(craft_geom::Rect::new(0.0, 0.0, 100.0, 60.0), [10.0; 4], Default::default()).transformed(shear);
    assert_ne!(old_path, circular);
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, live: Some(live), .. } = &mut d.node_mut(id).unwrap().kind else { panic!("not live") };
        **live = saved;
        *path = old_path;
    }
    let steps = |s: &Session| s.doc().unwrap().history.undo.len();
    let undo = steps(&s);
    run(&mut s, json!({"ids": [id.0], "radius": 10}));
    assert_eq!(steps(&s), undo + 1, "the corners are cut again");
    let (path, live) = node_path(&s, id);
    assert!(matches!(&live, Some(LiveShape::Rectangle { radii, xf, .. }) if *radii == [10.0; 4] && *xf == shear), "{live:?}");
    assert_eq!(path, circular);
    run(&mut s, json!({"ids": [id.0], "radius": 10}));
    assert_eq!(steps(&s), undo + 1, "the corrected corners need no further edit");
    // A sheared rectangle with no radius stays as it is when its radius is set to 0.
    let plain = LiveShape::Rectangle { w: 100.0, h: 60.0, radii: [0.0; 4], kinds: Default::default(), radii_relative: false, xf: shear };
    {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let NodeKind::Path { path, live: Some(live), .. } = &mut d.node_mut(id).unwrap().kind else { panic!("not live") };
        **live = plain.clone();
        *path = live.to_path();
    }
    let undo = steps(&s);
    run(&mut s, json!({"ids": [id.0], "radius": 0}));
    assert_eq!((steps(&s), node_path(&s, id).1), (undo, Some(plain)));
}
