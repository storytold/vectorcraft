//! #1636: the key anchor. When multiple anchors are selected with Direct Selection,
//! clicking an already-selected anchor point without modifiers designates it as the key anchor;
//! Align moves the other points to it and Distribute with a spacing places them from it.
//! The key anchor stays in place before the path's pixel snapping.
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
fn distribute_uses_a_key_anchor_only_when_aligning_to_key() {
    for cmd in ["object.distribute", "object.distributeSpacing"] {
        for to in [None, Some("key"), Some("selection"), Some("artboard"), Some("invalid")] {
            let mut s = session();
            let id = path(&mut s, "M0 0 L10 10 L40 40");
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
            s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
            let before = pts(&s, id);
            let history = super::history(&s);
            let mut params = json!({"horizontal": "left", "axis": "horizontal", "spacing": 5});
            if let Some(to) = to {
                params["to"] = json!(to);
            }
            let result = s.execute(cmd, &params);
            if to == Some("invalid") {
                assert!(result.is_err(), "{cmd}: invalid target");
                assert_eq!(pts(&s, id), before, "{cmd}: failure leaves geometry unchanged");
                assert_eq!(super::history(&s), history, "{cmd}: failure leaves history unchanged");
                continue;
            }
            result.unwrap();
            let expected = match to {
                None | Some("key") => [5.0, 10.0, 15.0],
                _ if cmd == "object.distribute" => [0.0, 20.0, 40.0],
                _ => [0.0, 5.0, 10.0],
            };
            assert_eq!(pts(&s, id), expected.into_iter().zip([0.0, 10.0, 40.0]).collect::<Vec<_>>(), "{cmd} {to:?}");
        }
    }
}

/// A session with a rectangle from (250, 100) to (350, 160) selected whole as the key object, and
/// points of the path M50 20 L80 40 L120 200 L400 220 selected beside it: (session, key, path).
fn key_object_and_points(points: &serde_json::Value) -> (Session, NodeId, NodeId) {
    let mut s = session();
    let b = path(&mut s, "M50 20 L80 40 L120 200 L400 220");
    let key = path(&mut s, "M250 100 L350 100 L350 160 L250 160 Z");
    s.execute("select.anchors", &json!({"id": b.0, "anchors": points, "mode": "set"})).unwrap();
    s.execute("select.add", &json!({"ids": [key.0]})).unwrap();
    s.execute("select.key", &json!({"id": key.0})).unwrap();
    (s, key, b)
}

const KEY_RECT: [(f64, f64); 4] = [(250.0, 100.0), (350.0, 100.0), (350.0, 160.0), (250.0, 160.0)];

