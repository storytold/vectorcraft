//! The Width tool on compound paths: the stroke is the compound's, so its members are edited
//! through it, by the tool and by the width point commands given a member.

use serde_json::json;
use vectorcraft_doc::WidthProfile;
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
    s.execute("brush.apply", &json!({"ids": [c.0], "name": "Bristle Round"})).unwrap();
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

/// A drag of the Width tool on a stroke with a Calligraphic brush widens what the brush draws there,
/// with the brush and the path kept, as one undo step; the brush's own size can be taken back.
#[test]
fn the_width_tool_widens_a_calligraphic_stroke() {
    let (mut s, c, _) = compound();
    s.execute("brush.apply", &json!({"ids": [c.0], "name": "3 pt. Round"})).unwrap();
    // How tall the upper line's brush art is.
    let height = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let st = doc.node(c).unwrap().appearance.stroke().unwrap();
        let brush = vectorcraft_brush::find(doc, st.brush.as_deref().unwrap()).unwrap();
        let line = craft_geom::shapes::line((100.0, 200.0).into(), (300.0, 200.0).into()).to_bezpath();
        vectorcraft_brush::stroke_pieces(doc, &brush, &line, st)[0].geometric_bounds().unwrap().height()
    };
    let (plain, path) = (height(&s), s.doc().unwrap().doc.node(c).unwrap().kind.clone());
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    for (k, y) in [(PointerKind::Down, 201.0), (PointerKind::Drag, 210.0), (PointerKind::Drag, 220.0), (PointerKind::Up, 220.0)] {
        s.pointer(&PointerEvent::new(k, 200.0, y), v).unwrap();
    }
    let widened = height(&s);
    assert!(widened > 1.5 * plain, "{widened} from {plain}");
    let node = s.doc().unwrap().doc.node(c).unwrap();
    assert_eq!(node.appearance.stroke().unwrap().brush.as_deref(), Some("3 pt. Round"));
    assert_eq!(node.kind, path, "the path stays as it was");
    s.execute("brush.objectOptions", &json!({"ids": [c.0], "useWidthProfile": false})).unwrap();
    assert_eq!(height(&s), plain, "the brush's own size again");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(height(&s), widened);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((height(&s), profile(&s, c)), (plain, None), "one undo step takes the drag back");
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

#[test]
fn pressing_alt_during_a_width_point_drag_commits_one_copy_undo_step() {
    let v = ViewInfo::default();
    let (none, alt) = (vectorcraft_tools::Mods::default(), vectorcraft_tools::Mods { alt: true, ..Default::default() });
    for realtime in [true, false] {
        let mut s = Session::new();
        s.prefs.real_time_drawing = realtime;
        s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
        let line = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 400, "x2": 300, "y2": 400})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [line.0]})).unwrap();
        s.execute("stroke.set", &json!({"weight": 10})).unwrap();
        s.execute("stroke.widthPoint.set", &json!({"id": line.0, "t": 0.5, "left": 10, "right": 10})).unwrap();
        s.select_tool("width", v).unwrap();
        let before = profile(&s, line).unwrap();
        let undo_before = s.doc().unwrap().history.undo.len();

        for (k, x, mods) in
            [(PointerKind::Down, 200.0, none), (PointerKind::Drag, 220.0, none), (PointerKind::Drag, 240.0, alt), (PointerKind::Up, 240.0, alt)]
        {
            s.pointer(&PointerEvent::new(k, x, 400.0).with_mods(mods), v).unwrap();
        }

        let after = profile(&s, line).unwrap();
        assert_eq!(after.len(), before.len() + 1, "realtime={realtime}: one point added");
        assert!(after.iter().any(|q| (q.0 - 0.5).abs() < 1e-3), "realtime={realtime}: original point stays in place");
        assert!(after.iter().any(|q| (q.0 - 0.7).abs() < 1e-3), "realtime={realtime}: the copy lands at the last sample: {after:?}");
        let undo = &s.doc().unwrap().history.undo;
        assert_eq!(undo.len(), undo_before + 1, "realtime={realtime}: one undo step");
        assert_eq!(undo.last().unwrap().label, "Copy Width Point", "realtime={realtime}");
    }
}

/// The first width point dragged out on a smooth closed path shows with the one half a turn away
/// that keeps the stroke's weight: the points at the path's start and end show no handle. Undo
/// removes them all. An open path still shows its two ends.
#[test]
fn the_first_width_point_on_a_closed_path_shows_with_its_opposite() {
    let (mut s, id, (ux, uy)) = circle();
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    // A quarter turn from the start, dragged 20 pt outward.
    let (ox, oy) = (-uy, ux);
    drag(&mut s, v, (200.0 + 101.0 * ox, 200.0 + 101.0 * oy), (20.0 * ox, 20.0 * oy));
    let p = profile(&s, id).expect("the drag made a profile");
    assert_eq!(p.len(), 4, "{p:?}");
    assert!(WidthProfile::has_smooth_seam(&p), "{p:?}");
    assert_eq!(diamonds(&mut s, v), 2, "the placed point and its opposite show");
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
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [0.25, 2, 2], [1, 1, 1]]})).unwrap();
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
            s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [1, 1, 1]]})).unwrap();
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

