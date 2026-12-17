//! The Width tool on compound paths: the stroke is the compound's, so its members are edited
//! through it, by the tool and by the width point commands given a member.

use serde_json::json;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

/// Two 200 pt lines made into a compound path with a 10 pt stroke → (compound, members).
fn compound() -> (Session, NodeId, Vec<NodeId>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    let members: Vec<NodeId> = [200, 300]
        .iter()
        .map(|y| NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": y, "x2": 300, "y2": y})).unwrap()["id"].as_u64().unwrap()))
        .collect();
    s.execute("select.set", &json!({"ids": [members[0].0, members[1].0]})).unwrap();
    let c = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    (s, c, members)
}

fn profile(s: &Session, id: NodeId) -> Option<Vec<(f64, f64, f64)>> {
    s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().and_then(|st| st.profile.as_ref().map(|p| p.points.clone()))
}

#[test]
fn the_width_tool_edits_a_compound_paths_stroke() {
    let (mut s, c, members) = compound();
    assert!(s.doc().unwrap().doc.node(members[1]).is_some(), "members keep their ids");
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    // Drag out from the second member's middle: 20 pt either side.
    for (k, y) in [(PointerKind::Down, 301.0), (PointerKind::Drag, 310.0), (PointerKind::Drag, 320.0), (PointerKind::Up, 320.0)] {
        s.pointer(&PointerEvent::new(k, 200.0, y), v).unwrap();
    }
    let p = profile(&s, c).expect("the compound's stroke has the width point");
    assert!(p.iter().any(|q| (q.0 - 0.5).abs() < 1e-3 && (q.1 - 4.0).abs() < 1e-6), "{p:?}");
    assert_eq!(s.journal.last().unwrap().1["id"], json!(c.0));
}

/// A compound path whose stroke draws with a brush: a press or a double-click on a member puts the
/// tool's reason in the status bar and leaves the stroke and the undo history as they were.
#[test]
fn the_width_tool_says_why_it_leaves_a_brushed_compound_path_alone() {
    let (mut s, c, _) = compound();
    s.execute("brush.apply", &json!({"ids": [c.0], "name": "3 pt. Round"})).unwrap();
    let steps = s.journal.len();
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    for (kind, reason) in [(PointerKind::Down, true), (PointerKind::Drag, false), (PointerKind::Up, false), (PointerKind::DoubleClick, true)] {
        let ui = s.pointer(&PointerEvent::new(kind, 200.0, 301.0), v).unwrap();
        let said = ui.iter().any(|r| matches!(r, UiRequest::Status(m) if m == vectorcraft_tools::distort::KEEPS_SIZE));
        assert_eq!(said, reason, "{kind:?}: {ui:?}");
    }
    assert_eq!(profile(&s, c), None);
    assert_eq!(s.journal.len(), steps, "no command ran");
}

#[test]
fn width_point_commands_given_a_member_edit_the_compound() {
    let (mut s, c, members) = compound();
    s.execute("stroke.widthPoint.set", &json!({"id": members[0].0, "t": 0.25, "left": 10, "right": 10})).unwrap();
    assert_eq!(profile(&s, c).unwrap().len(), 3);
    s.execute("stroke.widthPoint.remove", &json!({"id": members[1].0, "index": 1})).unwrap();
    assert_eq!(profile(&s, c).unwrap().len(), 2);
    s.execute("stroke.widthProfile.set", &json!({"ids": [members[0].0, members[1].0], "points": [[0, 0, 0], [1, 2, 2]]})).unwrap();
    assert_eq!(profile(&s, c).unwrap(), vec![(0.0, 0.0, 0.0), (1.0, 2.0, 2.0)]);
}

#[test]
fn alt_shift_click_adds_width_marker_in_one_undo_step_without_dialog() {
    let (mut s, c, _) = compound();
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    let alt_shift = vectorcraft_tools::Mods { alt: true, shift: true, ..Default::default() };
    let steps = s.journal.len();

    // Alt+Shift+Click on the second member at t = 0.25 (x = 150, y = 300) adds a width marker without opening a dialog.
    let down = s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 300.5).with_mods(alt_shift), v).unwrap();
    let up = s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 300.5).with_mods(alt_shift), v).unwrap();
    for ui in [down, up] {
        assert!(!ui.iter().any(|r| matches!(r, UiRequest::Dialog(..))), "Alt+Shift+Click must not open a dialog: {ui:?}");
    }
    let p = profile(&s, c).expect("Alt+Shift+Click created a profile with the new marker");
    assert_eq!(p.len(), 3, "{p:?}");
    assert!(p.iter().any(|q| (q.0 - 0.25).abs() < 1e-3 && (q.1 - 1.0).abs() < 1e-6 && (q.2 - 1.0).abs() < 1e-6), "{p:?}");
    assert_eq!(s.journal.len(), steps + 1, "one undoable command recorded");

    // One undo removes the added width marker cleanly.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(profile(&s, c), None);
}

