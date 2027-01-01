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

/// `p` for `cmd`, `object.distribute` or `object.distributeSpacing`, along x. Distribute goes by the `edge` of the objects.
fn along_x(cmd: &str, edge: &str, mut p: serde_json::Value) -> serde_json::Value {
    let (key, value) = if cmd == "object.distribute" { ("horizontal", edge) } else { ("axis", "horizontal") };
    p[key] = json!(value);
    p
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
            let mut params = along_x(cmd, "left", json!({"spacing": 5}));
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
        s.execute(cmd, &along_x(cmd, "left", json!({"spacing": 10, "bounds": "geometric"}))).unwrap();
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
                let mut params = along_x(cmd, "left", json!({"to": to, "bounds": "geometric"}));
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
        s.execute(cmd, &along_x(cmd, "right", json!({"spacing": -10, "bounds": "geometric"}))).unwrap();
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
    exact_key_at(s).map(|(x, y)| (x.round(), y.round()))
}

fn exact_key_at(s: &Session) -> Option<(f64, f64)> {
    let st = s.doc().unwrap();
    st.selection.key_anchor_point(&st.doc).map(|p| (p.x, p.y))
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
fn simplify_moves_the_key_from_a_removed_coincident_anchor_to_the_survivor() {
    let mut s = session();
    let id = keyed(&mut s, "M0 0 L10 0 L20 0 L10 0 L10 20", json!([[0, 1], [0, 3]]), [0, 1]);
    s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": true, "wholePaths": true})).unwrap();
    assert_eq!(pts(&s, id), [(0.0, 0.0), (20.0, 0.0), (10.0, 0.0), (10.0, 20.0)]);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 2))), Some((10.0, 0.0))));
}

#[test]
fn simplify_curve_fitting_keeps_the_key_on_the_surviving_corner_after_a_collapsed_span() {
    for anchor in [2, 1] {
        let mut s = session();
        let id = keyed(&mut s, "M0 0 L0 10 L1e-13 10 L1e-13 20", json!([[0, 1], [0, 2]]), [0, anchor]);
        s.execute("object.path.simplify", &json!({"wholePaths": true})).unwrap();
        assert_eq!(pts(&s, id), [(0.0, 0.0), (1e-13, 10.0), (1e-13, 20.0)]);
        let expected = if anchor == 2 { Some((id, (0, 1))) } else { None };
        assert_eq!(key_anchor(&s), expected);
        let st = s.doc().unwrap();
        let at = st.selection.key_anchor_point(&st.doc).map(|p| (p.x, p.y));
        assert_eq!(at, expected.map(|_| (1e-13, 10.0)));
    }
}

#[test]
fn simplify_curve_fitting_keeps_the_key_on_the_surviving_corner_after_two_collapsed_spans() {
    for anchor in [3, 2, 1] {
        let mut s = session();
        let d = "M0 0 L0 10 L1e-13 10 C1e-13 10.0000000000011 1e-13 10.0000000000011 1e-13 10 L1e-13 20";
        let id = keyed(&mut s, d, json!([[0, 1], [0, 2], [0, 3]]), [0, anchor]);
        s.execute("object.path.simplify", &json!({"wholePaths": true})).unwrap();
        assert_eq!(pts(&s, id), [(0.0, 0.0), (1e-13, 10.0), (1e-13, 20.0)]);
        let expected = if anchor == 2 || anchor == 3 { Some((id, (0, 1))) } else { None };
        assert_eq!(key_anchor(&s), expected);
        let st = s.doc().unwrap();
        let at = st.selection.key_anchor_point(&st.doc).map(|p| (p.x, p.y));
        assert_eq!(at, expected.map(|_| (1e-13, 10.0)));
    }
}

#[test]
fn simplify_keeps_either_coincident_key_at_a_collapsed_closed_seam() {
    for anchor in [0, 1] {
        let mut s = session();
        let id = keyed(&mut s, "M0 0 L0 0 L100 0 L100 100 L0 100 Z", json!([[0, 0], [0, 1]]), [0, anchor]);
        s.execute("object.path.simplify", &json!({"wholePaths": true})).unwrap();
        assert_eq!(pts(&s, id), [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 0))), Some((0.0, 0.0))));
    }
}

#[test]
fn simplify_selected_run_keeps_the_key_on_the_surviving_corner_after_a_collapsed_span() {
    for anchor in [2, 3] {
        let mut s = session();
        let id = keyed(&mut s, "M-10 0 L0 0 L0 10 L1e-13 10 L1e-13 20 L10 20", json!([[0, 1], [0, 2], [0, 3], [0, 4]]), [0, anchor]);
        s.execute("object.path.simplify", &json!({})).unwrap();
        assert_eq!(pts(&s, id), [(-10.0, 0.0), (0.0, 0.0), (1e-13, 10.0), (1e-13, 20.0), (10.0, 20.0)]);
        let expected = if anchor == 3 { Some((id, (0, 2))) } else { None };
        assert_eq!(key_anchor(&s), expected);
        let st = s.doc().unwrap();
        let at = st.selection.key_anchor_point(&st.doc).map(|p| (p.x, p.y));
        assert_eq!(at, expected.map(|_| (1e-13, 10.0)));
    }
}

#[test]
fn simplify_curve_fitting_keeps_either_coincident_start_key() {
    for anchor in [0, 1] {
        let mut s = session();
        let id = keyed(&mut s, "M0 0 L0 0 L0 50 L0 100", json!([[0, 0], [0, 1]]), [0, anchor]);
        s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": false, "wholePaths": true})).unwrap();
        assert_eq!(pts(&s, id), [(0.0, 0.0), (0.0, 100.0)]);
        let expected = Some((id, (0, 0)));
        assert_eq!(key_anchor(&s), expected);
    }
}

#[test]
fn simplify_curve_fitting_keeps_either_coincident_end_key() {
    for (d, last) in [("M0 0 L50 0 L100 0 L100 0", (100.0, 0.0)), ("M0 0 L0 50 L0 100 L0 100", (0.0, 100.0))] {
        for anchor in [2, 3] {
            let mut s = session();
            let id = keyed(&mut s, d, json!([[0, 2], [0, 3]]), [0, anchor]);
            s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": false, "wholePaths": true})).unwrap();
            assert_eq!(pts(&s, id), [(0.0, 0.0), last]);
            let expected = (Some((id, (0, 1))), Some(last));
            assert_eq!((key_anchor(&s), key_at(&s)), expected);
        }
    }
}

#[test]
fn simplify_selected_run_keeps_either_coincident_end_key() {
    for anchor in [3, 4] {
        let mut s = session();
        let id = keyed(&mut s, "M-50 -50 L0 0 L0 50 L0 100 L0 100", json!([[0, 1], [0, 2], [0, 3], [0, 4]]), [0, anchor]);
        s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": false})).unwrap();
        assert_eq!(pts(&s, id), [(-50.0, -50.0), (0.0, 0.0), (0.0, 100.0)]);
        let expected = (Some((id, (0, 2))), Some((0.0, 100.0)));
        assert_eq!((key_anchor(&s), key_at(&s)), expected);
    }
}

#[test]
fn simplify_selected_run_before_an_unselected_segment_keeps_either_coincident_end_key() {
    for anchor in [2, 3] {
        let mut s = session();
        let id = keyed(&mut s, "M0 0 L0 50 L0 100 L0 100 L50 100", json!([[0, 0], [0, 1], [0, 2], [0, 3]]), [0, anchor]);
        s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": false})).unwrap();
        assert_eq!(pts(&s, id), [(0.0, 0.0), (0.0, 100.0), (50.0, 100.0)]);
        let expected = (Some((id, (0, 1))), Some((0.0, 100.0)));
        assert_eq!((key_anchor(&s), key_at(&s)), expected);
    }
}

#[test]
fn simplify_keeps_the_key_on_the_surviving_coincident_corner() {
    let mut s = session();
    let id = keyed(&mut s, "M0 0 L10 0 L20 0 L10 0 L10 20", json!([[0, 1], [0, 3]]), [0, 3]);
    s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": true, "wholePaths": true})).unwrap();
    assert_eq!(pts(&s, id), [(0.0, 0.0), (20.0, 0.0), (10.0, 0.0), (10.0, 20.0)]);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 2))), Some((10.0, 0.0))));
}