/// The first width point on a closed path that starts smoothly keeps the stroke's weight half a
/// turn away, wherever it is, and the width runs on across the start: neither the start nor the
/// end is a point of its own. One undo removes it all.
#[test]
fn the_first_width_point_runs_round_a_smooth_closed_path() {
    for (t, at, opposite) in [(0.25, 0.25, 0.75), (0.9, 0.9, 0.4), (0.0, 1e-4, 0.5), (1.0, 1e-4, 0.5), (0.5, 0.5, 1e-4)] {
        let (mut s, id, _) = circle();
        let undo = s.doc().unwrap().history.undo.len();
        let set = s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": t, "left": 40, "right": 30})).unwrap();
        let p = profile(&s, id).unwrap();
        assert_eq!(p.len(), 4, "{p:?}");
        let has = |t: f64, l: f64, r: f64| p[1..3].iter().any(|q| (q.0 - t).abs() < 1e-9 && (q.1, q.2) == (l, r));
        assert!(has(at, 4.0, 3.0) && has(opposite, 1.0, 1.0), "{t}: {p:?}");
        assert!(WidthProfile::has_smooth_seam(&p), "{t}: {p:?}");
        let i = set["index"].as_u64().unwrap() as usize;
        assert!((p[i].0 - at).abs() < 1e-9, "{t}: index {i} of {p:?}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(profile(&s, id), None);
    }
}

/// Every later edit of such a profile keeps the width running on across the start: a second point,
/// a point moved onto the start, a copy, a deletion. With only points at the stroke's weight left,
/// the stroke is uniform.
#[test]
fn later_width_edits_keep_the_start_smooth() {
    let (mut s, id, _) = circle();
    let smooth = |s: &Session, len: usize| {
        let p = profile(s, id).unwrap();
        assert!(p.len() == len && WidthProfile::has_smooth_seam(&p), "{p:?}");
    };
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.25, "left": 40, "right": 40})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.9, "left": 20, "right": 5})).unwrap();
    smooth(&s, 5);
    s.execute("stroke.widthPoint.copy", &json!({"id": id.0, "index": 1, "t": 1.0})).unwrap();
    smooth(&s, 6);
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "index": 1, "t": 0.3, "left": 40, "right": 40})).unwrap();
    smooth(&s, 6);
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "index": 1, "t": 0.0, "left": 40, "right": 40})).unwrap();
    smooth(&s, 6);
    // From the narrow point at 0.9, the last before the end.
    s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "index": 4})).unwrap();
    smooth(&s, 5);
    // Only the point at the stroke's weight left, or none at all.
    for indices in [vec![1, 2], vec![1, 2, 3]] {
        s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "indices": indices})).unwrap();
        assert_eq!(profile(&s, id), None, "{indices:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        smooth(&s, 5);
    }
}

#[test]
fn setting_or_removing_a_smooth_seam_by_index_resets_both_points() {
    for remove in [false, true] {
        let (mut s, id, _) = circle();
        s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.25, "left": 40, "right": 40})).unwrap();
        s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.75, "left": 20, "right": 20})).unwrap();
        let before = profile(&s, id).unwrap();
        assert!(WidthProfile::has_smooth_seam(&before), "{before:?}");
        assert_eq!(before, vec![(0.0, 3.0, 3.0), (0.25, 4.0, 4.0), (0.75, 2.0, 2.0), (1.0, 3.0, 3.0)]);

        let factor = if remove {
            s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "index": 0})).unwrap();
            1.0
        } else {
            s.execute("stroke.widthPoint.set", &json!({"id": id.0, "index": 0, "t": 0.0, "left": 50, "right": 50})).unwrap();
            5.0
        };
        let after = profile(&s, id).unwrap();
        assert_eq!(after, vec![(0.0, factor, factor), (0.25, 4.0, 4.0), (0.75, 2.0, 2.0), (1.0, factor, factor)]);
        assert!(!WidthProfile::has_smooth_seam(&after), "{after:?}");
    }
}

/// Moving a seam point to another place by its index leaves the other seam point's place and widths
/// as they are when the two matched, whether or not the seam was smooth. With different widths the
/// other one is an adjoining point like any other.
#[test]
fn moving_a_seam_point_by_index_leaves_the_other_one_alone() {
    let (mut s, id, _) = circle();
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [1, 2, 2]]})).unwrap();
    let moved = json!({"id": id.0, "index": 0, "t": 0.5, "left": 20, "right": 20, "adjustAdjoining": true});
    s.execute("stroke.widthPoint.set", &moved).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.5, 2.0, 2.0), (1.0, 4.0, 4.0)]);

    let smooth = json!([[0, 3, 3], [0.25, 4, 4], [0.75, 2, 2], [1, 3, 3]]);
    let matched = json!([[0, 1, 1], [0.25, 4, 4], [0.75, 2, 2], [1, 1, 1]]);
    for (points, end) in [(smooth, 3.0), (matched, 1.0)] {
        for adjust in [false, true] {
            let (mut s, id, _) = circle();
            s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": points})).unwrap();
            let before = profile(&s, id).unwrap();
            assert_eq!(WidthProfile::has_smooth_seam(&before), end == 3.0, "{before:?}");
            let moved = json!({"id": id.0, "index": 0, "t": 0.5, "left": 50, "right": 50, "adjustAdjoining": adjust});
            s.execute("stroke.widthPoint.set", &moved).unwrap();
            let after = profile(&s, id).unwrap();
            assert_eq!(after.len(), 4, "{after:?}");
            assert_eq!((after[1], after[3]), ((0.5, 5.0, 5.0), (1.0, end, end)), "adjust={adjust}");
        }
    }
}