/// A circle (center (200, 200), radius 100) with a 20 pt stroke → (session, circle, the unit
/// vector from the center to where its path starts and ends).
fn circle() -> (Session, NodeId, (f64, f64)) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    let id = NodeId(s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 200})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 20})).unwrap();
    let start = s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
    (s, id, ((start.x - 200.0) / 100.0, (start.y - 200.0) / 100.0))
}

/// How many width points the Width tool draws (each with a handle at either end).
fn diamonds(s: &mut Session, v: ViewInfo) -> usize {
    s.overlays(v).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Handle { .. })).count() / 2
}

/// Drag a width point out from `(x, y)` to `(x + dx, y + dy)`.
fn drag(s: &mut Session, v: ViewInfo, (x, y): (f64, f64), (dx, dy): (f64, f64)) {
    for (k, px, py) in [
        (PointerKind::Down, x, y),
        (PointerKind::Drag, x + dx / 2.0, y + dy / 2.0),
        (PointerKind::Drag, x + dx, y + dy),
        (PointerKind::Up, x + dx, y + dy),
    ] {
        s.pointer(&PointerEvent::new(k, px, py), v).unwrap();
    }
}

/// The first width point dragged out on a closed path shows alone: the points at the path's start
/// and end, which the profile starts with at the stroke's weight, show no handle. Undo removes
/// the point. An open path still shows its two ends.
#[test]
fn the_first_width_point_on_a_closed_path_shows_alone() {
    let (mut s, id, (ux, uy)) = circle();
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    // A quarter turn from the start, dragged 20 pt outward.
    let (ox, oy) = (-uy, ux);
    drag(&mut s, v, (200.0 + 101.0 * ox, 200.0 + 101.0 * oy), (20.0 * ox, 20.0 * oy));
    let p = profile(&s, id).expect("the drag made a profile");
    assert_eq!(p.len(), 3, "{p:?}");
    assert_eq!(diamonds(&mut s, v), 1, "only the placed point shows");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(profile(&s, id), None);
    assert_eq!(diamonds(&mut s, v), 0);

    // An open line shows the placed point and both of its ends.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    let line = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 400, "x2": 300, "y2": 400})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [line.0]})).unwrap();
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    s.select_tool("width", v).unwrap();
    drag(&mut s, v, (200.0, 401.0), (0.0, 20.0));
    assert_eq!(profile(&s, line).map(|p| p.len()), Some(3));
    assert_eq!(diamonds(&mut s, v), 3, "an open path's ends show");
}

/// On a closed path the points at t = 0 and t = 1 are one place: while their widths match, a width
/// set on either or a new point at either end sets both, and deleting either gives both the
/// stroke's weight back. With different widths they stay separate points.
#[test]
fn the_seam_points_of_a_closed_path_change_together() {
    let (mut s, id, _) = circle();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.25, "left": 20, "right": 20})).unwrap();
    // Weight 20: half is 10, so 15 pt a side is a factor of 1.5.
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.0, "left": 15, "right": 15, "index": 0})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 1.5, 1.5), (0.25, 2.0, 2.0), (1.0, 1.5, 1.5)]);
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 1.0, "left": 5, "right": 5})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 0.5, 0.5), (0.25, 2.0, 2.0), (1.0, 0.5, 0.5)]);
    s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "index": 0})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 1.0, 1.0), (0.25, 2.0, 2.0), (1.0, 1.0, 1.0)]);
    // Deleting a seam point that already has the stroke's weight changes nothing: no undo step.
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "index": 2})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    // Deleting every point leaves a uniform stroke.
    s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "indices": [0, 1, 2]})).unwrap();
    assert_eq!(profile(&s, id), None);
    // An adjoining adjustment that reaches one seam point changes both.
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [0.25, 1, 1], [0.75, 2, 2], [1, 1, 1]]})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.25, "left": 20, "right": 20, "index": 1, "adjustAdjoining": true})).unwrap();
    let adjusted = vec![(0.0, 2.0, 2.0), (0.25, 2.0, 2.0), (0.75, 4.0, 4.0), (1.0, 2.0, 2.0)];
    assert_eq!(profile(&s, id).unwrap(), adjusted);
    // The seam point, given by either of its indices, adjusts the nearest points either side of the seam.
    for (index, t) in [(0, 0.0), (3, 1.0)] {
        s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [0.25, 1, 1], [0.75, 2, 2], [1, 1, 1]]})).unwrap();
        s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": t, "left": 20, "right": 20, "index": index, "adjustAdjoining": true})).unwrap();
        assert_eq!(profile(&s, id).unwrap(), adjusted, "index {index}");
    }

    // A step at the seam: the two points are separate.
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [0.5, 2, 2], [1, 3, 3]]})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.0, "left": 5, "right": 5, "index": 0})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 0.5, 0.5), (0.5, 2.0, 2.0), (1.0, 3.0, 3.0)]);
    s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "index": 0})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.5, 2.0, 2.0), (1.0, 3.0, 3.0)]);

    // On an open path the ends are separate too.
    let (mut s, c, _) = compound();
    s.execute("stroke.widthPoint.set", &json!({"id": c.0, "t": 0.0, "left": 15, "right": 15, "index": 0})).unwrap();
    assert_eq!(profile(&s, c).unwrap(), vec![(0.0, 3.0, 3.0), (1.0, 1.0, 1.0)]);
}