#[test]
fn smooth_keeps_the_key_on_the_surviving_coincident_turn() {
    for surviving in [false, true] {
        let mut s = session();
        let id = keyed(&mut s, "M0 0 L10 0 L20 0 L10 0 L20 0", json!([[0, 1], [0, 3]]), [0, if surviving { 3 } else { 1 }]);
        s.execute("object.path.smooth", &json!({"ids": [id.0], "level": 50})).unwrap();
        let expected = (Some((id, (0, 2))), Some((10.0, 0.0)));
        assert_eq!((key_anchor(&s), key_at(&s)), expected);
    }
}

#[test]
fn smooth_keeps_the_key_on_a_closed_hairpin_turn() {
    let mut s = session();
    // Closed path with a hairpin turn at anchor 2 (40, 0) where segments 1->2 and 2->3 turn back 180 deg,
    // plus collinear midpoints so smoothing modifies the path.
    let id = keyed(&mut s, "M0 0 L20 0 L40 0 L20 0 L10 30 L0 15 Z", json!([[0, 2], [0, 4]]), [0, 2]);
    s.execute("object.path.smooth", &json!({"ids": [id.0], "level": 50})).unwrap();
    assert_eq!(key_at(&s), Some((40.0, 0.0)));
    assert!(key_anchor(&s).is_some());
}

#[test]
fn simplify_keeps_the_key_on_the_restored_closed_path_start() {
    let mut s = session();
    let id = keyed(&mut s, "M50 0 L75 0 L100 0 L100 100 L0 100 L0 0 L25 0 Z", json!([[0, 0], [0, 2]]), [0, 0]);
    s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": true, "wholePaths": true})).unwrap();
    assert_eq!(pts(&s, id), [(50.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0), (0.0, 0.0)]);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 0))), Some((50.0, 0.0))));
}

#[test]
fn simplify_selected_run_keeps_the_key_on_the_restored_closed_path_start() {
    let mut s = session();
    let selected = json!([[0, 5], [0, 6], [0, 0], [0, 1], [0, 2]]);
    let id = keyed(&mut s, "M50 0 L75 0 L100 0 L100 100 L0 100 L0 0 L25 0 Z", selected, [0, 0]);
    s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": true})).unwrap();
    assert_eq!(pts(&s, id), [(50.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0), (0.0, 0.0)]);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 0))), Some((50.0, 0.0))));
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
fn simplify_selected_segments_keeps_the_key_on_an_interior_corner() {
    let mut s = session();
    let id = keyed(&mut s, "M0 0 L10 0 L20 0 L20 10 L20 20 L30 20 L40 20", json!([[0, 0], [0, 1], [0, 2], [0, 3], [0, 4]]), [0, 2]);
    s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": true})).unwrap();
    assert_eq!(pts(&s, id), [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (30.0, 20.0), (40.0, 20.0)]);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), Some((20.0, 0.0))));
    let selected = s.doc().unwrap().selection.anchors.get(&id).unwrap();
    assert_eq!(selected.iter().copied().collect::<Vec<_>>(), [(0, 0), (0, 1), (0, 2)]);
}

#[test]
fn simplify_selected_segments_moves_a_removed_key_to_the_selected_coincident_survivor() {
    let mut s = session();
    let id = keyed(&mut s, "M10 0 L-10 -10 L0 0 L10 0 L20 0 L10 0 L10 20", json!([[0, 2], [0, 3], [0, 4], [0, 5]]), [0, 3]);
    // The selected run spans anchors 2 through 5 and removes anchor 3 between 2 and 4.
    // Its endpoint survives at the key's point, which also belongs to unselected anchor 0.
    s.execute("object.path.simplify", &json!({"tolerance": 1, "straightLines": true})).unwrap();
    assert_eq!(pts(&s, id), [(10.0, 0.0), (-10.0, -10.0), (0.0, 0.0), (20.0, 0.0), (10.0, 0.0), (10.0, 20.0)]);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 4))), Some((10.0, 0.0))));
    let selected = s.doc().unwrap().selection.anchors.get(&id).unwrap();
    assert!(selected.contains(&(0, 4)));
    assert!(!selected.contains(&(0, 0)));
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
fn merge_edge_keeps_the_key_on_the_opposite_edge() {
    let mut s = session();
    let a = keyed(&mut s, "M100 100 L150 104 L200 100 L200 50 L100 50 Z", json!([[0, 3], [0, 4]]), [0, 3]);
    let b = path(&mut s, "M200 100 L125 100 L100 100 L100 150 L200 150 Z");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 3], [0, 4]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 3]})).unwrap();
    let r = s.execute("addon.pathtools.mergeEdge", &json!({"a": a.0, "b": b.0, "at": [125, 100]})).unwrap();
    assert_eq!(r["made"], json!("edge"));
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (0, 4))), Some((200.0, 50.0))));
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
fn split_at_crossings_keeps_the_key_on_an_anchor_of_the_first_piece() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L100 0");
    let b = path(&mut s, "M50 -50 L50 50");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 0]})).unwrap();
    s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, b.0], "cut": true})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (0, 0))), Some((0.0, 0.0))));
}

#[test]
fn trim_clears_the_key_of_a_removed_subpath_that_shares_its_point_with_another() {
    let mut s = session();
    path(&mut s, "M100 50 L100 150");
    let id = keyed(&mut s, "M0 100 L0 300 M0 100 L50 100 L300 100", json!([[1, 0], [1, 1]]), [1, 0]);
    s.execute("addon.pathtools.trim", &json!({"at": [60, 100]})).unwrap();
    let left = pts(&s, id);
    assert_eq!(left.len(), 4, "{left:?}");
    assert!(left[2].0 > 99.0, "{left:?}");
    assert_eq!(key_anchor(&s), None);
}

#[test]
fn split_at_crossings_keeps_the_key_beside_a_subpath_that_shares_its_point() {
    let mut s = session();
    let a = path(&mut s, "M0 100 L0 300 M0 100 L300 100");
    let b = path(&mut s, "M100 50 L100 150");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[1, 0], [1, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [1, 0]})).unwrap();
    s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, b.0], "cut": true})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (1, 0))), Some((0.0, 100.0))));
}

#[test]
fn split_at_crossings_keeps_the_key_on_an_anchor_with_another_at_its_point() {
    let mut s = session();
    let a = path(&mut s, "M0 100 L30 110 L30 120 L0 100 L100 100");
    let b = path(&mut s, "M50 50 L50 150");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 0]})).unwrap();
    s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, b.0], "cut": true})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (0, 0))), Some((0.0, 100.0))));
}

#[test]
fn split_at_crossings_clears_a_key_where_it_cuts() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L50 0 L100 0");
    let b = path(&mut s, "M50 -50 L50 50");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, b.0], "cut": true})).unwrap();
    assert_eq!(key_anchor(&s), None);
}

#[test]
fn split_at_crossings_moves_the_key_to_the_piece_that_holds_its_anchor() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L100 100");
    let b = path(&mut s, "M0 100 L100 0");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.anchors", &json!({"id": b.0, "anchors": [[0, 0], [0, 1]], "mode": "add"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    let r = s.execute("addon.pathtools.crossings", &json!({"cut": true})).unwrap();
    let made = NodeId(r["ids"][1].as_u64().unwrap());
    assert_ne!(made, a);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((made, (0, 1))), Some((100.0, 100.0))));
}

#[test]
fn split_at_crossings_keeps_the_key_on_an_uncut_first_subpath() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L100 0 M0 100 L100 100");
    let b = path(&mut s, "M50 50 L50 150");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    let at = key_at(&s);
    let r = s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, b.0], "cut": true})).unwrap();
    assert_eq!(r["ids"][0], json!(a.0));
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (0, 1))), at));
    assert!(s.doc().unwrap().selection.contains(a));
}