#[test]
fn removing_one_of_two_interior_points_keeps_the_other_editable() {
    let (mut s, id, _) = circle();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.25, "left": 40, "right": 40})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.75, "left": 10, "right": 10})).unwrap();
    let before = profile(&s, id).unwrap();
    assert!(WidthProfile::has_smooth_seam(&before), "{before:?}");
    assert_eq!(before, vec![(0.0, 2.5, 2.5), (0.25, 4.0, 4.0), (0.75, 1.0, 1.0), (1.0, 2.5, 2.5)]);

    s.execute("stroke.widthPoint.remove", &json!({"id": id.0, "index": 2})).unwrap();
    let after = profile(&s, id).unwrap();
    assert_eq!(after, vec![(0.0, 4.0, 4.0), (0.25, 4.0, 4.0), (1.0, 4.0, 4.0)]);
    assert!(WidthProfile::has_smooth_seam(&after), "{after:?}");

    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "index": 1, "t": 0.25, "left": 30, "right": 30})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 3.0, 3.0), (0.25, 3.0, 3.0), (1.0, 3.0, 3.0)]);
}

/// `adjustAdjoining` looks for the nearest points round the loop past a smooth start, a point that
/// is nearest on both sides once.
#[test]
fn adjoining_points_are_found_round_a_smooth_start() {
    let (mut s, id, _) = circle();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.2, "left": 20, "right": 20, "adjustAdjoining": true})).unwrap();
    let widths = |s: &Session| profile(s, id).unwrap()[1..].iter().map(|q| q.1).collect::<Vec<_>>();
    assert_eq!(widths(&s)[..2], [2.0, 2.0], "the opposite point is next on both sides");
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.4, "left": 10, "right": 10})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "index": 3, "t": 0.7, "left": 40, "right": 40, "adjustAdjoining": true})).unwrap();
    assert_eq!(widths(&s)[..3], [4.0, 2.0, 4.0], "0.2 is next after 0.7, past the start");
    // The halves of a discontinuous point: 0.2 steps from 4 to 2, its incoming half next to 0.7.
    s.execute("stroke.widthPoint.copy", &json!({"id": id.0, "index": 2, "t": 0.2})).unwrap();
    assert_eq!(widths(&s)[..4], [4.0, 2.0, 2.0, 4.0]);
    let both =
        json!({"id": id.0, "index": 1, "t": 0.2, "left": 20, "right": 20, "outIndex": 2, "outLeft": 20, "outRight": 20, "adjustAdjoining": true});
    s.execute("stroke.widthPoint.set", &both).unwrap();
    assert_eq!(widths(&s)[..4], [2.0, 2.0, 2.0, 2.0], "0.7 halves with the incoming half, past the start");
    // A discontinuous point nearer the start than a new point can be keeps its place.
    let seam = WidthProfile { points: vec![(0.0, 1.0, 1.0), (5e-5, 2.0, 2.0), (5e-5, 1.0, 1.0), (0.5, 1.0, 1.0), (1.0, 1.0, 1.0)] };
    let mut points = seam.points;
    WidthProfile::snap_seam(&mut points);
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": points})).unwrap();
    let both = json!({"id": id.0, "index": 1, "t": 5e-5, "left": 30, "right": 30, "outIndex": 2, "outLeft": 20, "outRight": 20});
    s.execute("stroke.widthPoint.set", &both).unwrap();
    assert_eq!(profile(&s, id).unwrap()[1..3], [(5e-5, 3.0, 3.0), (5e-5, 2.0, 2.0)]);
}

#[test]
fn discontinuous_point_adjusts_a_shared_neighbor_once() {
    for incoming in [10.0, 20.0, 30.0] {
        let (mut s, id, _) = circle();
        let mut points = vec![(0.0, 1.0, 1.0), (0.2, 1.0, 1.0), (0.2, 2.0, 2.0), (0.7, 1.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": points})).unwrap();
        let both = json!({
            "id": id.0, "index": 1, "t": 0.2, "left": incoming, "right": incoming,
            "outIndex": 2, "outLeft": 40, "outRight": 40, "adjustAdjoining": true
        });
        s.execute("stroke.widthPoint.set", &both).unwrap();
        let after = profile(&s, id).unwrap();
        let factor = incoming / 10.0;
        let neighbor = if incoming == 10.0 { 2.0 } else { factor };
        assert_eq!(after[1..4], [(0.2, factor, factor), (0.2, 4.0, 4.0), (0.7, neighbor, neighbor)]);
        assert!(WidthProfile::has_smooth_seam(&after));
    }
}

#[test]
fn collapsing_a_discontinuous_point_adjusts_a_shared_neighbor_once() {
    for (single, factor) in [("incoming", 3.0), ("outgoing", 4.0)] {
        let (mut s, id, _) = circle();
        let mut points = vec![(0.0, 1.0, 1.0), (0.2, 1.0, 1.0), (0.2, 2.0, 2.0), (0.7, 1.0, 1.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": points})).unwrap();
        let both = json!({
            "id": id.0, "index": 1, "t": 0.2, "left": 30, "right": 30,
            "outIndex": 2, "outLeft": 40, "outRight": 40, "adjustAdjoining": true, "single": single
        });
        s.execute("stroke.widthPoint.set", &both).unwrap();
        let after = profile(&s, id).unwrap();
        assert_eq!(after.len(), 4);
        // Both halves take the kept width, and the shared neighbor scales with the changed incoming half once.
        assert_eq!(after[1..3], [(0.2, factor, factor), (0.7, factor, factor)], "{single}: {after:?}");
        assert!(WidthProfile::has_smooth_seam(&after));
    }
}

/// A closed path that starts at a corner, and a profile whose ends were set before, keep their
/// widths at the start when a width point is added.
#[test]
fn corner_starts_and_set_ends_keep_their_width_at_the_start() {
    let (mut s, id, _) = circle();
    let square = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"ids": [square.0], "weight": 20})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": square.0, "t": 0.25, "left": 20, "right": 20})).unwrap();
    assert_eq!(profile(&s, square).unwrap(), vec![(0.0, 1.0, 1.0), (0.25, 2.0, 2.0), (1.0, 1.0, 1.0)]);
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [0.5, 2, 2], [1, 1, 1]]})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.75, "left": 30, "right": 30})).unwrap();
    assert_eq!(profile(&s, id).unwrap(), vec![(0.0, 1.0, 1.0), (0.5, 2.0, 2.0), (0.75, 3.0, 3.0), (1.0, 1.0, 1.0)]);
}