/// With only the seam pair in the profile, Adjust Adjoining has no neighbor to change: the two
/// points of the seam are one point, so each takes the set widths once.
#[test]
fn adjusting_a_seam_without_neighbors_sets_each_endpoint_once() {
    for (index, t) in [(0, 0.0), (1, 1.0)] {
        for indexed in [false, true] {
            let (mut s, id, _) = circle();
            if indexed {
                s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [1, 1, 1]]})).unwrap();
            }
            let before = profile(&s, id);
            let mut params = json!({"id": id.0, "t": t, "left": 20, "right": 15, "adjustAdjoining": true});
            if indexed {
                params["index"] = json!(index);
            }
            s.execute("stroke.widthPoint.set", &params).unwrap();
            assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 2.0, 1.5), (1.0, 2.0, 1.5)], "{params}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(profile(&s, id), before);
        }
    }
}

/// A single interior point adjusts its matched seam neighbor once.
#[test]
fn an_interior_point_adjusts_the_seam_once() {
    let (mut s, id, _) = circle();
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [0.5, 1, 1], [1, 1, 1]]})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.5, "index": 1, "left": 20, "right": 20, "adjustAdjoining": true})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 2.0, 2.0), (0.5, 2.0, 2.0), (1.0, 2.0, 2.0)]);
}

/// Adjoining changes from both halves of a step overflow when combined at the seam.
/// The command refuses the edit and leaves the document and its undo history as they were.
#[test]
fn overflowing_combined_seam_adjustment_leaves_the_stroke_unchanged() {
    let (mut s, id, _) = circle();
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1e305, 1], [0.5, 1, 1], [0.5, 1, 2], [1, 1e305, 1]]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let err = s
        .execute(
            "stroke.widthPoint.set",
            &json!({"id": id.0, "t": 0.5, "index": 1, "left": 1000, "right": 10, "outIndex": 2, "outLeft": 500, "outRight": 20, "adjustAdjoining": true}),
        )
        .unwrap_err();
    assert!(err.to_string().contains("width factors must be finite"), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

/// With the seam point and another point Shift-selected, a double-click on either one opens
/// Width Point Edit on both, the seam as both of its points.
#[test]
fn double_click_on_either_selected_center_edits_the_seam_and_interior_point() {
    for hit in [0, 1] {
        let (mut s, id, (ux, uy)) = circle();
        s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 2, 2], [0.5, 1, 1], [1, 2, 2]]})).unwrap();
        let view = ViewInfo::default();
        s.select_tool("width", view).unwrap();
        let centers = [(200.0 + 100.0 * ux, 200.0 + 100.0 * uy), (200.0 - 100.0 * ux, 200.0 - 100.0 * uy)];
        let click = |s: &mut Session, (x, y), shift| {
            let mods = vectorcraft_tools::Mods { shift, ..Default::default() };
            for kind in [PointerKind::Down, PointerKind::Up] {
                s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), view).unwrap();
            }
        };
        click(&mut s, centers[0], false);
        click(&mut s, centers[1], true);
        click(&mut s, centers[hit], false);
        click(&mut s, centers[hit], false);
        let (x, y) = centers[hit];
        let requests = s.pointer(&PointerEvent::new(PointerKind::DoubleClick, x, y), view).unwrap();
        assert!(
            requests.iter().any(|r| matches!(r, UiRequest::Dialog(name, p) if name == "widthPoint" && p["indices"] == json!([0, 1, 2]))),
            "{requests:?}"
        );
    }
}

/// A compound path of closed members hides its seam pair at the stroke's weight on every member,
/// and shows it once on each member otherwise.
#[test]
fn closed_compound_members_share_the_seam_visibility() {
    let (mut s, first, (ux, uy)) = circle();
    let second = s.execute("shape.ellipse", &json!({"x": 350, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [first.0, second]})).unwrap();
    let owner = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [owner]})).unwrap();
    s.execute("stroke.set", &json!({"ids": [owner], "weight": 20})).unwrap();
    let view = ViewInfo::default();
    s.select_tool("width", view).unwrap();
    for (factor, per_member) in [(1, 1), (2, 2)] {
        s.execute("stroke.widthProfile.set", &json!({"ids": [owner], "points": [[0, factor, factor], [0.5, 3, 3], [1, factor, factor]]})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Move, 200.0 + 100.0 * ux, 200.0 + 100.0 * uy), view).unwrap();
        assert_eq!(diamonds(&mut s, view), 2 * per_member);
    }
}