#[test]
fn split_at_crossings_moves_the_key_past_the_pieces_of_a_split_first_subpath() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L100 0 M0 100 L100 100");
    let b = path(&mut s, "M50 -50 L50 50");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[1, 0], [1, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [1, 1]})).unwrap();
    let at = key_at(&s);
    s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, b.0], "cut": true})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (2, 1))), at));
    assert!(s.doc().unwrap().selection.contains(a));
}

#[test]
fn split_at_crossings_keeps_the_key_on_a_path_that_only_ends_on_the_other() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L50 0");
    let b = path(&mut s, "M50 -50 L50 50");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, b.0], "cut": true})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (0, 1))), Some((50.0, 0.0))));
}

#[test]
fn add_points_at_crossings_maps_the_key_past_inserted_anchors() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L100 0");
    let b = path(&mut s, "M25 -50 L25 50 L75 50 L75 -50");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (0, 3))), Some((100.0, 0.0))));
}

#[test]
fn add_points_at_crossings_maps_the_key_once_for_repeated_ids() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L100 0 L200 0");
    let b = path(&mut s, "M50 -50 L50 50");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    let at = key_at(&s);
    s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, a.0, b.0]})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (0, 2))), at));
}

#[test]
fn add_points_at_crossings_keeps_the_key_on_an_unchanged_endpoint() {
    let mut s = session();
    let a = path(&mut s, "M0 0 L50 0");
    let b = path(&mut s, "M50 -50 L50 50");
    s.execute("select.anchors", &json!({"id": a.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": a.0, "anchor": [0, 1]})).unwrap();
    let before = pts(&s, a);
    s.execute("addon.pathtools.crossings", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(pts(&s, a), before);
    assert_eq!(pts(&s, b).len(), 3);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((a, (0, 1))), Some((50.0, 0.0))));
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
fn trim_keeps_the_key_on_an_anchor_of_a_piece_left() {
    let mut s = session();
    path(&mut s, "M100 50 L100 150");
    path(&mut s, "M200 50 L200 150");
    let id = keyed(&mut s, "M0 100 L50 100 L300 100", json!([[0, 0], [0, 1]]), [0, 1]);
    s.execute("addon.pathtools.trim", &json!({"at": [250, 100]})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), Some((50.0, 100.0))));
    // The middle stretch goes next: the key's anchor moves to the path made of the last one.
    let id = keyed(&mut s, "M0 120 L300 120 L320 120", json!([[0, 0], [0, 1]]), [0, 1]);
    let r = s.execute("addon.pathtools.trim", &json!({"at": [150, 120]})).unwrap();
    let last = NodeId(r["ids"][1].as_u64().unwrap());
    assert_ne!(last, id);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((last, (0, 1))), Some((300.0, 120.0))));
}

#[test]
fn trim_keeps_the_key_on_an_unchanged_first_subpath() {
    for join in [true, false] {
        let mut s = session();
        path(&mut s, "M100 50 L100 150");
        path(&mut s, "M200 50 L200 150");
        let id = keyed(&mut s, "M0 200 L300 200 M0 100 L300 100", json!([[0, 0], [0, 1]]), [0, 1]);
        let at = key_at(&s);
        s.execute("addon.pathtools.trim", &json!({"at": [150, 100], "join": join})).unwrap();
        let p = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap();
        assert_eq!(p.subpaths.len(), 3);
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), at));
    }
}

#[test]
fn trim_maps_the_key_past_a_removed_first_subpath() {
    let mut s = session();
    let id = keyed(&mut s, "M0 100 L300 100 M0 200 L300 200", json!([[1, 0], [1, 1]]), [1, 1]);
    let at = key_at(&s);
    s.execute("addon.pathtools.trim", &json!({"at": [150, 100]})).unwrap();
    let p = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap();
    assert_eq!(p.subpaths.len(), 1);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), at));
}

#[test]
fn trim_maps_the_key_past_a_split_first_subpath() {
    for join in [true, false] {
        let mut s = session();
        path(&mut s, "M100 50 L100 150");
        path(&mut s, "M200 50 L200 150");
        let id = keyed(&mut s, "M0 100 L300 100 M0 200 L300 200", json!([[1, 0], [1, 1]]), [1, 1]);
        let at = key_at(&s);
        s.execute("addon.pathtools.trim", &json!({"at": [150, 100], "join": join})).unwrap();
        let p = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap();
        assert_eq!(p.subpaths.len(), 3);
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (2, 1))), at));
    }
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
fn the_smooth_tool_moves_either_coincident_key_to_the_survivor() {
    for surviving in [false, true] {
        let mut s = session();
        let zigzag = std::iter::once("M100 200".to_string())
            .chain((1..=40).map(|i| format!("L{} {}", 100 + i * 5, if i % 2 == 0 { 200 } else { 205 })))
            .chain(["L400 300 L200 200 L200 100".to_string()])
            .collect::<Vec<_>>()
            .join(" ");
        let id = keyed(&mut s, &zigzag, json!([[0, 20], [0, 42]]), [0, if surviving { 42 } else { 20 }]);
        let r = s.execute("path.smoothRegion", &json!({"points": [[150, 200], [200, 200], [250, 200]], "radius": 15})).unwrap();
        assert!(r["after"].as_u64().unwrap() < r["before"].as_u64().unwrap(), "{r}");
        let points = pts(&s, id);
        let index = points.iter().position(|&p| p == (200.0, 200.0)).unwrap();
        assert_eq!(points.iter().filter(|&&p| p == (200.0, 200.0)).count(), 1);
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, index))), Some((200.0, 200.0))));
    }
}

#[test]
fn the_smooth_tool_keeps_the_key_on_the_restored_closed_path_start() {
    let mut s = session();
    let outline = std::iter::once("M200 200 L300 200".to_string())
        .chain((1..=40).map(|i| format!("L{} {}", if i % 2 == 0 { 300 } else { 301 }, 200 + i * 5)))
        .chain(["L100 400 L100 200 Z".to_string()])
        .collect::<Vec<_>>()
        .join(" ");
    let id = keyed(&mut s, &outline, json!([[0, 0], [0, 42]]), [0, 0]);
    let start = pts(&s, id)[0];
    // The top corners bound a straight run whose refit removes the midpoint at the start.
    // The restart splits that line at its midpoint, and the right edge loses zigzag anchors.
    let r = s.execute("path.smoothRegion", &json!({"points": [[90, 200], [310, 200], [310, 410]], "radius": 15})).unwrap();
    assert!(r["after"].as_u64().unwrap() < r["before"].as_u64().unwrap(), "{r}");
    assert_eq!(pts(&s, id)[0], start);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 0))), Some(start)));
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
fn converting_a_shape_maps_the_key_through_reversed_anchor_order() {
    let mut s = session();
    let id = keyed(&mut s, "M90 90 L90 10 L10 10 L10 90 Z", json!([[0, 0], [0, 1]]), [0, 0]);
    s.execute("addon.pathtools.shape.convert", &json!({"ids": [id.0]})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 3))), Some((90.0, 90.0))));
}

#[test]
fn converting_a_shape_listed_twice_maps_the_key_once() {
    let mut s = session();
    let id = keyed(&mut s, "M90 90 L90 10 L10 10 L10 90 Z", json!([[0, 0], [0, 1]]), [0, 0]);
    s.execute("addon.pathtools.shape.convert", &json!({"ids": [id.0, id.0]})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 3))), Some((90.0, 90.0))));
}

#[test]
fn converting_a_shape_keeps_the_key_with_forward_anchor_order() {
    let mut s = session();
    let id = keyed(&mut s, "M90 90 L10 90 L10 10 L90 10 Z", json!([[0, 0], [0, 1]]), [0, 0]);
    s.execute("addon.pathtools.shape.convert", &json!({"ids": [id.0]})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 0))), Some((90.0, 90.0))));
}

#[test]
fn changing_a_slice_angle_keeps_the_key_on_its_center() {
    let mut s = session();
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "rectangle", "center": [200, 150], "sliceStart": 0, "sliceEnd": 90})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
    let before = pts(&s, id).len();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceEnd": 200})).unwrap();
    assert_ne!(pts(&s, id).len(), before);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 0))), Some((200.0, 150.0))));
}