#[test]
fn align_moves_the_points_to_the_key_object_which_keeps_its_shape() {
    for (params, expected) in [
        (json!({"horizontal": "left"}), (250.0, 20.0)),
        (json!({"horizontal": "center", "to": "key"}), (300.0, 20.0)),
        (json!({"horizontal": "right", "to": "auto"}), (350.0, 20.0)),
        (json!({"vertical": "top"}), (50.0, 100.0)),
        (json!({"vertical": "center"}), (50.0, 130.0)),
        (json!({"vertical": "bottom"}), (50.0, 160.0)),
    ] {
        let mut params = params;
        params["bounds"] = json!("geometric");
        let (mut s, key, b) = key_object_and_points(&json!([[0, 0]]));
        s.execute("object.align", &params).unwrap();
        assert_eq!(pts(&s, key), KEY_RECT, "{params}: the key object stays");
        assert_eq!(pts(&s, b), [expected, (80.0, 40.0), (120.0, 200.0), (400.0, 220.0)], "{params}: one point moves");
        let steps = super::history(&s);
        s.execute("object.align", &params).unwrap();
        assert_eq!(super::history(&s), steps, "{params}: nothing moved, so no undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(pts(&s, b)[0], (50.0, 20.0), "{params}: one undo");
    }
}

#[test]
fn align_keeps_a_key_group_and_a_key_path_with_selected_points_in_place() {
    // The key is a group: the points go to its bounds.
    let mut s = session();
    let b = path(&mut s, "M50 20 L80 40");
    let (c, d) = (path(&mut s, "M250 100 L300 160"), path(&mut s, "M300 100 L350 160"));
    s.execute("select.set", &json!({"ids": [c.0, d.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    s.execute("select.add", &json!({"ids": [group]})).unwrap();
    s.execute("select.key", &json!({"id": group})).unwrap();
    s.execute("object.align", &json!({"horizontal": "right", "bounds": "geometric"})).unwrap();
    assert_eq!((pts(&s, c), pts(&s, d)), (vec![(250.0, 100.0), (300.0, 160.0)], vec![(300.0, 100.0), (350.0, 160.0)]));
    assert_eq!(pts(&s, b), [(350.0, 20.0), (80.0, 40.0)]);
    // A selected group that contains the key stays too, with the points selected inside it.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.anchorsMany", &json!({"items": [{"id": b.0, "anchors": [[0, 0]]}, {"id": c.0, "anchors": [[0, 0]]}]})).unwrap();
    s.execute("select.add", &json!({"ids": [d.0]})).unwrap();
    s.execute("select.key", &json!({"id": d.0})).unwrap();
    s.execute("select.add", &json!({"ids": [group]})).unwrap();
    assert_eq!(s.doc().unwrap().selection.key, Some(d));
    s.execute("object.align", &json!({"horizontal": "left", "bounds": "geometric"})).unwrap();
    assert_eq!((pts(&s, c), pts(&s, d)), (vec![(250.0, 100.0), (300.0, 160.0)], vec![(300.0, 100.0), (350.0, 160.0)]));
    assert_eq!(pts(&s, b), [(300.0, 20.0), (80.0, 40.0)], "Align uses the key path's own left edge, not the group's");
    // Spacing uses the selected group's bounds, including the sibling path, rather than the key path alone.
    s.execute("edit.undo", &json!({})).unwrap();
    for cmd in ["object.distribute", "object.distributeSpacing"] {
        let before = (pts(&s, c), pts(&s, d));
        s.execute(cmd, &json!({"horizontal": "left", "axis": "horizontal", "spacing": 10, "bounds": "geometric"})).unwrap();
        assert_eq!((pts(&s, c), pts(&s, d)), before, "{cmd}: the selected group stays");
        assert!((pts(&s, b)[0].0 - (before.0[0].0 - 10.0)).abs() < 1e-9, "{cmd}: spacing starts at the group's left edge");
        s.execute("edit.undo", &json!({})).unwrap();
    }
    // The key path's own selected points stay too.
    let (mut s, key, b) = key_object_and_points(&json!([[0, 1], [0, 2]]));
    s.execute("select.anchorsMany", &json!({"items": [{"id": b.0, "anchors": [[0, 1], [0, 2]]}, {"id": key.0, "anchors": [[0, 1]]}]})).unwrap();
    s.execute("select.key", &json!({"id": key.0})).unwrap();
    s.execute("object.align", &json!({"horizontal": "left", "bounds": "geometric"})).unwrap();
    assert_eq!(pts(&s, key), KEY_RECT);
    assert_eq!(pts(&s, b), [(50.0, 20.0), (250.0, 40.0), (250.0, 200.0), (400.0, 220.0)]);
}

#[test]
fn distribute_places_the_points_around_the_key_object_which_keeps_its_shape() {
    let run = |cmd: &str, p: serde_json::Value| {
        let (mut s, key, b) = key_object_and_points(&json!([[0, 0], [0, 1], [0, 2], [0, 3]]));
        s.execute(cmd, &p).unwrap();
        assert_eq!(pts(&s, key), KEY_RECT, "{cmd} {p}: the key object stays");
        pts(&s, b)
    };
    let xs = |v: Vec<(f64, f64)>| v.iter().map(|q| q.0).collect::<Vec<_>>();
    let ys = |v: Vec<(f64, f64)>| v.iter().map(|q| q.1).collect::<Vec<_>>();
    // With positive spacing, outward from the key object's line, or from its box with Distribute Spacing.
    let geo = |mut p: serde_json::Value| {
        p["bounds"] = json!("geometric");
        p
    };
    assert_eq!(xs(run("object.distribute", geo(json!({"horizontal": "right", "spacing": 10})))), [320.0, 330.0, 340.0, 360.0]);
    assert_eq!(xs(run("object.distributeSpacing", geo(json!({"axis": "horizontal", "spacing": 10})))), [220.0, 230.0, 240.0, 360.0]);
    assert_eq!(ys(run("object.distributeSpacing", geo(json!({"axis": "vertical", "spacing": 10, "to": "key"})))), [80.0, 90.0, 170.0, 180.0]);
    // Without one, the points are spaced among themselves.
    for (cmd, p) in [("object.distribute", json!({"horizontal": "left"})), ("object.distributeSpacing", json!({"to": "key"}))] {
        let thirds: Vec<f64> = xs(run(cmd, p)).iter().map(|x| (x * 3.0).round()).collect();
        assert_eq!(thirds, [150.0, 500.0, 850.0, 1200.0], "{cmd}: 50 to 400 in equal steps");
    }
}

#[test]
fn explicit_distribution_targets_keep_key_objects_only_with_spacing() {
    for cmd in ["object.distribute", "object.distributeSpacing"] {
        for to in ["selection", "artboard", "invalid"] {
            for spacing in [None, Some(10)] {
                let (mut s, key, b) = key_object_and_points(&json!([[0, 0], [0, 1], [0, 2]]));
                let before = pts(&s, b);
                let history = super::history(&s);
                let mut params = json!({"horizontal": "left", "axis": "horizontal", "to": to, "bounds": "geometric"});
                if let Some(spacing) = spacing {
                    params["spacing"] = json!(spacing);
                }
                let result = s.execute(cmd, &params);
                if to == "invalid" {
                    assert!(result.is_err(), "{cmd}: invalid target");
                    assert_eq!(pts(&s, key), KEY_RECT, "{cmd}: failure keeps the key");
                    assert_eq!(pts(&s, b), before, "{cmd}: failure keeps the other points");
                    assert_eq!(super::history(&s), history, "{cmd}: failure keeps history");
                    continue;
                }
                result.unwrap();
                if spacing.is_some() {
                    assert_eq!(pts(&s, key), KEY_RECT, "{cmd} {to}: spacing keeps the key");
                } else {
                    assert_ne!(pts(&s, key), KEY_RECT, "{cmd} {to}: all selected points participate");
                }
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(pts(&s, key), KEY_RECT, "{cmd}: undo restores the key");
                assert_eq!(pts(&s, b), before, "{cmd}: undo restores the other points");
            }
        }
    }
}

#[test]
fn negative_spacing_crosses_the_key_reference_and_reverses_point_order() {
    for cmd in ["object.distribute", "object.distributeSpacing"] {
        let (mut s, key, b) = key_object_and_points(&json!([[0, 0], [0, 1], [0, 2]]));
        let before = pts(&s, b);
        let reference = if cmd == "object.distribute" { KEY_RECT[1].0 } else { KEY_RECT[0].0 };
        s.execute(cmd, &json!({"horizontal": "right", "axis": "horizontal", "spacing": -10, "bounds": "geometric"})).unwrap();
        let after = pts(&s, b);
        assert_eq!(pts(&s, key), KEY_RECT, "{cmd}: the key stays");
        assert!(after[..3].iter().all(|p| p.0 > reference), "{cmd}: points cross the reference");
        assert!(after[..3].windows(2).all(|p| p[0].0 > p[1].0), "{cmd}: order reverses");
        assert!(((after[0].0 - after[1].0) - (after[1].0 - after[2].0)).abs() < 1e-9, "{cmd}: equal steps");
        assert_eq!(after[3], before[3], "{cmd}: the unselected point stays");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(pts(&s, b), before, "{cmd}: one undo restores the points");
    }
}

#[test]
fn aligning_or_distributing_a_diagonal_can_snap_its_key_anchor() {
    for (cmd, params) in [
        ("object.align", json!({"vertical": "top"})),
        ("object.distribute", json!({"vertical": "top", "spacing": 0})),
        ("object.distributeSpacing", json!({"axis": "vertical", "spacing": 0})),
    ] {
        for pixel_aligned in [false, true] {
            let mut s = session();
            let id = path(&mut s, "M10.4 10.4 L40.4 30.4");
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            s.execute("stroke.set", &json!({"weight": 2})).unwrap();
            s.execute("object.setPixelAligned", &json!({"on": pixel_aligned})).unwrap();
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
            s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
            let before = pts(&s, id);
            s.execute(cmd, &params).unwrap();
            let after = pts(&s, id);
            assert!((after[0].1 - after[1].1).abs() < 1e-9, "the segment becomes horizontal");
            if pixel_aligned {
                assert_ne!(after[0].1, before[0].1, "the key anchor snaps with its segment");
                assert!((after[0].1 - after[0].1.round()).abs() < 1e-9, "the even stroke snaps to whole points");
            } else {
                assert_eq!(after[0], before[0], "without pixel alignment the key anchor stays");
            }
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(pts(&s, id), before, "one undo restores the diagonal");
        }
    }
}

#[test]
fn distributing_from_an_empty_key_group_requires_bounds_only_with_spacing() {
    for (cmd, params) in [("object.distribute", json!({"horizontal": "left", "to": "key"})), ("object.distributeSpacing", json!({"to": "key"}))] {
        let mut s = session();
        let id = path(&mut s, "M50 20 L80 40 L150 60");
        let key = NodeId(s.execute("object.newGroup", &json!({})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1], [0, 2]], "mode": "set"})).unwrap();
        s.execute("select.add", &json!({"ids": [key.0]})).unwrap();
        s.execute("select.key", &json!({"id": key.0})).unwrap();

        let before = pts(&s, id);
        let history = super::history(&s);
        let mut spaced = params.clone();
        spaced["spacing"] = json!(10);
        assert!(matches!(s.execute(cmd, &spaced), Err(EngineError::NoNode(id)) if id == key), "{cmd}");
        assert_eq!(pts(&s, id), before, "{cmd}");
        assert_eq!(super::history(&s), history, "{cmd}");

        s.execute(cmd, &params).unwrap();
        assert_eq!(pts(&s, id), [(50.0, 20.0), (100.0, 40.0), (150.0, 60.0)], "{cmd}");
    }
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