/// A seam point with the same widths on both of its points shows once on a closed path, and a drag
/// of its handle widens both.
#[test]
fn a_seam_point_with_its_own_width_shows_once_and_drags_both() {
    let (mut s, id, (ux, uy)) = circle();
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 2, 2], [0.5, 1, 1], [1, 2, 2]]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    // The outer handle's end of the seam point is 20 pt outside the path's start: dragged 10 pt
    // farther out.
    drag(&mut s, v, (200.0 + 120.0 * ux, 200.0 + 120.0 * uy), (10.0 * ux, 10.0 * uy));
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 3.0, 3.0), (0.5, 1.0, 1.0), (1.0, 3.0, 3.0)]);
    assert_eq!(diamonds(&mut s, v), 2, "the seam point and the one at t = 0.5");
    // A drag of its center along the path leaves it where it is.
    let before = profile(&s, id);
    let (ox, oy) = (-uy, ux);
    drag(&mut s, v, (200.0 + 100.0 * ux, 200.0 + 100.0 * uy), (30.0 * ox, 30.0 * oy));
    assert_eq!(profile(&s, id), before);
}

/// Dragging the starting-point triangle on a closed profiled path moves `profile_start` in one
/// undo step, shifts width points with it, and refuses open paths via `stroke.widthProfile.setStart`.
#[test]
fn sliding_width_profile_start_point_on_closed_path_undoes_in_one_step() {
    let (mut s, id, _) = circle();
    s.execute("stroke.set", &json!({"ids": [id.0], "profile": "lens"})).unwrap();
    let undo_before = s.doc().unwrap().history.undo.len();
    let r = s.execute("stroke.widthProfile.setStart", &json!({"id": id.0, "start": 0.25})).unwrap();
    assert!((r["start"].as_f64().unwrap() - 0.25).abs() < 1e-9);
    assert!((s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().profile_start - 0.25).abs() < 1e-9);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().profile_start, 0.0);

    // Uniform closed strokes without a width profile and open paths both refuse `stroke.widthProfile.setStart`.
    let (mut s_u, uid, _) = circle();
    assert!(s_u.execute("stroke.widthProfile.setStart", &json!({"id": uid.0, "start": 0.25})).is_err());
    assert_eq!(s_u.doc().unwrap().doc.node(uid).unwrap().appearance.stroke().unwrap().profile_start, 0.0);

    // Valid small offsets outside the 1e-12 seam threshold are stored and match the response.
    let small = s.execute("stroke.widthProfile.setStart", &json!({"id": id.0, "start": 5e-10})).unwrap();
    assert_eq!(small["start"].as_f64().unwrap(), 5e-10);
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().profile_start, 5e-10);

    // Open paths refuse `stroke.widthProfile.setStart`.
    let line = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 400, "x2": 300, "y2": 400})).unwrap()["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"ids": [line.0], "weight": 10, "profile": "lens"})).unwrap();
    assert!(s.execute("stroke.widthProfile.setStart", &json!({"id": line.0, "start": 0.25})).is_err());

    // `document.inspect` reports `strokeOptions.profileStart`, and `stroke.set` accepts `strokeOptions` back unchanged.
    s.execute("stroke.widthProfile.setStart", &json!({"id": id.0, "start": 0.375})).unwrap();
    let inspected = s.execute("document.inspect", &json!({})).unwrap();
    let opts =
        inspected["layers"][0]["children"].as_array().unwrap().iter().find(|n| n["id"].as_u64() == Some(id.0)).unwrap()["strokeOptions"].clone();
    assert!((opts["profileStart"].as_f64().unwrap() - 0.375).abs() < 1e-9, "{opts}");
    let mut round_trip = opts.as_object().unwrap().clone();
    round_trip.insert("ids".into(), json!([id.0]));
    s.execute("stroke.set", &Value::Object(round_trip)).unwrap();
    assert!((s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().profile_start_norm() - 0.375).abs() < 1e-9);

    // A mixed open + closed compound path honors and edits `profileStart` on its closed subpath.
    let (mut sm, closed_id, _) = circle();
    sm.execute("stroke.set", &json!({"ids": [closed_id.0], "profile": "lens"})).unwrap();
    sm.execute("stroke.widthProfile.setStart", &json!({"id": closed_id.0, "start": 0.25})).unwrap();
    let open_id = NodeId(sm.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 100, "y2": 10})).unwrap()["id"].as_u64().unwrap());
    sm.execute("select.set", &json!({"ids": [closed_id.0, open_id.0]})).unwrap();
    let cid = NodeId(sm.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    assert!((sm.doc().unwrap().doc.node(cid).unwrap().appearance.stroke().unwrap().profile_start_norm() - 0.25).abs() < 1e-9);
    let moved = sm.execute("stroke.widthProfile.setStart", &json!({"id": cid.0, "start": 0.6})).unwrap();
    assert!((moved["start"].as_f64().unwrap() - 0.6).abs() < 1e-9);
    assert!((sm.doc().unwrap().doc.node(cid).unwrap().appearance.stroke().unwrap().profile_start_norm() - 0.6).abs() < 1e-9);
    sm.execute("stroke.widthProfile.setStart", &json!({"id": cid.0, "start": 0.0})).unwrap();
    assert_eq!(sm.doc().unwrap().doc.node(cid).unwrap().appearance.stroke().unwrap().profile_start_norm(), 0.0);

    // Clearing a stroke's profile (including via Shape Builder partial edges) never leaks an old `profile_start` into the next profile.
    let (mut sb, rect_a, _) = circle();
    sb.execute("stroke.set", &json!({"ids": [rect_a.0], "profile": "taperStart"})).unwrap();
    sb.execute("stroke.widthProfile.setStart", &json!({"id": rect_a.0, "start": 0.4})).unwrap();
    // Simulate a partial-edge clear (as Shape Builder's `fit_to_edge` does) or stale field on a uniform stroke.
    sb.edit("clear", |d, _| {
        d.node_mut(rect_a).unwrap().appearance.stroke_mut().unwrap().profile = None;
        Ok(())
    })
    .unwrap();
    assert_eq!(sb.doc().unwrap().doc.node(rect_a).unwrap().appearance.stroke().unwrap().profile_start_norm(), 0.0);
    sb.execute("stroke.set", &json!({"ids": [rect_a.0], "profile": "lens"})).unwrap();
    assert_eq!(sb.doc().unwrap().doc.node(rect_a).unwrap().appearance.stroke().unwrap().profile_start_norm(), 0.0);
    sb.edit("stale", |d, _| {
        let st = d.node_mut(rect_a).unwrap().appearance.stroke_mut().unwrap();
        st.profile = None;
        st.profile_start = 0.4;
        Ok(())
    })
    .unwrap();
    sb.execute("stroke.widthPoint.set", &json!({"id": rect_a.0, "t": 0.5, "left": 10.0, "right": 10.0})).unwrap();
    assert_eq!(sb.doc().unwrap().doc.node(rect_a).unwrap().appearance.stroke().unwrap().profile_start_norm(), 0.0);

    // Scripts can execute `stroke.widthProfile.setStart` as an undoable document edit.
    let (mut sc, sc_id, _) = circle();
    sc.execute("stroke.set", &json!({"ids": [sc_id.0], "profile": "lens"})).unwrap();
    let src = format!("vc.run('stroke.widthProfile.setStart', {{id: {}, start: 0.75}});", sc_id.0);
    sc.execute("script.run", &json!({"source": src, "name": "start.js", "answers": []})).unwrap();
    assert!((sc.doc().unwrap().doc.node(sc_id).unwrap().appearance.stroke().unwrap().profile_start_norm() - 0.75).abs() < 1e-9);
    sc.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(sc.doc().unwrap().doc.node(sc_id).unwrap().appearance.stroke().unwrap().profile_start_norm(), 0.0);
}