#[test]
fn changing_a_sliced_polygons_side_count_keeps_the_key_on_its_center() {
    let mut s = session();
    let r = s
        .execute("addon.pathtools.shape.create", &json!({"kind": "polygon", "center": [200, 150], "count": 6, "sliceStart": 0, "sliceEnd": 90}))
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "count": 12})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 0))), Some((200.0, 150.0))));
}

#[test]
fn resizing_a_rounded_slice_moves_the_key_with_its_corner_when_the_cut_leaves_the_corner() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "rectangle", "center": [200, 150], "width": 100, "height": 100, "radius": 10, "sliceStart": 40, "sliceEnd": 220}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    let before = pts(&s, id).len();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 200})).unwrap();
    assert_eq!(pts(&s, id).len(), before);
    // The end of the corner's arc goes from (250, 110) to (300, 110), one place further along.
    assert_eq!(key_anchor(&s), Some((id, (0, 3))));
    let (x, y) = exact_key_at(&s).unwrap();
    assert!((x - 300.0).hypot(y - 110.0) < 1e-3, "{x}, {y}");
}

#[test]
fn rounding_other_corners_of_a_heart_keeps_the_key_on_its_flank() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "heart", "center": [200, 150], "width": 100, "height": 100, "radius": 10, "a": 0, "b": 0}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let before = pts(&s, id).len();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 5]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 5]})).unwrap();
    let at = key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "a": 0.4, "b": 1})).unwrap();
    assert_eq!(pts(&s, id).len(), before);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 4))), at));
}

#[test]
fn moving_the_rounded_notch_of_a_heart_keeps_the_key_on_its_end() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "heart", "center": [200, 150], "width": 100, "height": 100, "radius": 10, "a": 0.4, "b": 1}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "a": 0.5})).unwrap();
    assert_eq!(key_anchor(&s), Some((id, (0, 0))));
}

#[test]
fn moving_the_rounded_notch_of_a_heart_keeps_its_key_when_the_tip_becomes_round_too() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "heart", "center": [200, 150], "width": 100, "height": 100, "radius": 10, "a": 0.4, "b": 1}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let before = pts(&s, id).len();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "a": 0.5, "b": 0})).unwrap();
    assert_ne!(pts(&s, id).len(), before);
    assert_eq!(key_anchor(&s), Some((id, (0, 0))));
}

#[test]
fn a_key_on_one_of_two_anchors_at_a_point_is_cleared_when_a_slice_edit_renumbers_them() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "rectangle", "center": [200, 150], "width": 200, "height": 100, "radius": 50, "sliceStart": 0, "sliceEnd": 180}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let p = pts(&s, id);
    assert!((p[3].0 - p[4].0).hypot(p[3].1 - p[4].1) < 1e-6, "{p:?}");
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceStart": 70})).unwrap();
    assert_eq!(key_anchor(&s), None, "{:?}", pts(&s, id));
}

#[test]
fn moving_a_slice_with_anchors_at_one_point_keeps_the_key_index() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "rectangle", "center": [200, 150], "width": 100, "height": 100, "radius": 50, "sliceStart": 10, "sliceEnd": 280}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let p = pts(&s, id);
    for k in 1..p.len() {
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, k]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, k]})).unwrap();
        s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "center": [200 + 10 * k, 150]})).unwrap();
        assert_eq!(key_anchor(&s), Some((id, (0, k))), "{p:?}");
    }
}

#[test]
fn changing_one_angle_of_a_sliced_ring_keeps_the_key_on_the_other_cut() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ring", "center": [200, 150], "width": 100, "height": 100, "sliceStart": 0, "sliceEnd": 180}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
    let at = key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceEnd": 90})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 0))), at));
}

#[test]
fn opening_a_sliced_ring_keeps_the_key_on_its_hole() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ring", "center": [200, 150], "width": 100, "height": 100, "sliceStart": 0, "sliceEnd": 90}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    // The closed slice's last anchor, where its hole starts, is the last of the open one's second contour.
    let last = pts(&s, id).len() - 1;
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, last]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, last]})).unwrap();
    let at = key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceOpen": true})).unwrap();
    assert_eq!(key_at(&s), at);
    assert_eq!(key_anchor(&s).map(|(n, (contour, _))| (n, contour)), Some((id, 1)));
}

#[test]
fn opening_a_slice_drops_a_key_on_its_center() {
    let mut s = session();
    let r = s.execute("addon.pathtools.shape.create", &json!({"kind": "ellipse", "center": [200, 150], "sliceStart": 0, "sliceEnd": 90})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceOpen": true})).unwrap();
    assert_eq!(key_anchor(&s), None);
}

#[test]
fn changing_a_sliced_polygons_side_count_keeps_the_key_on_its_top_corner() {
    let mut s = session();
    let r = s
        .execute("addon.pathtools.shape.create", &json!({"kind": "polygon", "center": [200, 150], "count": 6, "sliceStart": 0, "sliceEnd": 90}))
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    let at = key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "count": 12})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), at));
}

#[test]
fn resizing_a_sliced_ellipse_keeps_a_boundary_key_at_the_same_index() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [200, 150], "width": 100, "height": 100, "sliceStart": 40, "sliceEnd": 220}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    let (x, y) = pts(&s, id)[1];
    let before = pts(&s, id).len();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "width": 200})).unwrap();
    assert_eq!(pts(&s, id).len(), before);
    assert_eq!(key_anchor(&s), Some((id, (0, 1))));
    let (now_x, now_y) = pts(&s, id)[1];
    assert!((now_x - (200.0 + 2.0 * (x - 200.0))).abs() < 1e-3 && (now_y - y).abs() < 1e-3);
}

#[test]
fn changing_a_sliced_ellipses_angle_clears_a_boundary_key_with_equal_anchor_counts() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [200, 150], "width": 100, "height": 100, "sliceStart": 40, "sliceEnd": 220}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    let before = pts(&s, id).len();
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceStart": 50})).unwrap();
    assert_eq!(pts(&s, id).len(), before);
    assert_eq!(key_anchor(&s), None);
}

#[test]
fn changing_a_sliced_ellipses_end_angle_keeps_the_start_cut_key() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [200, 150], "width": 100, "height": 100, "sliceStart": 40, "sliceEnd": 220}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    let at = exact_key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceEnd": 230})).unwrap();
    assert_eq!(key_anchor(&s), Some((id, (0, 1))));
    let ((x, y), (now_x, now_y)) = (at.unwrap(), exact_key_at(&s).unwrap());
    assert!((now_x - x).hypot(now_y - y) < 1e-3);
}

#[test]
fn changing_a_sliced_ellipses_start_angle_moves_the_end_cut_key_to_the_new_last_anchor() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [200, 150], "width": 100, "height": 100, "sliceStart": 40, "sliceEnd": 220}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let before = pts(&s, id).len();
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, before - 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, before - 1]})).unwrap();
    let at = exact_key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceStart": 130})).unwrap();
    let after = pts(&s, id).len();
    assert_ne!(after, before);
    assert_eq!(key_anchor(&s), Some((id, (0, after - 1))));
    let ((x, y), (now_x, now_y)) = (at.unwrap(), exact_key_at(&s).unwrap());
    assert!((now_x - x).hypot(now_y - y) < 1e-3);
}

#[test]
fn changing_a_tiny_sliced_ellipses_angles_clears_a_boundary_key_within_geometric_tolerance() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "ellipse", "center": [200, 150], "width": 0.01, "height": 0.01, "sliceStart": 40, "sliceEnd": 70}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    let before = pts(&s, id);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceStart": 50, "sliceEnd": 80})).unwrap();
    let after = pts(&s, id);
    assert_eq!(after.len(), before.len());
    assert_ne!(after[1], before[1]);
    assert!(before.iter().zip(&after).all(|(&(x, y), &(now_x, now_y))| (now_x - x).hypot(now_y - y) < 1e-3));
    assert_eq!(key_anchor(&s), None);
}