/// Width points at the stroke's own weight on a path that starts at a corner don't make the width
/// run on across the start: a later edit, copy or deletion leaves the width there as it is. On a
/// circle it still runs on.
#[test]
fn even_widths_follow_the_paths_own_start() {
    let (mut s, round, _) = circle();
    let square = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"ids": [square.0], "weight": 20})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": square.0, "t": 0.25, "left": 10, "right": 10})).unwrap();
    s.execute("stroke.widthPoint.set", &json!({"id": square.0, "t": 0.25, "index": 1, "left": 20, "right": 20})).unwrap();
    assert_eq!(profile(&s, square).unwrap(), vec![(0.0, 1.0, 1.0), (0.25, 2.0, 2.0), (1.0, 1.0, 1.0)]);

    let even = json!([[0, 1, 1], [0.25, 1, 1], [1, 1, 1]]);
    s.execute("stroke.widthProfile.set", &json!({"ids": [square.0, round.0], "points": even})).unwrap();
    s.execute("stroke.widthPoint.copy", &json!({"id": square.0, "index": 1, "t": 0})).unwrap();
    assert_eq!(profile(&s, square).unwrap().iter().map(|q| q.0).collect::<Vec<_>>(), [0.0, 0.0, 0.25, 1.0]);
    s.execute("stroke.widthProfile.set", &json!({"ids": [square.0], "points": even})).unwrap();
    s.execute("stroke.widthPoint.remove", &json!({"id": square.0, "index": 1})).unwrap();
    assert_eq!(profile(&s, square), None, "only the stroke's own weight is left");

    s.execute("stroke.widthPoint.set", &json!({"id": round.0, "t": 0.25, "index": 1, "left": 20, "right": 20})).unwrap();
    assert!(WidthProfile::has_smooth_seam(&profile(&s, round).unwrap()));
}

/// A width point dragged out at the very start of a circle with the Width tool is drawn and
/// selected as a point of its own: it shows a handle there, and Delete removes it.
#[test]
fn a_width_point_at_the_start_keeps_its_handle() {
    let (mut s, id, (ux, uy)) = circle();
    let v = ViewInfo::default();
    s.select_tool("width", v).unwrap();
    drag(&mut s, v, (200.0 + 101.0 * ux, 200.0 + 101.0 * uy), (20.0 * ux, 20.0 * uy));
    let p = profile(&s, id).expect("the drag made a profile");
    assert!(p.len() == 4 && WidthProfile::has_smooth_seam(&p), "{p:?}");
    assert_eq!(diamonds(&mut s, v), 2);
    s.tool_key(vectorcraft_tools::ToolKey::Delete, Default::default(), v).unwrap();
    assert_eq!(profile(&s, id), None);
}

/// A width point moved, copied, added or dragged onto one nearer the start than a new point can be
/// lands exactly on it: a move, a copy and a drag make a discontinuous point there, and a new point
/// replaces it.
#[test]
fn a_width_point_lands_on_one_next_to_a_smooth_start() {
    let v = ViewInfo::default();
    let near = || {
        let (mut s, id, u) = circle();
        let mut points = vec![(0.0, 1.0, 1.0), (5e-5, 2.0, 2.0), (0.25, 1.0, 1.0), (0.5, 3.0, 3.0), (1.0, 1.0, 1.0)];
        WidthProfile::snap_seam(&mut points);
        s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": points})).unwrap();
        (s, id, u)
    };
    let check = |s: &Session, id: NodeId, want: &[(f64, f64, f64)], how: &str| {
        let p = profile(s, id).unwrap();
        assert_eq!(p[1..p.len() - 1], *want, "{how}");
        assert!(WidthProfile::has_smooth_seam(&p), "{how}: {p:?}");
    };
    let moved = [(5e-5, 2.0, 2.0), (5e-5, 3.0, 3.0), (0.25, 1.0, 1.0)];

    let (mut s, id, _) = near();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "index": 3, "t": 5e-5, "left": 30, "right": 30})).unwrap();
    check(&s, id, &moved, "set");
    let (mut s, id, _) = near();
    s.execute("stroke.widthPoint.copy", &json!({"id": id.0, "index": 3, "t": 5e-5})).unwrap();
    check(&s, id, &[moved[0], moved[1], moved[2], (0.5, 3.0, 3.0)], "copy");
    let (mut s, id, _) = near();
    s.execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 5e-5, "left": 40, "right": 40})).unwrap();
    check(&s, id, &[(5e-5, 4.0, 4.0), (0.25, 1.0, 1.0), (0.5, 3.0, 3.0)], "add");
    // From half a turn away, by its center.
    let (mut s, id, (ux, uy)) = near();
    s.select_tool("width", v).unwrap();
    drag(&mut s, v, (200.0 - 100.0 * ux, 200.0 - 100.0 * uy), (200.0 * ux, 200.0 * uy));
    check(&s, id, &moved, "drag");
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