#[test]
fn modifying_unselected_path_with_width_tool_selects_it() {
    for realtime in [true, false] {
        let (mut s, a, (ux, uy)) = circle();
        s.prefs.real_time_drawing = realtime;
        let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 400, "x2": 300, "y2": 400})).unwrap()["id"].as_u64().unwrap());
        s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
        // Select only `a`, leaving `b` unselected.
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        let v = ViewInfo::default();
        s.select_tool("width", v).unwrap();

        // Plain non-modifying click on `b` keeps `a` selected.
        for k in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(k, 200.0, 400.5), v).unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.objects, vec![a]);

        // Dragging on `b` and canceling with Escape keeps `a` selected and adds no undo step.
        let undo_before = s.doc().unwrap().history.undo.len();
        s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 400.5), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 420.0), v).unwrap();
        s.tool_key(vectorcraft_tools::ToolKey::Escape, Default::default(), v).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);

        // Dragging out a width point on `b` commits in one undo step and selects `b`.
        drag(&mut s, v, (200.0, 400.5), (0.0, 20.0));
        assert_eq!(s.doc().unwrap().selection.objects, vec![b], "realtime={realtime}: drag change selects `b`");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1);

        // Now switch selection back to `b` and add a marker on unselected `a` via Alt+Shift+Click.
        let alt_shift = vectorcraft_tools::Mods { alt: true, shift: true, ..Default::default() };
        let (ox, oy) = (-uy, ux);
        let px = 200.0 + 100.0 * ox;
        let py = 200.0 + 100.0 * oy;
        s.pointer(&PointerEvent::new(PointerKind::Down, px, py).with_mods(alt_shift), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, px, py).with_mods(alt_shift), v).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![a], "realtime={realtime}: Alt+Shift+Click change selects `a`");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 2);
    }
}