#[test]
fn wrapping_a_sliced_rectangles_start_angle_keeps_a_boundary_key_and_its_point() {
    let mut s = session();
    let r = s
        .execute(
            "addon.pathtools.shape.create",
            &json!({"kind": "rectangle", "center": [200, 150], "width": 100, "height": 100, "sliceStart": 0, "sliceEnd": 70}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    let at = key_at(&s);
    s.execute("addon.pathtools.shape.set", &json!({"id": id.0, "sliceStart": 360})).unwrap();
    assert_eq!(key_anchor(&s), Some((id, (0, 1))));
    assert_eq!(key_at(&s), at);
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
fn simplify_keeps_the_key_when_a_later_degenerate_subpath_drops() {
    let mut s = session();
    let id = keyed(&mut s, "M0 0 L50 0 L100 0 M200 200 L200 200", json!([[0, 0], [0, 2]]), [0, 2]);
    s.execute("object.path.simplify", &json!({"tolerance": 1, "wholePaths": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths.len(), 1);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), Some((100.0, 0.0))));
}

#[test]
fn simplify_moves_the_key_past_an_earlier_dropped_subpath() {
    let mut s = session();
    let id = keyed(&mut s, "M200 200 L200 200 M0 0 L50 0 L100 0", json!([[1, 0], [1, 2]]), [1, 2]);
    s.execute("object.path.simplify", &json!({"tolerance": 1, "wholePaths": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths.len(), 1);
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), Some((100.0, 0.0))));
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

/// The direct-selected anchors of path `id`.
fn selected(s: &Session, id: NodeId) -> Vec<(usize, usize)> {
    s.doc().unwrap().selection.anchors.get(&id).into_iter().flatten().copied().collect()
}

#[test]
fn artwork_cleanup_keeps_the_key_anchor_on_its_point() {
    for (kind, d, anchors, key, to, at, left) in [
        ("collinearAnchors", "M0 0 L50 0 L100 0 L100 80 L0 80 Z", json!([[0, 2], [0, 3]]), [0, 3], 2, (100.0, 80.0), [1, 2]),
        ("duplicateAnchors", "M0 0 L50 0 L50 0 L100 0 L100 80 L0 80 Z", json!([[0, 4], [0, 5]]), [0, 4], 3, (100.0, 80.0), [3, 4]),
        // The second of two anchors at one point merges into the first.
        ("duplicateAnchors", "M0 0 L50 0 L50 0 L100 0 L100 80 L0 80 Z", json!([[0, 2], [0, 4]]), [0, 2], 1, (50.0, 0.0), [1, 3]),
        // The last anchor of a closed path merges into the first, and so does one that closes it.
        ("duplicateAnchors", "M0 0 L100 0 L100 80 L0 0.005 Z", json!([[0, 2], [0, 3]]), [0, 3], 0, (0.0, 0.0), [0, 2]),
        ("nearlyClosed", "M0 0 L100 0 L100 80 L0 0.005", json!([[0, 2], [0, 3]]), [0, 3], 0, (0.0, 0.0), [0, 2]),
    ] {
        let mut s = session();
        let id = keyed(&mut s, d, anchors, key);
        s.execute("addon.cleanup.fix", &json!({"kinds": [kind]})).unwrap();
        assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, to))), Some(at)), "{kind}: {d}");
        assert_eq!(selected(&s, id), left.map(|ai| (0, ai)), "{kind}: {d}");
    }
}

#[test]
fn artwork_cleanup_that_removes_the_key_anchor_clears_it() {
    let mut s = session();
    let id = keyed(&mut s, "M0 0 L50 0 L100 0 L100 80 L0 80 Z", json!([[0, 1], [0, 2], [0, 3]]), [0, 1]);
    s.execute("addon.cleanup.fix", &json!({"kinds": ["collinearAnchors"]})).unwrap();
    assert_eq!(key_anchor(&s), None, "the key was at {:?}", key_at(&s));
    assert_eq!(selected(&s, id), [(0, 1), (0, 2)]);
}

#[test]
fn artwork_cleanup_keeps_a_selected_segment_that_is_still_there() {
    let mut s = session();
    let id = path(&mut s, "M0 0 L50 0 L100 0 L100 80 L0 80 Z");
    s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 0], [0, 2], [0, 4]], "mode": "set"})).unwrap();
    s.execute("addon.cleanup.fix", &json!({"kinds": ["collinearAnchors"]})).unwrap();
    // Segment 0 joined the anchor that went; 2 and the closing one are 1 and 3 now.
    let sel = &s.doc().unwrap().selection;
    assert_eq!(sel.segments.get(&id).into_iter().flatten().copied().collect::<Vec<_>>(), [(0, 1), (0, 3)]);
    assert_eq!(selected(&s, id), [(0, 0), (0, 1), (0, 2), (0, 3)]);
}

#[test]
fn artwork_cleanup_keeps_an_independent_anchor_when_a_selected_segment_collapses() {
    let mut s = session();
    let id = path(&mut s, "M0 0 L0 0 L0 0 L100 0 L100 80 L0 80 Z");
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 1]], "mode": "add"})).unwrap();
    s.execute("addon.cleanup.fix", &json!({"kinds": ["duplicateAnchors"]})).unwrap();
    assert_eq!(selected(&s, id), [(0, 0)]);
    assert!(!s.doc().unwrap().selection.segments.contains_key(&id));
}

#[test]
fn configuring_an_inferred_star_clears_the_key_anchor_until_its_layout_is_stored() {
    let mut s = session();
    let outline = craft_geom::shapes::star_configured(craft_geom::Point::new(200.0, 150.0), 100.0, 50.0, 5, 0.0, 0.0, 0.0);
    let id = path(&mut s, &outline.to_bezpath().to_svg());
    let node = s.doc().unwrap().doc.node(id).unwrap();
    assert!(node.live_shape().is_none());
    assert!(node.extras().attrs.is_none());
    assert!(vectorcraft_tools::addons::box3d::CustomShape::read(node).is_some());
    for (ratio, stored) in [(0.6, false), (0.7, true)] {
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
        let before = pts(&s, id);
        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "spokeRatio": ratio})).unwrap();
        assert_ne!(pts(&s, id), before);
        if stored {
            assert_eq!(key_anchor(&s), Some((id, (0, 3))));
            assert_eq!(selected(&s, id), [(0, 0), (0, 3)]);
        } else {
            assert_eq!(key_anchor(&s), None);
            assert!(selected(&s, id).is_empty());
        }
    }
}

#[test]
fn convert_to_shape_matches_thin_ellipse_anchors_one_to_one_in_contour_order() {
    for reverse in [false, true] {
        for shift in 0..4 {
            let mut outline =
                vectorcraft_doc::LiveShape::Ellipse { w: 0.01, h: 100.0, pie: (0.0, 360.0), xf: craft_geom::Affine::IDENTITY, anchors: 4 }.to_path();
            let anchors = &mut outline.subpaths[0].anchors;
            let right = anchors.iter_mut().max_by(|a, b| a.p.x.total_cmp(&b.p.x)).unwrap();
            right.p.x = 0.001;
            let mut order = [0, 1, 2, 3];
            if reverse {
                anchors.reverse();
                order.reverse();
                for a in anchors.iter_mut() {
                    std::mem::swap(&mut a.h_in, &mut a.h_out);
                }
            }
            anchors.rotate_left(shift);
            order.rotate_left(shift);
            for k in 0..4 {
                let mut s = session();
                let id = keyed(&mut s, &outline.to_bezpath().to_svg(), json!([[0, k], [0, (k + 1) % 4]]), [0, k]);
                s.execute("object.shape.convertToShape", &json!({})).unwrap();
                assert_eq!(key_anchor(&s), Some((id, (0, order[k]))), "reverse {reverse}, shift {shift}, anchor {k}");
                let mut expected = [(0, order[k]), (0, order[(k + 1) % 4])];
                expected.sort();
                assert_eq!(selected(&s, id), expected, "reverse {reverse}, shift {shift}, anchor {k}");
                assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().live_shape(), Some(vectorcraft_doc::LiveShape::Ellipse { .. })));
            }
        }
    }
}