/// An overflowing adjoining adjustment across a smooth seam leaves the document and undo history unchanged.
#[test]
fn overflowing_smooth_seam_adjustment_leaves_the_stroke_unchanged() {
    let (mut s, id, _) = circle();
    let mut points = vec![(0.0, 1.0, 1.0), (0.25, 1.0, 1.0), (0.75, 1e305, 1e305), (1.0, 1.0, 1.0)];
    WidthProfile::snap_seam(&mut points);
    assert!(points.iter().all(|p| p.1.is_finite() && p.2.is_finite()));
    assert!(WidthProfile::has_smooth_seam(&points));
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": points})).unwrap();
    assert!(WidthProfile::has_smooth_seam(&profile(&s, id).unwrap()));
    let before = s.doc().unwrap().doc.clone();
    let undo = s.doc().unwrap().history.undo.len();
    let err = s
        .execute("stroke.widthPoint.set", &json!({"id": id.0, "t": 0.25, "index": 1, "left": 100000, "right": 100000, "adjustAdjoining": true}))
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

/// The centers of the start arrows the active tool draws.
fn start_arrows(s: &mut Session, v: ViewInfo) -> Vec<(f64, f64)> {
    s.overlays(v)
        .iter()
        .filter_map(|o| match o {
            vectorcraft_tools::Overlay::Highlight { quad: [tip, b1, b2, _], .. } => {
                Some(((tip.x * 2.0 + b1.x + b2.x) / 4.0, (tip.y * 2.0 + b1.y + b2.y) / 4.0))
            }
            _ => None,
        })
        .collect()
}

/// Selection & Anchor Display › Show a Start Arrow with the Width Tool is off by default: the Width
/// tool draws no start arrow, and a drag where it would be edits a width point, as a drag elsewhere
/// on the stroke does, and leaves the start. On, the drag moves the start in one undo step.
#[test]
fn the_start_arrow_shows_and_drags_only_with_its_preference() {
    let v = ViewInfo::default();
    let lens = |on: bool| {
        let (mut s, id, _) = circle();
        s.execute("stroke.set", &json!({"ids": [id.0], "profile": "lens"})).unwrap();
        if on {
            s.execute("prefs.set", &json!({"key": "widthToolStartArrow", "value": true})).unwrap();
        }
        s.select_tool("width", v).unwrap();
        (s, id)
    };
    let shown = start_arrows(&mut lens(true).0, v);
    let [(x, y)] = shown[..] else { panic!("one closed subpath shows one arrow: {shown:?}") };
    // The path's start moves by the drag: from its place to a quarter turn round the circle.
    let (_, _, (ux, uy)) = circle();
    let quarter = (100.0 * (-uy - ux), 100.0 * (ux - uy));

    for on in [false, true] {
        let (mut s, id) = lens(on);
        assert_eq!(start_arrows(&mut s, v).is_empty(), !on);
        // A double-click there opens Width Point Edit for the stroke, unless the arrow takes it.
        let requests = s.pointer(&PointerEvent::new(PointerKind::DoubleClick, x, y), v).unwrap();
        let opens = requests.iter().any(|r| matches!(r, UiRequest::Dialog(name, _) if name == "widthPoint"));
        assert_eq!(opens, !on, "preference {on}: {requests:?}");
        let (steps, points) = (s.doc().unwrap().history.undo.len(), profile(&s, id));
        drag(&mut s, v, (x, y), quarter);
        let start = s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().profile_start_norm();
        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "preference {on}");
        assert_eq!(profile(&s, id) == points, on, "the width points change only without the arrow");
        if on {
            assert!((start - 0.25).abs() < 0.01 || (start - 0.75).abs() < 0.01, "a quarter of the path: {start}");
        } else {
            assert_eq!(start, 0.0);
        }
    }
}