#[test]
fn width_tool_selection_tracks_committed_changes_only() {
    let alt = vectorcraft_tools::Mods { alt: true, ..Default::default() };
    let alt_shift = vectorcraft_tools::Mods { alt: true, shift: true, ..Default::default() };
    let v = ViewInfo::default();

    for realtime in [true, false] {
        // 1. Rejected width preview (> 100_000) preserves opening selection on drag release,
        //    release-only Alt+Shift drag, and tool deactivation.
        #[derive(Clone, Copy, Debug)]
        enum End {
            Release,
            ReleaseOnly,
            Deactivate,
        }
        for mode in [End::Release, End::ReleaseOnly, End::Deactivate] {
            let (mut s, a, _) = circle();
            s.prefs.real_time_drawing = realtime;
            let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
            s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
            s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
            s.select_tool("width", v).unwrap();
            let undo_before = s.doc().unwrap().history.undo.len();

            match mode {
                End::Release => {
                    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
                    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 100_202.0), v).unwrap();
                    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 100_202.0), v).unwrap();
                }
                End::ReleaseOnly => {
                    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0).with_mods(alt_shift), v).unwrap();
                    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 100_202.0).with_mods(alt_shift), v).unwrap();
                }
                End::Deactivate => {
                    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
                    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 100_202.0), v).unwrap();
                    s.select_tool("selection", v).unwrap();
                }
            }
            assert_eq!(s.doc().unwrap().selection.objects, vec![a], "realtime={realtime} {mode:?}: rejected preview must keep `a` selected");
            assert!(s.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().profile.is_none());
            assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
        }

        // 2. Mode::Copy replacing an identical discontinuous half makes no edit -> keeps `a` selected
        //    (both on release and on deactivate).
        for deactivate in [false, true] {
            let (mut s, a, _) = circle();
            s.prefs.real_time_drawing = realtime;
            let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
            s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
            s.execute(
                "stroke.widthProfile.set",
                &json!({"ids": [b.0], "points": [[0.0, 1.0, 1.0], [0.25, 1.0, 1.0], [0.5, 1.0, 1.0], [0.5, 2.0, 2.0], [1.0, 1.0, 1.0]]}),
            )
            .unwrap();
            s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
            s.select_tool("width", v).unwrap();
            let undo_before = s.doc().unwrap().history.undo.len();

            s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 200.0).with_mods(alt), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0).with_mods(alt), v).unwrap();
            if deactivate {
                s.select_tool("selection", v).unwrap();
            } else {
                s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0).with_mods(alt), v).unwrap();
            }
            assert_eq!(
                s.doc().unwrap().selection.objects,
                vec![a],
                "realtime={realtime} deactivate={deactivate}: identical copy must keep `a` selected"
            );
            assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
        }

        // 3. Mode::Copy dragged away and back to the same single point inserts a duplicate -> selects `b`
        //    (both on release and on deactivate).
        for deactivate in [false, true] {
            let (mut s, a, _) = circle();
            s.prefs.real_time_drawing = realtime;
            let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
            s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
            s.execute("stroke.widthProfile.set", &json!({"ids": [b.0], "points": [[0.0, 1.0, 1.0], [0.5, 2.0, 2.0], [1.0, 1.0, 1.0]]})).unwrap();
            s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
            s.select_tool("width", v).unwrap();
            let undo_before = s.doc().unwrap().history.undo.len();

            s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 200.0).with_mods(alt), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 240.0, 200.0).with_mods(alt), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 200.0).with_mods(alt), v).unwrap();
            if deactivate {
                s.select_tool("selection", v).unwrap();
            } else {
                s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 200.0).with_mods(alt), v).unwrap();
            }
            assert_eq!(
                s.doc().unwrap().selection.objects,
                vec![b],
                "realtime={realtime} deactivate={deactivate}: copy back onto single point inserts duplicate and selects `b`"
            );
            assert_eq!(s.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().profile.as_ref().unwrap().points.len(), 4);
            assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1);
        }
    }

    // 4. Deleting a matched seam point already at (1.0, 1.0) with another interior point makes no edit
    //    -> keeps opening selection.
    let (mut s, closed_id, _) = circle();
    s.execute("stroke.widthProfile.set", &json!({"ids": [closed_id.0], "points": [[0.0, 1.0, 1.0], [0.5, 2.0, 2.0], [1.0, 1.0, 1.0]]})).unwrap();
    let other = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 80, "y2": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.select_tool("width", v).unwrap();
    let seam = s.doc().unwrap().doc.node(closed_id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, seam.x, seam.y), v).unwrap();
    }
    let undo_before = s.doc().unwrap().history.undo.len();
    s.tool_key(vectorcraft_tools::ToolKey::Delete, Default::default(), v).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![other]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
}