#[test]
fn convert_to_shape_keeps_segments_on_an_ellipse_in_either_direction() {
    for circle in [
        "M50 0 C77.6142 0 100 22.3858 100 50 C100 77.6142 77.6142 100 50 100 C22.3858 100 0 77.6142 0 50 C0 22.3858 22.3858 0 50 0 Z",
        "M50 0 C22.3858 0 0 22.3858 0 50 C0 77.6142 22.3858 100 50 100 C77.6142 100 100 77.6142 100 50 C100 22.3858 77.6142 0 50 0 Z",
    ] {
        for k in 0..4 {
            let mut s = session();
            let id = path(&mut s, circle);
            let before = pts(&s, id);
            s.execute("select.segments", &json!({"id": id.0, "segments": [[0, k]], "mode": "set"})).unwrap();
            s.execute("object.shape.convertToShape", &json!({})).unwrap();
            let st = s.doc().unwrap();
            assert!(matches!(st.doc.node(id).unwrap().live_shape(), Some(vectorcraft_doc::LiveShape::Ellipse { .. })));
            let path = st.doc.node(id).unwrap().path_data().unwrap();
            let segments: Vec<_> = st.selection.segments.get(&id).into_iter().flatten().copied().collect();
            assert_eq!(segments.len(), 1, "{circle}, segment {k}");
            let (si, ai) = segments[0];
            let sp = &path.subpaths[si];
            let ends = [sp.anchors[ai].p, sp.anchors[(ai + 1) % sp.anchors.len()].p].map(|p| (p.x.round(), p.y.round()));
            assert!(ends.contains(&before[k]) && ends.contains(&before[(k + 1) % 4]), "{ends:?}");
            assert_eq!(selected(&s, id).len(), 2);
        }
    }
}

#[test]
fn convert_to_shape_keeps_distinct_corners_on_a_thin_skewed_rectangle() {
    for k in 0..4 {
        let mut s = session();
        let id = keyed(&mut s, "M0 0 L100 0 L100 0.01 L0 0.001 Z", json!([[0, k], [0, (k + 1) % 4]]), [0, k]);
        s.execute("object.shape.convertToShape", &json!({})).unwrap();
        assert_eq!(key_anchor(&s), Some((id, (0, k))));
        assert_eq!(selected(&s, id).len(), 2);
        let st = s.doc().unwrap();
        assert!(matches!(st.doc.node(id).unwrap().live_shape(), Some(vectorcraft_doc::LiveShape::Rectangle { .. })));
    }
}

#[test]
fn convert_to_shape_keeps_the_key_anchor_on_its_point() {
    let mut s = session();
    let circle = "M50 0 C77.6142 0 100 22.3858 100 50 C100 77.6142 77.6142 100 50 100 C22.3858 100 0 77.6142 0 50 C0 22.3858 22.3858 0 50 0 Z";
    let id = keyed(&mut s, circle, json!([[0, 1], [0, 2]]), [0, 1]);
    s.execute("object.shape.convertToShape", &json!({})).unwrap();
    assert_eq!(key_at(&s), Some((100.0, 50.0)), "{:?}", key_anchor(&s));
    let st = s.doc().unwrap();
    let path = st.doc.node(id).unwrap().path_data().unwrap();
    let at: Vec<_> = selected(&s, id).iter().map(|&(si, ai)| path.subpaths[si].anchors[ai].p).map(|p| (p.x.round(), p.y.round())).collect();
    assert!(at.len() == 2 && at.contains(&(100.0, 50.0)) && at.contains(&(50.0, 100.0)), "{at:?}");
}

#[test]
fn whole_shapes_keep_direct_selection_when_stored_angles_change() {
    for (create, params) in [
        ("addon.shapes.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 60})),
        ("addon.shapes.ellipse", json!({"x": 0, "y": 0, "width": 100, "height": 60})),
        ("addon.shapes.polygon", json!({"cx": 100, "cy": 100, "radius": 60, "sides": 6})),
    ] {
        for angle in ["startAngle", "endAngle"] {
            let mut s = session();
            let id = NodeId(s.execute(create, &params).unwrap()["id"].as_u64().unwrap());
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
            s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
            let before = s.doc().unwrap().selection.clone();
            let outline = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
            let mut p = json!({"ids": [id.0]});
            p[angle] = json!(45);
            let r = s.execute("addon.shapes.configure", &p).unwrap();
            assert_eq!(r["updated"], json!(1), "{create}: {angle}");
            assert_eq!(s.doc().unwrap().selection, before, "{create}: {angle}");
            assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap(), &outline, "{create}: {angle}");
            s.execute("addon.shapes.configure", &json!({"ids": [id.0], "arcMode": "arc"})).unwrap();
            assert!(selected(&s, id).is_empty(), "{create}: {angle}");
            assert_eq!(key_anchor(&s), None, "{create}: {angle}");
        }
    }
}

#[test]
fn a_new_side_count_for_a_polygon_clears_the_key_anchor() {
    for (create, set) in [("shape.polygon", "object.setLiveShape"), ("addon.shapes.polygon", "addon.shapes.configure")] {
        let mut s = session();
        let r = s.execute(create, &json!({"cx": 300, "cy": 200, "radius": 60, "sides": 6})).unwrap();
        let id = NodeId(r["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
        // The count it has leaves the key where it is.
        s.execute(set, &json!({"ids": [id.0], "sides": 6})).unwrap();
        assert_eq!(key_anchor(&s), Some((id, (0, 3))), "{set}");
        s.execute(set, &json!({"ids": [id.0], "sides": 5})).unwrap();
        assert_eq!(key_anchor(&s), None, "{set}: the key was at {:?}", key_at(&s));
        assert!(selected(&s, id).is_empty(), "{set}");
    }
}

#[test]
fn a_polygon_side_count_sets_the_picked_corners_before_clearing_selection_and_key() {
    for (direct, extra, sides, anchors) in [
        (false, json!({}), 5, 10),
        (true, json!({"corners": [0]}), 5, 6),
        (true, json!({"items": [{"corners": [0]}]}), 5, 6),
        (true, json!({}), 5, 6),
        (true, json!({"items": [{}]}), 5, 6),
        (true, json!({}), 6, 7),
    ] {
        let mut s = session();
        let id = NodeId(s.execute("shape.polygon", &json!({"cx": 300, "cy": 200, "radius": 60, "sides": 6})).unwrap()["id"].as_u64().unwrap());
        if direct {
            let other = path(&mut s, "M0 0 L10 10");
            s.execute("select.anchors", &json!({"id": other.0, "anchors": [[0, 0]], "mode": "set"})).unwrap();
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0]], "mode": "add"})).unwrap();
            s.execute("select.key", &json!({"id": id.0, "anchor": [0, 0]})).unwrap();
        }
        let mut p = extra;
        p["id"] = json!(id.0);
        p["sides"] = json!(sides);
        p["radius"] = json!(10);
        if p["items"].is_array() {
            p["items"][0]["id"] = json!(id.0);
        }
        s.execute("object.setLiveShape", &p).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchor_count(), anchors);
        if direct {
            let Some(vectorcraft_doc::LiveShape::Polygon { radii, .. }) = s.doc().unwrap().doc.node(id).unwrap().live_shape() else {
                panic!("the polygon stays live");
            };
            assert!(radii[0] > 0.0);
            assert!(radii[1..].iter().all(|r| *r == 0.0), "only the picked corner is cut");
        }
        if sides != 6 {
            assert!(selected(&s, id).is_empty());
            assert_eq!(key_anchor(&s), None);
        } else {
            assert!(!selected(&s, id).is_empty());
            assert!(key_anchor(&s).is_some());
        }
    }
}

#[test]
fn liquify_drops_a_split_curve_on_a_closed_two_anchor_path() {
    for (segment, y) in [(0, -75), (1, 75)] {
        let mut s = session();
        let id = path(&mut s, "M0 0 C0 -100 100 -100 100 0 C100 100 0 100 0 0 Z");
        s.execute("select.segments", &json!({"id": id.0, "segments": [[0, segment]], "mode": "set"})).unwrap();
        s.execute("object.liquify", &json!({"tool": "pucker", "points": [[50, y]], "diameter": 30, "simplifyOn": false, "ids": [id.0]})).unwrap();
        assert!(pts(&s, id).len() > 2, "the selected curve splits");
        assert!(!s.doc().unwrap().selection.segments.contains_key(&id), "segment {segment}");
        assert!(selected(&s, id).is_empty(), "the other curve's endpoints stay unselected");
    }
}