/// A start already set draws the same with the start arrow's preference off and on, and the Width
/// tool shows the width points in the same places.
#[test]
fn a_set_start_draws_the_same_without_the_start_arrow() {
    let v = ViewInfo::default();
    let (mut s, id, _) = circle();
    s.execute("stroke.widthProfile.set", &json!({"ids": [id.0], "points": [[0, 1, 1], [0.5, 2, 2], [1, 1, 1]]})).unwrap();
    s.select_tool("width", v).unwrap();
    let pixels = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        vectorcraft_render::Renderer::new().render(doc, 500, 500, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    // The width points show while the pointer is over the stroke.
    let width_handles = |s: &mut Session| -> Vec<craft_geom::Point> {
        s.pointer(&PointerEvent::new(PointerKind::Move, 200.0, 100.0), v).unwrap();
        let overlays = s.overlays(v).into_iter();
        let handles = overlays.filter_map(|o| if let vectorcraft_tools::Overlay::Handle { p, .. } = o { Some(p) } else { None });
        handles.collect()
    };
    let unturned = pixels(&s);
    s.execute("stroke.widthProfile.setStart", &json!({"id": id.0, "start": 0.25})).unwrap();
    assert!(!s.prefs.width_tool_start_arrow);
    let (art, handles) = (pixels(&s), width_handles(&mut s));
    assert!(art != unturned, "the start turns the profile with the arrow off");
    assert!(!handles.is_empty());
    s.execute("prefs.set", &json!({"key": "widthToolStartArrow", "value": true})).unwrap();
    assert!(art == pixels(&s), "the art stays the same");
    assert_eq!(handles, width_handles(&mut s));
}

#[test]
fn select_width_edited_paths_preference_defaults_off_and_selects_when_enabled() {
    let v = ViewInfo::default();
    let alt_shift = vectorcraft_tools::Mods { alt: true, shift: true, ..Default::default() };

    // Default (off): dragging, Alt+Shift+Click, start-handle drag, and Delete keep the prior selection.
    let (mut s, a, (ux, uy)) = circle();
    assert!(!s.prefs.select_width_edited_paths);
    let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 400, "x2": 300, "y2": 400})).unwrap()["id"].as_u64().unwrap());
    s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.select_tool("width", v).unwrap();
    drag(&mut s, v, (200.0, 400.5), (0.0, 20.0));
    assert_eq!(s.doc().unwrap().selection.objects, vec![a], "pref off: drag keeps `a` selected");
    s.tool_key(vectorcraft_tools::ToolKey::Delete, Default::default(), v).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a], "pref off: Delete keeps `a` selected");
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 400.5).with_mods(alt_shift), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 400.5).with_mods(alt_shift), v).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![a], "pref off: Alt+Shift+Click keeps `a` selected");

    // Enabled (`prefs.set selectWidthEditedPaths = true`): modifying edits select the unselected path
    // in the same undo step across both real-time and deferred drawing.
    for realtime in [true, false] {
        let (mut s, a, _) = circle();
        s.prefs.real_time_drawing = realtime;
        s.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
        let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 400, "x2": 300, "y2": 400})).unwrap()["id"].as_u64().unwrap());
        s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.select_tool("width", v).unwrap();

        // Plain non-modifying click on `b` keeps `a` selected.
        for k in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(k, 200.0, 400.5), v).unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.objects, vec![a]);

        // Dragging on `b` and canceling with Escape restores `a` and adds no undo step.
        let undo_before = s.doc().unwrap().history.undo.len();
        s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 400.5), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 420.0), v).unwrap();
        s.tool_key(vectorcraft_tools::ToolKey::Escape, Default::default(), v).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);

        // Dragging out a width point on `b` commits in one undo step and selects `b`; Undo puts
        // both the stroke and `a` back, Redo puts both the stroke and `b` back.
        drag(&mut s, v, (200.0, 400.5), (0.0, 20.0));
        assert_eq!(s.doc().unwrap().selection.objects, vec![b], "realtime={realtime}: drag selects `b`");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![a], "realtime={realtime}: undo restores `a`");
        assert!(profile(&s, b).is_none());
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![b], "realtime={realtime}: redo restores `b`");
        assert!(profile(&s, b).is_some());

        // Alt+Shift+Click on unselected `a` adds a marker and selects `a`.
        let (ox, oy) = (-uy, ux);
        let px = 200.0 + 100.0 * ox;
        let py = 200.0 + 100.0 * oy;
        s.pointer(&PointerEvent::new(PointerKind::Down, px, py).with_mods(alt_shift), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, px, py).with_mods(alt_shift), v).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![a], "realtime={realtime}: Alt+Shift+Click selects `a`");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 2);
    }
}

#[test]
fn width_tool_delete_selects_unselected_path_when_preference_is_on() {
    let v = ViewInfo::default();
    for key in [vectorcraft_tools::ToolKey::Delete, vectorcraft_tools::ToolKey::Backspace] {
        let (mut s, a, _) = circle();
        s.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
        let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
        s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
        s.execute("stroke.widthProfile.set", &json!({"ids": [b.0], "points": [[0.0, 1.0, 1.0], [0.5, 2.0, 2.0], [1.0, 1.0, 1.0]]})).unwrap();
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.select_tool("width", v).unwrap();

        // Click the interior width point on unselected `b` (does not change selection yet), then delete it.
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, 200.0, 200.0), v).unwrap();
        }
        assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
        let undo_before = s.doc().unwrap().history.undo.len();
        s.tool_key(key, Default::default(), v).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![b], "{key:?} removing width point on unselected `b` selects `b`");
        assert_eq!(profile(&s, b).unwrap().len(), 2);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1);
        // One undo restores both the removed width point and `a`'s selection.
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
        assert_eq!(profile(&s, b).unwrap().len(), 3);
    }

    // Deleting a matched seam point already at (1.0, 1.0) with another interior point makes no edit
    // -> keeps prior selection and adds no undo step.
    let (mut s, closed_id, _) = circle();
    s.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
    s.execute("stroke.widthProfile.set", &json!({"ids": [closed_id.0], "points": [[0.0, 1.0, 1.0], [0.5, 2.0, 2.0], [1.0, 1.0, 1.0]]})).unwrap();
    let other = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 80, "y2": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.select_tool("width", v).unwrap();
    let seam = s.doc().unwrap().doc.node(closed_id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, seam.x, seam.y), v).unwrap();
    }
    let undo_before = s.doc().unwrap().history.undo.len();
    s.tool_key(vectorcraft_tools::ToolKey::Delete, Default::default(), v).unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![other]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
}