#[test]
fn width_tool_selection_applies_when_external_command_settles_drag() {
    let v = ViewInfo::default();
    for realtime in [true, false] {
        // 1. An empty `command.batch` mid-drag settles the modifying width drag and selects `b`,
        //    and a later release or tool switch leaves `b` selected.
        for deactivate in [false, true] {
            let (mut s, a, _) = circle();
            s.prefs.real_time_drawing = realtime;
            let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
            s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
            s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
            s.select_tool("width", v).unwrap();

            s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 220.0), v).unwrap();
            s.execute("command.batch", &json!({"commands": []})).unwrap();
            assert_eq!(
                s.doc().unwrap().selection.objects,
                vec![b],
                "realtime={realtime} deactivate={deactivate}: batch settlement must select modified `b`"
            );
            if deactivate {
                s.select_tool("selection", v).unwrap();
            } else {
                s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 220.0), v).unwrap();
            }
            assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
        }

        // 2. If the batch explicitly changes selection after settling, later release preserves the
        //    batch's selection rather than overwriting it with `b`.
        let (mut s, a, _) = circle();
        s.prefs.real_time_drawing = realtime;
        let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
        let c = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 300, "x2": 300, "y2": 300})).unwrap()["id"].as_u64().unwrap());
        s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.select_tool("width", v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 220.0), v).unwrap();
        s.execute("command.batch", &json!({"commands": [{"command": "select.set", "params": {"ids": [c.0]}}]})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![c]);
        s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 220.0), v).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![c]);

        // 3. Settling an un-dragged press or a rejected (>100_000) preview leaves `a` selected.
        for rejected in [false, true] {
            let (mut s, a, _) = circle();
            s.prefs.real_time_drawing = realtime;
            let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
            s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
            s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
            s.select_tool("width", v).unwrap();

            s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
            if rejected {
                s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 100_202.0), v).unwrap();
            }
            s.execute("command.batch", &json!({"commands": []})).unwrap();
            assert_eq!(s.doc().unwrap().selection.objects, vec![a], "realtime={realtime} rejected={rejected}");
            s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 201.0), v).unwrap();
            assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
        }

        // 4. Settling a closed-path start-handle drag via `command.batch` selects the modified path.
        let (mut s, closed_id, (ux, uy)) = circle();
        s.prefs.real_time_drawing = realtime;
        s.execute("stroke.set", &json!({"ids": [closed_id.0], "profile": "lens"})).unwrap();
        let other = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 80, "y2": 10})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        s.select_tool("width", v).unwrap();
        // Hover closed path to reveal its start triangle, then grab it outside the stroke edge.
        let start = s.doc().unwrap().doc.node(closed_id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
        s.pointer(&PointerEvent::new(PointerKind::Move, start.x, start.y), v).unwrap();
        let hx = start.x + 14.0 * ux;
        let hy = start.y + 14.0 * uy;
        s.pointer(&PointerEvent::new(PointerKind::Down, hx, hy), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0 - 100.0 * uy, 200.0 + 100.0 * ux), v).unwrap();
        s.execute("command.batch", &json!({"commands": []})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![closed_id], "realtime={realtime}: settled start drag selects path");
        s.pointer(&PointerEvent::new(PointerKind::Up, 200.0 - 100.0 * uy, 200.0 + 100.0 * ux), v).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![closed_id]);
    }
}

#[test]
fn width_tool_batch_settlement_records_journal_and_loads_paints() {
    let v = ViewInfo::default();
    for new_art_basic in [true, false] {
        for realtime in [true, false] {
            let mut s = Session::new();
            s.prefs.new_art_basic = new_art_basic;
            s.prefs.real_time_drawing = realtime;
            s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
            let a = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 300, "y2": 100})).unwrap()["id"].as_u64().unwrap());
            let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
            s.execute("stroke.set", &json!({"ids": [a.0], "weight": 20})).unwrap();
            s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
            s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
            assert!((s.paint.stroke_width - 20.0).abs() < 1e-9, "new_art_basic={new_art_basic}: A's stroke weight loaded");

            s.select_tool("width", v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 220.0), v).unwrap();
            s.execute("command.batch", &json!({"commands": []})).unwrap();
            assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
            assert!(
                (s.paint.stroke_width - 10.0).abs() < 1e-9,
                "new_art_basic={new_art_basic} realtime={realtime}: settled commit must load B's stroke width, got {}",
                s.paint.stroke_width
            );

            // Follow-up command without `ids` acts on B both live and on journal replay.
            s.execute("stroke.set", &json!({"weight": 14})).unwrap();
            assert!((s.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().width - 14.0).abs() < 1e-9);
            assert!((s.doc().unwrap().doc.node(a).unwrap().appearance.stroke().unwrap().width - 20.0).abs() < 1e-9);

            let mut replayed = Session::new();
            replayed.prefs.new_art_basic = new_art_basic;
            for (cmd, params) in &s.journal {
                replayed.replay(cmd, params).unwrap();
            }
            assert_eq!(replayed.doc().unwrap().selection.objects, vec![b]);
            assert!((replayed.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().width - 14.0).abs() < 1e-9);
            assert!((replayed.doc().unwrap().doc.node(a).unwrap().appearance.stroke().unwrap().width - 20.0).abs() < 1e-9);
        }
    }
}