#[test]
fn moving_a_rectangle_cut_to_another_corner_clears_the_key_anchor() {
    let mut s = session();
    let r = s.execute("addon.shapes.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 60, "radii": [10, 1e-12, 0, 0]})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    let count = pts(&s, id).len();
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "radii": [1e-12, 10, 0, 0]})).unwrap();
    assert_eq!(pts(&s, id).len(), count, "the cut moves without changing the anchor count");
    assert_eq!(key_anchor(&s), None);
    assert!(selected(&s, id).is_empty());
}

#[test]
fn ellipse_angle_edits_clear_selection_even_with_equal_anchor_counts() {
    for mode in ["pie", "chord", "arc"] {
        let mut s = session();
        let r = s
            .execute("addon.shapes.ellipse", &json!({"x": 0, "y": 0, "width": 100, "height": 60, "startAngle": 0, "endAngle": 160, "arcMode": mode}))
            .unwrap();
        let id = NodeId(r["id"].as_u64().unwrap());
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
        let before = s.doc().unwrap().selection.clone();
        let outline = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone();
        s.execute("addon.shapes.configure", &json!({"ids": [id.0], "endAngle": 170})).unwrap();
        assert_ne!(s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap(), &outline, "{mode}");
        assert_ne!(s.doc().unwrap().selection, before, "{mode}");
        assert_eq!(key_anchor(&s), None, "{mode}: changed angles invalidate the old layout");
        assert!(selected(&s, id).is_empty(), "{mode}");
    }
}

#[test]
fn closing_an_ellipse_pie_without_an_arc_mode_clears_the_key_anchor() {
    let mut s = session();
    let r = s
        .execute("addon.shapes.ellipse", &json!({"x": 0, "y": 0, "width": 100, "height": 60, "startAngle": 0, "endAngle": 180, "arcMode": "pie"}))
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "endAngle": 0})).unwrap();
    assert_eq!(key_anchor(&s), None);
    assert!(selected(&s, id).is_empty());
}

#[test]
fn reversing_a_parallel_boxs_y_angle_clears_the_key_anchor() {
    let mut s = session();
    let r = s
        .execute(
            "addon.shapes.box3d",
            &json!({"x": 0, "y": 0, "width": 100, "height": 60, "angleY": 30, "parallelX": true, "parallelY": true, "parallelZ": true}),
        )
        .unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "angleY": -30})).unwrap();
    assert_eq!(key_anchor(&s), None);
    assert!(selected(&s, id).is_empty());
}

#[test]
fn a_spirals_divergence_keeps_the_key_anchor_but_its_turns_clear_it() {
    let mut s = session();
    let r = s.execute("addon.shapes.spiral", &json!({"cx": 300, "cy": 200, "radius": 60, "turns": 3, "divergence": 1})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    let before = pts(&s, id);
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "divergence": 2})).unwrap();
    assert_ne!(pts(&s, id), before);
    assert_eq!(key_anchor(&s), Some((id, (0, 3))));
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "turns": 4})).unwrap();
    assert_eq!(key_anchor(&s), None);
    assert!(selected(&s, id).is_empty());
}

/// A reversed spiral is a plain path, as a reversed live shape is, so a setting does not draw it
/// forward again.
#[test]
fn configuring_a_reversed_spiral_leaves_its_anchors_and_key_anchor() {
    let mut s = session();
    let r = s.execute("addon.shapes.spiral", &json!({"cx": 300, "cy": 200, "radius": 60, "turns": 3, "divergence": 1})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let forward = pts(&s, id);
    s.execute("path.reverse", &json!({"ids": [id.0]})).unwrap();
    let reversed = pts(&s, id);
    assert_ne!(reversed, forward);
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    let anchors = selected(&s, id);
    assert_eq!(anchors.len(), 2);
    let r = s.execute("addon.shapes.configure", &json!({"ids": [id.0], "divergence": 2})).unwrap();
    assert_eq!(r["updated"], 0);
    assert_eq!(pts(&s, id), reversed);
    assert_eq!(key_anchor(&s), Some((id, (0, 3))));
    assert_eq!(selected(&s, id), anchors);
}

#[test]
fn configuring_a_polylines_divergence_clears_the_key_anchor() {
    let mut s = session();
    let id = path(&mut s, "M0 0 L20 10 L30 40 L10 60 L-20 30");
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 1]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 1]})).unwrap();
    s.execute("addon.shapes.configure", &json!({"ids": [id.0], "divergence": 2})).unwrap();
    assert_eq!(key_anchor(&s), None);
    assert!(selected(&s, id).is_empty());
}

#[test]
fn a_polygon_radius_keeps_the_key_anchor_on_its_corner() {
    let mut s = session();
    let id = NodeId(s.execute("shape.polygon", &json!({"cx": 300, "cy": 200, "radius": 60, "sides": 6})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
    s.execute("object.setLiveShape", &json!({"id": id.0, "polygonRadius": 80})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 3))), Some((300.0, 280.0))));
}

#[test]
fn a_pie_that_changes_an_ellipses_anchors_clears_the_key_anchor() {
    for (set, start, end) in [("object.setLiveShape", "pieStart", "pieEnd"), ("addon.shapes.configure", "startAngle", "endAngle")] {
        // A pie of 30 to 300 degrees is drawn with another number of anchors than the ellipse;
        // one of 0 to 180 degrees is drawn with four, as the ellipse is.
        for (a, b) in [(30, 300), (0, 180)] {
            let mut s = session();
            let id = NodeId(s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap());
            s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 3]], "mode": "set"})).unwrap();
            s.execute("select.key", &json!({"id": id.0, "anchor": [0, 3]})).unwrap();
            let mut p = json!({"ids": [id.0]});
            p[start] = json!(a);
            p[end] = json!(b);
            if set == "addon.shapes.configure" {
                p["arcMode"] = json!("pie");
            }
            s.execute(set, &p).unwrap();
            assert_eq!(key_anchor(&s), None, "{set} {a} to {b}: the key was at {:?}", key_at(&s));
            assert!(selected(&s, id).is_empty(), "{set}");
        }
    }
}

#[test]
fn a_liquify_stroke_keeps_the_key_anchor_on_its_point() {
    let mut s = session();
    let id = keyed(&mut s, SQUARE, json!([[0, 1], [0, 2]]), [0, 2]);
    let stroke = |n: usize| {
        let pts: Vec<_> = (0..n).map(|i| json!([50 + i * 10, 10])).collect();
        json!({"tool": "warp", "points": pts, "diameter": 30, "ids": [id.0]})
    };
    // Each preview of a drag starts again from the path and the selection as they were.
    s.begin_interaction("Warp Tool").unwrap();
    for n in 1..4 {
        s.preview("object.liquify", &stroke(n)).unwrap();
    }
    s.commit_interaction().unwrap();
    let count = pts(&s, id).len();
    assert!(count > 4, "the stroke added anchors: {count}");
    assert_eq!(key_at(&s), Some((90.0, 90.0)), "{:?}", key_anchor(&s));
    let st = s.doc().unwrap();
    let path = st.doc.node(id).unwrap().path_data().unwrap();
    let at: Vec<_> = selected(&s, id).iter().map(|&(si, ai)| path.subpaths[si].anchors[ai].p).map(|p| (p.x.round(), p.y.round())).collect();
    assert_eq!(at, [(90.0, 10.0), (90.0, 90.0)]);
}