#[test]
fn width_tool_select_switch_handles_edge_cases_ancestors_and_settlement() {
    let alt = vectorcraft_tools::Mods { alt: true, ..Default::default() };
    let alt_shift = vectorcraft_tools::Mods { alt: true, shift: true, ..Default::default() };
    let v = ViewInfo::default();

    // Non-boolean `select` parameter is rejected on all five width commands.
    let (mut s, cid, _) = circle();
    s.execute("stroke.set", &json!({"ids": [cid.0], "profile": "lens"})).unwrap();
    assert!(s.execute("stroke.widthPoint.set", &json!({"id": cid.0, "t": 0.5, "left": 5, "right": 5, "select": "yes"})).is_err());
    assert!(s.execute("stroke.widthPoint.copy", &json!({"id": cid.0, "index": 1, "t": 0.6, "select": "yes"})).is_err());
    assert!(s.execute("stroke.widthPoint.remove", &json!({"id": cid.0, "index": 1, "select": "yes"})).is_err());
    assert!(s.execute("stroke.widthProfile.set", &json!({"ids": [cid.0], "points": null, "select": "yes"})).is_err());
    assert!(s.execute("stroke.widthProfile.setStart", &json!({"id": cid.0, "start": 0.25, "select": "yes"})).is_err());

    // Ancestor group coverage: editing a member of an already-selected group keeps the group selected;
    // editing an unselected compound path selects the compound owner.
    let mut sg = Session::new();
    sg.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    sg.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
    let m1 = NodeId(sg.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
    let m2 = NodeId(sg.execute("shape.line", &json!({"x1": 100, "y1": 260, "x2": 300, "y2": 260})).unwrap()["id"].as_u64().unwrap());
    sg.execute("stroke.set", &json!({"ids": [m1.0, m2.0], "weight": 10})).unwrap();
    sg.execute("select.set", &json!({"ids": [m1.0, m2.0]})).unwrap();
    let gid = NodeId(sg.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    sg.execute("select.set", &json!({"ids": [gid.0]})).unwrap();
    sg.select_tool("width", v).unwrap();
    drag(&mut sg, v, (200.0, 201.0), (0.0, 15.0));
    assert_eq!(sg.doc().unwrap().selection.objects, vec![gid], "already-selected ancestor group stays selected");
    sg.execute("select.none", &json!({})).unwrap();
    drag(&mut sg, v, (200.0, 261.0), (0.0, 15.0));
    assert_eq!(sg.doc().unwrap().selection.objects, vec![m2], "unselected group member becomes selected");

    let (mut sc, comp, _) = compound();
    sc.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
    let other = NodeId(sc.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 80, "y2": 10})).unwrap()["id"].as_u64().unwrap());
    sc.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    sc.select_tool("width", v).unwrap();
    drag(&mut sc, v, (150.0, 301.0), (0.0, 15.0));
    assert_eq!(sc.doc().unwrap().selection.objects, vec![comp], "editing unselected compound selects compound owner");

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
            s.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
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
            assert_eq!(s.doc().unwrap().selection.objects, vec![a], "realtime={realtime} {mode:?}: rejected preview keeps `a` selected");
            assert!(profile(&s, b).is_none());
            assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
        }

        // 2. Mode::Copy replacing an identical discontinuous half makes no edit -> keeps `a` selected;
        //    copying a single point away and back inserts a duplicate -> selects `b`.
        for deactivate in [false, true] {
            let (mut s, a, _) = circle();
            s.prefs.real_time_drawing = realtime;
            s.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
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
            assert_eq!(s.doc().unwrap().selection.objects, vec![a], "realtime={realtime} deactivate={deactivate}: identical copy keeps `a`");
            assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);

            let (mut s, a, _) = circle();
            s.prefs.real_time_drawing = realtime;
            s.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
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
            assert_eq!(s.doc().unwrap().selection.objects, vec![b], "realtime={realtime} deactivate={deactivate}: duplicate copy selects `b`");
            assert_eq!(profile(&s, b).unwrap().len(), 4);
            assert_eq!(s.doc().unwrap().history.undo.len(), undo_before + 1);
        }

        // 3. Mid-drag `command.batch` settlement selects `b`, replays identically, and also works
        //    for closed-path start-handle drags.
        let (mut s, a, _) = circle();
        s.prefs.real_time_drawing = realtime;
        s.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
        let b = NodeId(s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200})).unwrap()["id"].as_u64().unwrap());
        s.execute("stroke.set", &json!({"ids": [b.0], "weight": 10})).unwrap();
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        s.select_tool("width", v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 201.0), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, 150.0, 220.0), v).unwrap();
        s.execute("command.batch", &json!({"commands": []})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![b], "realtime={realtime}: batch settlement selects `b`");
        s.execute("stroke.set", &json!({"weight": 14})).unwrap();
        assert!((s.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().width - 14.0).abs() < 1e-9);
        let mut replayed = Session::new();
        for (cmd, params) in &s.journal {
            replayed.replay(cmd, params).unwrap();
        }
        assert_eq!(replayed.doc().unwrap().selection.objects, vec![b]);
        assert!((replayed.doc().unwrap().doc.node(b).unwrap().appearance.stroke().unwrap().width - 14.0).abs() < 1e-9);

        let (mut s, closed_id, (ux, uy)) = circle();
        s.prefs.real_time_drawing = realtime;
        s.execute("prefs.set", &json!({"key": "selectWidthEditedPaths", "value": true})).unwrap();
        s.execute("prefs.set", &json!({"key": "widthToolStartArrow", "value": true})).unwrap();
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
        s.execute("command.batch", &json!({"commands": []})).unwrap();
        assert_eq!(s.doc().unwrap().selection.objects, vec![closed_id], "realtime={realtime}: settled start drag selects path");
        let moved = s.doc().unwrap().doc.node(closed_id).unwrap().appearance.stroke().unwrap().profile_start_norm();
        assert!(moved != 0.0, "realtime={realtime}: the drag moved the start");
    }
}