#[test]
fn width_tool_select_on_commit_tracks_surviving_width_preview() {
    let v = ViewInfo::default();
    // 1. Replacing a Width drag preview with another preview via public Session API discards the
    //    Width owner selection so committing keeps `a` selected.
    let (mut s, a, _) = circle();
    let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.select_tool("width", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 220.0), v).unwrap();
    s.begin_interaction("Stroke").unwrap();
    s.preview("stroke.set", &json!({"weight": 30})).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert!((s.doc().unwrap().doc.node(a).unwrap().appearance.stroke().unwrap().width - 30.0).abs() < 1e-9);
    assert!(s.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().profile.is_none());

    // 2. Reapplying the same Width preview after an outside command preserves owner selection.
    let (mut s, a, _) = circle();
    let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
    let c = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 350, "x2": 300, "y2": 350})).unwrap()["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.select_tool("width", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 220.0), v).unwrap();
    // Run an outside command on `c` while the drag is open (triggers `put_back_interaction` -> `preview_again`).
    s.execute("object.move", &json!({"ids": [c.0], "dx": 10, "dy": 0})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 220.0), v).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![b]);
    assert!(s.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().profile.is_some());

    // 3. After an external preview replacement disarms `select_on_commit`, resuming the Width drag
    //    (both normal width drag and closed-path start-handle drag) re-arms and selects the owner.
    for realtime in [true, false] {
        let (mut s, a, _) = circle();
        s.prefs.real_time_drawing = realtime;
        let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
        s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.select_tool("width", v).unwrap();

        s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 215.0), v).unwrap();
        s.begin_interaction("Stroke").unwrap();
        s.preview("stroke.set", &json!({"weight": 30})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 225.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 225.0), v).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![b], "realtime={realtime}: resumed width drag selects `b`");
        assert!(s.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().profile.is_some());

        let (mut s, closed_id, (ux, uy)) = circle();
        s.prefs.real_time_drawing = realtime;
        s.execute("stroke.set", &json!({"ids": [closed_id.0], "profile": "lens"})).unwrap();
        let other = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 80, "y2": 10})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
        s.select_tool("width", v).unwrap();
        let start = s.doc().unwrap().doc.node(closed_id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
        s.pointer(&PointerEvent::new(PointerKind::Move, start.x, start.y), v).unwrap();
        let hx = start.x + 14.0 * ux;
        let hy = start.y + 14.0 * uy;
        s.pointer(&PointerEvent::new(PointerKind::Down, hx, hy), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0 - 100.0 * uy, 200.0 + 100.0 * ux), v).unwrap();
        s.begin_interaction("Stroke").unwrap();
        s.preview("stroke.set", &json!({"weight": 30})).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0 - 100.0 * ux, 200.0 - 100.0 * uy), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, 200.0 - 100.0 * ux, 200.0 - 100.0 * uy), v).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![closed_id], "realtime={realtime}: resumed start-handle drag selects `closed_id`");
        assert!(s.doc().unwrap().doc.node(closed_id).unwrap().appearance.stroke().unwrap().profile_start_norm() > 0.0);
    }

    // 4. With Real-time Drawing off, a direct `Exec` inside the interaction discards the queued
    //    Width preview and disarms `select_on_commit` so committing does not select untouched `b`.
    let (mut s, a, _) = circle();
    s.prefs.real_time_drawing = false;
    let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
    let c = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 350, "x2": 300, "y2": 350})).unwrap()["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.select_tool("width", v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 220.0), v).unwrap();
    s.apply_actions(vec![
        vectorcraft_tools::Action::Exec("stroke.set".into(), json!({"ids": [c.0], "weight": 25})),
        vectorcraft_tools::Action::Commit,
    ])
    .unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert!(s.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().profile.is_none());

    // 5. With Real-time Drawing on, a no-op start-point preview disarms `select_on_commit`, so an
    //    appended direct edit on another object in the same interaction keeps `a` selected.
    let (mut s, closed_id, (ux, uy)) = circle();
    s.execute("stroke.set", &json!({"ids": [closed_id.0], "profile": "lens"})).unwrap();
    let other = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 80, "y2": 10})).unwrap()["id"].as_u64().unwrap());
    let third = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 450, "x2": 80, "y2": 450})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.select_tool("width", v).unwrap();
    let start = s.doc().unwrap().doc.node(closed_id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
    s.pointer(&PointerEvent::new(PointerKind::Move, start.x, start.y), v).unwrap();
    let hx = start.x + 14.0 * ux;
    let hy = start.y + 14.0 * uy;
    s.pointer(&PointerEvent::new(PointerKind::Down, hx, hy), v).unwrap();
    s.apply_actions(vec![
        vectorcraft_tools::Action::Preview("stroke.widthProfile.setStart".into(), json!({"id": closed_id.0, "start": 0.0})),
        vectorcraft_tools::Action::Exec("stroke.set".into(), json!({"ids": [third.0], "weight": 25})),
        vectorcraft_tools::Action::Commit,
    ])
    .unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![other]);

    // 6. `Action::SelectIfEdited` ignores tab switches (`document.activate`) that change active tab without editing.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    let first_tab_obj = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 80, "y2": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    s.apply_actions(vec![
        vectorcraft_tools::Action::Exec("document.activate".into(), json!({"index": 0})),
        vectorcraft_tools::Action::SelectIfEdited(first_tab_obj),
    ])
    .unwrap();
    assert!(s.doc().unwrap().selection.objects.is_empty());
}