#[test]
fn shifted_partial_ellipse_angles_clear_direct_selection() {
    for (set, start, end) in [("object.setLiveShape", "pieStart", "pieEnd"), ("addon.shapes.configure", "startAngle", "endAngle")] {
        let mut s = session();
        let id = NodeId(s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap());
        let mut p = json!({"ids": [id.0]});
        p[start] = json!(0);
        p[end] = json!(180);
        if set == "addon.shapes.configure" {
            p["arcMode"] = json!("pie");
        }
        s.execute(set, &p).unwrap();
        s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
        s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
        let before = s.doc().unwrap().selection.clone();
        s.execute(set, &p).unwrap();
        assert_eq!(s.doc().unwrap().selection, before, "unchanged pie: {set}");
        let count = pts(&s, id).len();
        p[start] = json!(90);
        p[end] = json!(270);
        s.execute(set, &p).unwrap();
        assert_eq!(pts(&s, id).len(), count);
        assert_eq!(key_anchor(&s), None, "{set}");
        assert!(selected(&s, id).is_empty(), "{set}");
        assert!(!s.doc().unwrap().selection.segments.contains_key(&id));
        assert!(s.doc().unwrap().selection.objects.contains(&id));
    }
}

#[test]
fn pencil_join_transfers_keys_through_both_endpoint_directions() {
    for end in ["start", "end"] {
        for connect in ["start", "end"] {
            for key in [0, 1] {
                for keep in [true, false] {
                    let mut s = session();
                    let a = path(&mut s, "M0 0 L100 0");
                    let b = keyed(&mut s, "M200 0 L300 0", json!([[0, 0], [0, 1]]), [0, key]);
                    let at = key_at(&s);
                    s.execute(
                        "path.freehand",
                        &json!({"points": [[100, 0], [150, 0], [200, 0]], "fit": false,
                        "extend": {"id": a.0, "end": end}, "connect": {"id": b.0, "end": connect}, "keepSelected": keep}),
                    )
                    .unwrap();
                    if keep {
                        assert_eq!(key_anchor(&s).map(|(id, _)| id), Some(a), "{end} {connect} {key}");
                        assert_eq!(key_at(&s), at, "{end} {connect} {key}");
                    } else {
                        assert_eq!(key_anchor(&s), None);
                    }
                    assert!(s.doc().unwrap().doc.node(b).is_none());
                }
            }
        }
    }
}

#[test]
fn invalid_pencil_join_keeps_the_key_and_geometry() {
    let mut s = session();
    let a = keyed(&mut s, "M0 0 L100 0", json!([[0, 0], [0, 1]]), [0, 1]);
    let before = pts(&s, a);
    let selection = s.doc().unwrap().selection.clone();
    assert!(
        s.execute("path.freehand", &json!({"points": [[100, 0], [200, 0]], "extend": {"id": a.0}, "connect": {"id": a.0, "end": "start"}})).is_err()
    );
    assert_eq!(pts(&s, a), before);
    assert_eq!(s.doc().unwrap().selection, selection);
}

#[test]
fn pencil_join_keeps_keys_from_the_extended_path() {
    for end in ["start", "end"] {
        for key in [0, 1] {
            let mut s = session();
            let b = path(&mut s, "M200 0 L300 0");
            let a = keyed(&mut s, "M0 0 L100 0", json!([[0, 0], [0, 1]]), [0, key]);
            let at = key_at(&s);
            s.execute(
                "path.freehand",
                &json!({"points": [[100, 0], [150, 0], [200, 0]], "fit": false,
                "extend": {"id": a.0, "end": end}, "connect": {"id": b.0, "end": "start"}}),
            )
            .unwrap();
            assert_eq!(key_at(&s), at, "{end} {key}");
            assert_eq!(key_anchor(&s).map(|(id, _)| id), Some(a));
        }
    }
}

#[test]
fn invalid_partial_ellipse_configuration_keeps_direct_selection() {
    let mut s = session();
    let id = NodeId(
        s.execute("addon.shapes.ellipse", &json!({"x": 0, "y": 0, "width": 100, "height": 60, "startAngle": 0, "endAngle": 180, "arcMode": "pie"}))
            .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    let before = s.doc().unwrap().selection.clone();
    let outline = pts(&s, id);
    assert!(s.execute("addon.shapes.configure", &json!({"ids": [id.0], "startAngle": 90, "endAngle": 270, "arcMode": "invalid"})).is_err());
    assert_eq!(pts(&s, id), outline);
    assert_eq!(s.doc().unwrap().selection, before);
    assert!(s.execute("object.setLiveShape", &json!({"ids": [id.0], "pieStart": 90, "pieEnd": 270, "constrainPie": true})).is_err());
    assert_eq!(pts(&s, id), outline);
    assert_eq!(s.doc().unwrap().selection, before);
}

#[test]
fn pencil_extension_keeps_a_key_on_an_untouched_subpath() {
    let mut s = session();
    let id = keyed(&mut s, "M0 100 L100 100 L50 150 Z M0 0 L100 0", json!([[0, 0], [0, 1]]), [0, 1]);
    let at = key_at(&s);
    s.execute("path.freehand", &json!({"points": [[100, 0], [150, 0]], "extend": {"id": id.0}})).unwrap();
    assert_eq!((key_anchor(&s), key_at(&s)), (Some((id, (0, 1))), at));
}

#[test]
fn shifted_partial_ellipse_angles_clear_selected_segments() {
    for set in ["object.setLiveShape", "addon.shapes.configure"] {
        let mut s = session();
        let id = NodeId(
            s.execute(
                "addon.shapes.ellipse",
                &json!({"x": 0, "y": 0, "width": 100, "height": 60, "startAngle": 0, "endAngle": 180, "arcMode": "pie"}),
            )
            .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        s.execute("select.segments", &json!({"id": id.0, "segments": [[0, 1]], "mode": "set"})).unwrap();
        let p = if set == "object.setLiveShape" {
            json!({"ids": [id.0], "pieStart": 90, "pieEnd": 270})
        } else {
            json!({"ids": [id.0], "startAngle": 90, "endAngle": 270})
        };
        s.execute(set, &p).unwrap();
        let sel = &s.doc().unwrap().selection;
        assert!(!sel.segments.contains_key(&id), "{set}");
        assert!(selected(&s, id).is_empty(), "{set}");
        assert!(sel.objects.contains(&id), "{set}");
    }
}

#[test]
fn whole_live_ellipse_angle_edits_keep_direct_selection() {
    let mut s = session();
    let id = NodeId(s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.anchors", &json!({"id": id.0, "anchors": [[0, 0], [0, 2]], "mode": "set"})).unwrap();
    s.execute("select.key", &json!({"id": id.0, "anchor": [0, 2]})).unwrap();
    let before = s.doc().unwrap().selection.clone();
    let outline = pts(&s, id);
    s.execute("object.setLiveShape", &json!({"ids": [id.0], "pieStart": 45, "pieEnd": 45})).unwrap();
    assert_eq!(s.doc().unwrap().selection, before);
    assert_eq!(pts(&s, id), outline);
}

#[test]
fn whole_path_alignment_uses_the_preserved_key_anchor_point() {
    for target in [None, Some("auto"), Some("key"), Some("selection")] {
        for object_key in [false, true] {
            let mut s = session();
            let id = path(&mut s, "M100 100 L150 100 L200 100");
            let other = path(&mut s, "M300 200 L400 200");
            s.doc_mut().unwrap().selection.objects = vec![id, other];
            s.doc_mut().unwrap().selection.key_anchor = Some((id, (0, 0)));
            s.doc_mut().unwrap().selection.key = object_key.then_some(other);
            let before = pts(&s, id);
            let mut params = json!({"horizontal": "center", "bounds": "geometric"});
            if let Some(target) = target {
                params["to"] = json!(target);
            }
            let mut invalid = params.clone();
            invalid["horizontal"] = json!("invalid");
            assert!(s.execute("object.align", &invalid).is_err());
            assert_eq!(pts(&s, other), vec![(300.0, 200.0), (400.0, 200.0)]);
            s.execute("object.align", &params).unwrap();
            let x = if target == Some("selection") { 250.0 } else { 100.0 };
            assert_eq!(key_at(&s), Some((x, before[0].1)), "only a key target keeps the key point fixed");
            assert_eq!(pts(&s, id), before.iter().map(|&(_, y)| (x, y)).collect::<Vec<_>>());
            assert_eq!(pts(&s, other), vec![(x, 200.0), (x, 200.0)]);
        }
    }
}