#[test]
fn art_brush_size_source_follows_an_explicit_width_edit() {
    let (mut s, c, _) = compound();
    let brush_art = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 5})).unwrap()["id"].clone();
    s.execute("brush.new", &json!({"type": "art", "name": "Band", "ids": [brush_art]})).unwrap();
    s.execute("brush.apply", &json!({"ids": [c.0], "name": "Band"})).unwrap();
    let absent = s.execute("brush.objectOptions", &json!({"ids": [c.0], "useWidthProfile": true})).unwrap_err();
    assert!(absent.to_string().contains("needs a width profile"), "{absent}");
    s.execute("stroke.set", &json!({"ids": [c.0], "profile": "lens"})).unwrap();
    let options = s.execute("brush.objectOptions", &json!({"ids": [c.0]})).unwrap();
    assert_eq!(options["useWidthProfile"], true);
    let points = profile(&s, c).expect("the stroke keeps its width points");
    let options = s.execute("brush.objectOptions", &json!({"ids": [c.0], "useWidthProfile": false})).unwrap();
    assert_eq!(options["useWidthProfile"], false);
    assert_eq!(profile(&s, c), Some(points));
    s.execute("stroke.widthPoint.set", &json!({"id": c.0, "t": 0.25, "left": 10, "right": 10})).unwrap();
    let options = s.execute("brush.objectOptions", &json!({"ids": [c.0]})).unwrap();
    assert_eq!(options["useWidthProfile"], true);
    let null = s.execute("brush.objectOptions", &json!({"ids": [c.0], "useWidthProfile": null})).unwrap_err();
    assert!(null.to_string().contains("`useWidthProfile` must be true or false"), "{null}");
    s.execute("stroke.widthProfile.set", &json!({"ids": [c.0], "points": [[0, 1, 2], [1, 1, 2]]})).unwrap();
    for (way, follows) in [("along", false), ("across", true)] {
        s.execute("brush.objectOptions", &json!({"ids": [c.0], "useWidthProfile": false})).unwrap();
        s.execute("stroke.setAdvanced", &json!({"ids": [c.0], "flipProfile": way})).unwrap();
        let options = s.execute("brush.objectOptions", &json!({"ids": [c.0]})).unwrap();
        assert_eq!(options["useWidthProfile"], follows, "a flip {way} that changes the points uses them, and another leaves the size source");
    }
    // 1 - 0.9 is not quite 0.1, so this profile flips to within a rounding error of itself.
    s.execute("stroke.widthProfile.set", &json!({"ids": [c.0], "points": [[0, 1, 1], [0.1, 2, 2], [0.9, 2, 2], [1, 1, 1]]})).unwrap();
    s.execute("brush.objectOptions", &json!({"ids": [c.0], "useWidthProfile": false})).unwrap();
    let points = profile(&s, c);
    s.execute("stroke.setAdvanced", &json!({"ids": [c.0], "flipProfile": "along"})).unwrap();
    let options = s.execute("brush.objectOptions", &json!({"ids": [c.0]})).unwrap();
    assert_eq!(options["useWidthProfile"], false, "a symmetric profile flipped along leaves the size source");
    assert_eq!(profile(&s, c), points, "and its points");
    // Points that a flip changes by less than 1e-9, and a point that adds nothing to an even profile.
    for (way, points) in [
        ("across", json!([[0, 1, 1.0000000005], [1, 1, 1.0000000005]])),
        ("along", json!([[0, 1, 1], [0.2500000005, 2, 2], [0.75, 2, 2], [1, 1, 1]])),
        ("along", json!([[0, 1, 1], [0.25, 1, 1], [1, 1, 1]])),
    ] {
        s.execute("stroke.widthProfile.set", &json!({"ids": [c.0], "points": points})).unwrap();
        s.execute("brush.objectOptions", &json!({"ids": [c.0], "useWidthProfile": false})).unwrap();
        let before = profile(&s, c);
        s.execute("stroke.setAdvanced", &json!({"ids": [c.0], "flipProfile": way})).unwrap();
        let options = s.execute("brush.objectOptions", &json!({"ids": [c.0]})).unwrap();
        assert_eq!(options["useWidthProfile"], true, "a flip {way} of {points} uses the profile");
        assert_ne!(profile(&s, c), before, "a flip {way} of {points} changes its points");
    }
    let line = s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 50, "y2": 0})).unwrap()["id"].clone();
    let ids = json!([line, c.0]);
    s.execute("brush.apply", &json!({"id": line, "name": "Band"})).unwrap();
    let options = s.execute("brush.objectOptions", &json!({"ids": ids})).unwrap();
    assert_eq!(options["canUseWidthProfile"], false);
    assert_eq!(options["canStopUsingWidthProfile"], true);
    assert_eq!(options["mixedWidthProfileSource"], true);
    assert!(s.execute("brush.objectOptions", &json!({"ids": ids, "useWidthProfile": true})).is_err());
    let options = s.execute("brush.objectOptions", &json!({"ids": ids, "useWidthProfile": false})).unwrap();
    assert_eq!(options["canStopUsingWidthProfile"], false);
    assert_eq!(options["changed"], json!([c.0]));
    s.execute("stroke.widthPoint.set", &json!({"id": c.0, "t": 0.25, "left": 10, "right": 10})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "Other Band", "ids": [brush_art]})).unwrap();
    s.execute("brush.apply", &json!({"ids": [c.0], "name": "Other Band"})).unwrap();
    let options = s.execute("brush.objectOptions", &json!({"ids": [c.0]})).unwrap();
    assert_eq!(options["useWidthProfile"], false, "a different brush starts with its own size source");
}
