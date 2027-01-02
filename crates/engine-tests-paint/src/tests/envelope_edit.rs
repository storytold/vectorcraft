//! Editing envelopes on the canvas: Edit Contents hit-testing, mesh points and handles.

use craft_geom::{Affine, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{HitOptions, hit_test};
use vectorcraft_doc::live::{self, EnvelopeMap};
use vectorcraft_doc::{EnvelopeKind, Node, NodeKind};
use vectorcraft_tools::meshedit::EditPoints;
use vectorcraft_tools::{PointerEvent, PointerKind};

use crate::*;

include!("../../../engine/src/tests/support/envelope_edit.rs");

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

/// A 200×100 rectangle at (100, 100) enveloped by `cmd` → (rectangle, envelope).
fn enveloped(s: &mut Session, cmd: &str, params: Value) -> (NodeId, NodeId) {
    let a = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    (a, id_of(&s.execute(cmd, &params).unwrap()))
}

fn mesh(s: &Session, e: NodeId) -> (u32, u32, Vec<Point>, Vec<[Vec2; 4]>) {
    match node(s, e).kind {
        NodeKind::Envelope { kind, .. } => match *kind {
            EnvelopeKind::Mesh { rows, cols, points, handles } => (rows, cols, points, handles),
            k => panic!("{k:?}"),
        },
        k => panic!("{k:?}"),
    }
}

#[test]
fn edit_contents_clicks_reach_the_content_where_it_is() {
    let mut s = session();
    let (a, e) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "arch", "bend": 50}));
    let doc = |s: &Session| s.doc().unwrap().doc.clone();
    // Inside the rectangle near its bottom middle, which the arch lifted away.
    let below = Point::new(200.0, 195.0);
    let h = hit_test(&doc(&s), below, HitOptions::default()).unwrap();
    assert_eq!((h.leaf, h.top_object(None), h.contents_of), (e, e, None), "the envelope is one object");
    s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
    let h = hit_test(&doc(&s), below, HitOptions::default()).unwrap();
    assert_eq!((h.leaf, h.top_object(None), h.contents_of), (a, a, Some(e)), "Edit Contents: the content is the object clicked");
    // The Selection tool picks it.
    s.execute("select.none", &json!({})).unwrap();
    s.select_tool("selection", ViewInfo::default()).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 200.0, 195.0), ViewInfo::default()).unwrap();
    }
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
}

#[test]
fn mesh_handles_start_from_the_smooth_mesh() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}));
    s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 4, "x": 210, "y": 130})).unwrap();
    assert!(mesh(&s, e).3.is_empty(), "moving a point keeps the smooth mesh");
    let smooth = |s: &Session, u: f64, v: f64| EnvelopeMap::of(&node(s, e)).unwrap().at(u, v);
    let before: Vec<Point> = (0..=8).flat_map(|i| [(i as f64 / 8.0, 0.5), (0.5, i as f64 / 8.0)]).map(|(u, v)| smooth(&s, u, v)).collect();
    // Placing a handle where it already is fills in the handles: the grid lines don't move.
    let (rows, cols, points, _) = mesh(&s, e);
    let h = live::smooth_handles(rows, cols, &points)[4][live::H_RIGHT];
    let end = points[4] + h;
    s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 4, "x": end.x, "y": end.y, "handle": 0})).unwrap();
    assert_eq!(mesh(&s, e).3.len(), 9);
    let after: Vec<Point> = (0..=8).flat_map(|i| [(i as f64 / 8.0, 0.5), (0.5, i as f64 / 8.0)]).map(|(u, v)| smooth(&s, u, v)).collect();
    for (p, q) in before.iter().zip(&after) {
        assert!(p.distance(*q) < 1e-6, "{p:?} vs {q:?}");
    }
    // Now the handle bends the row line up right of the point.
    let y0 = smooth(&s, 0.62, 0.5).y;
    s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 4, "x": end.x, "y": end.y - 40.0, "handle": 0})).unwrap();
    assert!(smooth(&s, 0.62, 0.5).y < y0 - 1.0, "{} vs {y0}", smooth(&s, 0.62, 0.5).y);
    assert!(s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 4, "x": 0, "y": 0, "handle": 7})).is_err());
}

#[test]
fn mesh_commands_edit_mesh_envelopes() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1}));
    let r = s.execute("object.mesh.addLine", &json!({"id": e.0, "x": 150, "y": 175})).unwrap();
    let (rows, cols, points, handles) = mesh(&s, e);
    assert_eq!((rows, cols, handles.len()), (2, 2, 9));
    let i = r["index"].as_u64().unwrap() as usize;
    assert!(points[i].distance(Point::new(150.0, 175.0)) < 0.5);
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": i, "x": 160, "y": 160})).unwrap();
    assert!(mesh(&s, e).2[i].distance(Point::new(160.0, 160.0)) < 1e-9);
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": i, "x": 200, "y": 160, "handle": 0})).unwrap();
    assert!((mesh(&s, e).3[i][0] - Vec2::new(40.0, 0.0)).hypot() < 1e-9);
    s.execute("object.mesh.deletePoint", &json!({"id": e.0, "index": i})).unwrap();
    assert_eq!(mesh(&s, e).0, 1);
    assert!(s.execute("object.mesh.setPointColor", &json!({"id": e.0, "index": 0, "color": "#ff0000"})).is_err(), "envelope points have no colour");
    // One undo step per edit.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(mesh(&s, e).0, 2);
}

/// `object.envelope.setMeshPoint` refuses an `index` that is negative or not a whole number, and
/// Make and Reset with Mesh refuse `rows`, `cols` or `columns` that are not whole numbers; the
/// envelope stays as it was, and 4.0 names point 4.
#[test]
fn mesh_envelopes_refuse_an_index_or_count_that_is_not_a_whole_number() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}));
    let before = node(&s, e);
    for (index, why) in [(json!(4.5), "`index` must be a whole number"), (json!(-1), "index must be ≥ 0"), (json!(-0.5), "index must be ≥ 0")] {
        let r = s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": index, "x": 0, "y": 0}));
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == why), "{index}: {r:?}");
    }
    for (key, p) in [("rows", json!({"rows": 2.5})), ("cols", json!({"cols": 1.5})), ("columns", json!({"columns": 3.25}))] {
        let r = s.execute("object.envelope.resetWithMesh", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == format!("`{key}` must be a whole number")), "{p}: {r:?}");
    }
    assert_eq!(node(&s, e), before, "nothing changed");
    let b = id_of(&s.execute("shape.rectangle", &json!({"x": 400, "y": 100, "width": 100, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    assert!(s.execute("object.envelope.makeWithMesh", &json!({"rows": 2, "cols": 2.5})).is_err());
    assert!(matches!(node(&s, b).kind, NodeKind::Path { .. }), "not enveloped");
    s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 4.0, "x": 210, "y": 130})).unwrap();
    assert_eq!(mesh(&s, e).2[4], Point::new(210.0, 130.0));
}

#[test]
fn envelope_point_edits_refuse_non_boolean_independent() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}));
    let (_, w) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "arch", "bend": 50}));
    for (id, cmd) in [(e, "object.mesh.movePoint"), (e, "object.envelope.setMeshPoint"), (w, "object.envelope.setMeshPoint")] {
        let before = (node(&s, id), undo_len(&s));
        let err = s.execute(cmd, &json!({"id": id.0, "index": 0, "x": 150, "y": 120, "handle": 0, "independent": "yes"})).unwrap_err();
        assert!(err.to_string().contains("`independent`"), "{cmd}: {err}");
        assert_eq!((node(&s, id), undo_len(&s)), before);
    }
}

#[test]
fn mesh_handles_turn_with_the_envelope_and_round_trip() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1}));
    s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 0, "x": 150, "y": 100, "handle": 0})).unwrap();
    s.execute("object.rotate", &json!({"angle": 90, "origin": [200, 150]})).unwrap();
    let h = mesh(&s, e).3[0][0];
    let want = Affine::rotate(-std::f64::consts::FRAC_PI_2) * Point::new(50.0, 0.0);
    assert!((h - want.to_vec2()).hypot() < 1e-9, "{h:?}");
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert_eq!(back.node(e), d.node(e));
    // Mesh envelopes saved before handles existed load as smooth meshes.
    let mut old = serde_json::to_value(node(&s, e)).unwrap();
    old["kind"]["kind"].as_object_mut().unwrap().remove("handles");
    let n: Node = serde_json::from_value(old).unwrap();
    assert!(matches!(n.kind, NodeKind::Envelope { kind, .. } if matches!(&*kind, EnvelopeKind::Mesh { handles, .. } if handles.is_empty())));
}

/// The kind of envelope `e`.
fn kind(s: &Session, e: NodeId) -> EnvelopeKind {
    match node(s, e).kind {
        NodeKind::Envelope { kind, .. } => *kind,
        k => panic!("{k:?}"),
    }
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Moving a point of a warp envelope makes it a mesh envelope on the warp's grid with that point
/// moved, as one undo step: the other points and every handle stay where the warp had them, and
/// the shape away from the moved point stays the warp's. Undo gives back the warp, Redo the edit.
#[test]
fn moving_a_warp_point_makes_it_a_mesh_envelope_in_one_step() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}));
    let warp = node(&s, e);
    let grid = live::warp_grid(&warp).unwrap();
    assert_eq!((grid.rows, grid.cols), (4, 4));
    let before = EnvelopeMap::of(&warp).unwrap();
    let n = undo_len(&s);
    // An interior point.
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 6, "x": 160, "y": 120})).unwrap();
    assert_eq!(undo_len(&s), n + 1, "one undo step");
    let (rows, cols, points, handles) = mesh(&s, e);
    assert_eq!((rows, cols, points.len(), handles.len()), (4, 4, 25, 25));
    for (i, q) in grid.points.iter().enumerate() {
        let want = if i == 6 { Point::new(160.0, 120.0) } else { q.p };
        assert!(points[i].distance(want) < 1e-9, "point {i}: {:?} vs {want:?}", points[i]);
        assert_eq!(handles[i], q.handles, "handles of point {i}");
    }
    let moved = node(&s, e);
    let after = EnvelopeMap::of(&moved).unwrap();
    let b = before.src();
    let tol = b.width().hypot(b.height()) * 1e-3;
    for (u, v) in [(0.9, 0.9), (0.6, 0.875), (1.0, 0.5), (0.0, 1.0)] {
        assert!(after.at(u, v).distance(before.at(u, v)) <= tol, "({u}, {v}): {:?} vs {:?}", after.at(u, v), before.at(u, v));
    }
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, e), warp, "Undo gives back the warp, style and bend included");
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(mesh(&s, e).2[6], Point::new(160.0, 120.0));
    // A corner of a warp, and a handle with object.envelope.setMeshPoint.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.mesh.movePoints", &json!({"id": e.0, "points": [0], "dx": -10, "dy": -5})).unwrap();
    assert!(mesh(&s, e).2[0].distance(grid.points[0].p + Vec2::new(-10.0, -5.0)) < 1e-9);
    s.execute("edit.undo", &json!({})).unwrap();
    let end = grid.points[12].p + Vec2::new(30.0, -30.0);
    s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 12, "x": end.x, "y": end.y, "handle": 0})).unwrap();
    let (_, _, points, handles) = mesh(&s, e);
    assert!((points[12] + handles[12][live::H_RIGHT]).distance(end) < 1e-9);
    assert_eq!(handles[12][live::H_LEFT], grid.points[12].handles[live::H_LEFT]);
    assert_eq!(undo_len(&s), n + 1);
}

/// After a warp's point is edited, the envelope keeps its content, options and fidelity; it saves
/// and opens again as it is; Reset with Mesh with Maintain Shape keeps the edited shape and Reset
/// with Warp gives the chosen style; Release gives back the edited mesh as its shape and Expand
/// keeps the edited distortion.
#[test]
fn an_edited_warp_saves_resets_releases_and_expands_as_edited() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "flag", "bend": 40}));
    s.execute("object.envelope.options", &json!({"fidelity": 80, "distortAppearance": false})).unwrap();
    let warp = node(&s, e);
    // The middle of the bottom edge, 30 down.
    s.execute("object.mesh.movePoints", &json!({"id": e.0, "points": [22], "dx": 0, "dy": 30})).unwrap();
    let edited = node(&s, e);
    let (NodeKind::Envelope { content: c0, options: o0, fidelity: f0, .. }, NodeKind::Envelope { content: c1, options: o1, fidelity: f1, .. }) =
        (&warp.kind, &edited.kind)
    else {
        panic!("envelopes")
    };
    assert_eq!((c0, o0, f0), (c1, o1, f1), "content, options and fidelity stay");
    let d = s.doc().unwrap().doc.clone();
    let back = vectorcraft_format::load(&vectorcraft_format::save(&d, false)).unwrap();
    assert_eq!(back.node(e), d.node(e), "a save opens again as edited");
    // Reset with Mesh, keeping the shape and the counts: the edited mesh, without an undo step.
    let steps = undo_len(&s);
    s.execute("object.envelope.resetWithMesh", &json!({"maintainShape": true})).unwrap();
    assert_eq!((node(&s, e), undo_len(&s)), (edited.clone(), steps));
    // With twice the rows and columns: the edited points, on every second line.
    let (_, _, points, _) = mesh(&s, e);
    s.execute("object.envelope.resetWithMesh", &json!({"rows": 8, "cols": 8, "maintainShape": true})).unwrap();
    let (rows, cols, kept, _) = mesh(&s, e);
    assert_eq!((rows, cols, undo_len(&s)), (8, 8, steps + 1));
    for (i, p) in points.iter().enumerate() {
        let q = kept[i / 5 * 2 * 9 + i % 5 * 2];
        assert!(p.distance(q) < 1e-6, "{p:?} vs {q:?}");
    }
    // Reset with Warp: the chosen style replaces the edit.
    s.execute("object.envelope.resetWithWarp", &json!({"style": "bulge", "bend": 30})).unwrap();
    assert!(matches!(kind(&s, e), EnvelopeKind::Warp { style, bend, .. } if style == "bulge" && bend == 30.0));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, e), edited);
    // Release: the content and the edited mesh as the envelope's shape.
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    let ids = s.execute("object.envelope.release", &json!({})).unwrap();
    let ids: Vec<NodeId> = ids["ids"].as_array().unwrap().iter().map(|v| NodeId(v.as_u64().unwrap())).collect();
    let shape = ids.iter().find_map(|id| match node(&s, *id).kind {
        NodeKind::Mesh(m) => Some(m),
        _ => None,
    });
    let shape = shape.expect("the envelope's shape");
    assert_eq!(shape.points.iter().map(|q| q.p).collect::<Vec<_>>(), points);
    s.execute("edit.undo", &json!({})).unwrap();
    // Expand: the distorted content follows the moved point, unlike the warp's.
    let expanded = |s: &mut Session| {
        s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
        s.execute("object.envelope.expand", &json!({})).unwrap();
        let b = node(s, e).geometric_bounds().unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        b
    };
    let edited_bounds = expanded(&mut s);
    s.execute("edit.undo", &json!({})).unwrap();
    let warp_bounds = expanded(&mut s);
    assert!(edited_bounds.y1 > warp_bounds.y1 + 5.0, "{edited_bounds:?} vs {warp_bounds:?}");
}

/// An edit of a warp's points that fails (an index out of range, here on the second of two
/// warps) changes neither warp and adds no undo step; a warp that no grid follows closely enough
/// shows no points and is refused.
#[test]
fn a_warp_point_edit_that_fails_changes_nothing() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}));
    let (_, f) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "wave", "bend": 50}));
    let (we, wf, n) = (node(&s, e), node(&s, f), undo_len(&s));
    let r = s.execute("object.mesh.movePoints", &json!({"items": [{"id": e.0, "points": [0]}, {"id": f.0, "points": [3, 99999]}], "dx": 5, "dy": 5}));
    assert!(r.is_err(), "{r:?}");
    let r = s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 25, "x": 0, "y": 0}));
    assert!(r.is_err(), "{r:?}");
    assert_eq!((node(&s, e), node(&s, f), undo_len(&s)), (we, wf, n), "nothing changed");
    // The old point map's fisheye: no grid of up to 16×16 patches follows it.
    let (_, g) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "fisheye", "bend": 100, "version": 0}));
    let old = node(&s, g);
    assert!(live::warp_grid(&old).is_none());
    assert!(live::envelope_overlay(&old).unwrap().1.is_none(), "no points show");
    let n = undo_len(&s);
    for (cmd, p) in [
        ("object.mesh.movePoint", json!({"id": g.0, "index": 0, "x": 0, "y": 0})),
        ("object.envelope.setMeshPoint", json!({"id": g.0, "index": 0, "x": 0, "y": 0})),
        ("object.mesh.addLine", json!({"id": g.0, "x": 200, "y": 150})),
    ] {
        let r = s.execute(cmd, &p);
        assert!(
            matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == "this warp's points can't be edited: use Reset with Mesh first"),
            "{cmd}: {r:?}"
        );
    }
    assert_eq!((node(&s, g), undo_len(&s)), (old, n));
}

/// An edit that moves no point of a warp (no points named, a move by nothing, a point placed where
/// it is, a line added through one of its points) leaves it a warp and records no undo step.
#[test]
fn a_warp_edit_that_moves_nothing_leaves_the_warp() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}));
    let (warp, n) = (node(&s, e), undo_len(&s));
    let grid = live::warp_grid(&warp).unwrap();
    s.execute("object.mesh.movePoints", &json!({"id": e.0, "points": [], "dx": 10, "dy": 0})).unwrap();
    s.execute("object.mesh.movePoints", &json!({"id": e.0, "points": [3, 6], "dx": 0, "dy": 0})).unwrap();
    assert_eq!((node(&s, e), undo_len(&s)), (warp.clone(), n));
    let q = grid.points[6].clone();
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 6, "x": q.p.x, "y": q.p.y})).unwrap();
    s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": 6, "x": q.p.x, "y": q.p.y})).unwrap();
    // A line added through a point of the warp's grid adds none.
    let r = s.execute("object.mesh.addLine", &json!({"id": e.0, "x": q.p.x, "y": q.p.y})).unwrap();
    assert_eq!(r["index"], json!(6));
    assert_eq!((node(&s, e), undo_len(&s)), (warp, n));
    // An unknown mesh still fails.
    assert!(s.execute("object.mesh.movePoints", &json!({"id": 99999, "points": [], "dx": 1, "dy": 0})).is_err());
}

/// A handle placed at its own end, sent as point plus handle, leaves a warp a warp, even where
/// `(p + v) - p` rounds to a value other than `v`.
#[test]
fn a_warp_handle_placed_at_its_end_leaves_the_warp() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}));
    let (warp, n) = (node(&s, e), undo_len(&s));
    let grid = live::warp_grid(&warp).unwrap();
    let mut rounds = 0;
    for (index, pt) in grid.points.iter().enumerate() {
        for (h, v) in pt.handles.iter().enumerate() {
            let end = pt.p + *v;
            if end - pt.p != *v {
                rounds += 1;
            }
            for cmd in ["object.mesh.movePoint", "object.envelope.setMeshPoint"] {
                s.execute(cmd, &json!({"id": e.0, "index": index, "x": end.x, "y": end.y, "handle": h})).unwrap();
                assert_eq!((node(&s, e), undo_len(&s)), (warp.clone(), n), "{cmd}: point {index}, handle {h}");
            }
        }
    }
    assert!(rounds > 0, "the grid has a handle whose end does not give the handle back");
}

/// With Direct Selection, a selected warp's point drags as `object.mesh.movePoint`: the preview
/// makes it a mesh envelope, Escape gives back the warp with no undo step, and a finished drag is
/// one undo step. While its contents are edited, its points don't take the press.
#[test]
fn direct_selection_drags_a_warps_point_and_escape_gives_it_back() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}));
    let warp = node(&s, e);
    let corner = live::warp_grid(&warp).unwrap().points[24].p;
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("directSelection", v).unwrap();
    let n = undo_len(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, corner.x, corner.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, corner.x + 20.0, corner.y + 10.0), v).unwrap();
    assert!(mesh(&s, e).2[24].distance(corner + Vec2::new(20.0, 10.0)) < 1e-9, "the preview moves the point");
    s.tool_key(vectorcraft_tools::ToolKey::Escape, vectorcraft_tools::Mods::default(), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, corner.x + 20.0, corner.y + 10.0), v).unwrap();
    assert_eq!((node(&s, e), undo_len(&s)), (warp.clone(), n), "Escape gives back the warp");
    s.pointer(&PointerEvent::new(PointerKind::Down, corner.x, corner.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, corner.x + 20.0, corner.y + 10.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, corner.x + 20.0, corner.y + 10.0), v).unwrap();
    assert_eq!(undo_len(&s), n + 1);
    assert!(mesh(&s, e).2[24].distance(corner + Vec2::new(20.0, 10.0)) < 1e-9);
    // Edit Contents: the press doesn't take the envelope's point.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, corner.x, corner.y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, corner.x + 20.0, corner.y + 10.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, corner.x + 20.0, corner.y + 10.0), v).unwrap();
    assert!(matches!(kind(&s, e), EnvelopeKind::Warp { .. }), "{:?}", kind(&s, e));
}

#[test]
fn locked_and_hidden_top_object_envelopes_refuse_outline_edits() {
    let mut s = session();
    let e = in_top_object(&mut s);
    s.execute("object.lock", &json!({"ids": [e.0]})).unwrap();
    let before = (node(&s, e), undo_len(&s));
    for (cmd, params) in [
        ("object.mesh.movePoint", json!({"id": e.0, "index": 0, "x": 100, "y": 100})),
        ("object.mesh.movePoint", json!({"id": e.0, "index": 0, "x": 110, "y": 100})),
        ("object.mesh.movePoints", json!({"id": e.0, "points": [0], "dx": 10, "dy": 0})),
        ("object.mesh.deletePoint", json!({"id": e.0, "index": 1})),
        ("object.envelope.setMeshPoint", json!({"id": e.0, "index": 0, "x": 110, "y": 100})),
        ("edit.clear", json!({"points": [{"id": e.0, "index": 1}]})),
    ] {
        let err = s.execute(cmd, &params).unwrap_err();
        assert!(err.to_string().contains("the object is hidden or locked"), "{cmd}: {err}");
        assert_eq!((node(&s, e), undo_len(&s)), before, "{cmd}");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    s.execute("object.hide", &json!({"ids": [e.0]})).unwrap();
    let before = (node(&s, e), undo_len(&s));
    let err = s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 0, "x": 110, "y": 100})).unwrap_err();
    assert!(err.to_string().contains("the object is hidden or locked"), "{err}");
    assert_eq!((node(&s, e), undo_len(&s)), before);
}

/// A point of an envelope named by its id can't go past the canvas's coordinate range, selected or
/// not: the command fails and changes nothing.
#[test]
fn unselected_envelope_points_cannot_move_past_the_canvas() {
    for top_object in [true, false] {
        let mut s = session();
        let e = if top_object { in_top_object(&mut s) } else { enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1})).1 };
        s.execute("select.none", &json!({})).unwrap();
        let before = node(&s, e);
        let (undo, redo) = (undo_len(&s), s.doc().unwrap().history.redo.len());
        let x = -2.0 * MAX_COORD;
        for (cmd, params) in [
            ("object.mesh.movePoint", json!({"id": e.0, "index": 0, "x": x, "y": 100})),
            ("object.mesh.movePoints", json!({"id": e.0, "points": [0], "dx": x, "dy": 0})),
            ("object.envelope.setMeshPoint", json!({"id": e.0, "index": 0, "x": x, "y": 100})),
        ] {
            assert!(s.doc().unwrap().selection.objects.is_empty());
            let err = s.execute(cmd, &params).unwrap_err();
            assert!(err.to_string().contains("coordinate out of range"), "{cmd}, top object {top_object}: {err}");
            assert_eq!(node(&s, e), before, "{cmd}, top object {top_object}");
            assert_eq!((undo_len(&s), s.doc().unwrap().history.redo.len()), (undo, redo), "{cmd}, top object {top_object}");
        }
    }
}

/// An interior point of a mesh leaves the mesh's bounds as they were, and can't go past the
/// canvas's coordinate range either.
#[test]
fn unselected_interior_mesh_points_cannot_move_past_the_canvas() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}));
    let a = id_of(&s.execute("shape.rectangle", &json!({"x": 400, "y": 100, "width": 200, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 2, "cols": 2})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    for id in [e, a] {
        let (before, n) = (node(&s, id), undo_len(&s));
        for (cmd, handle) in [("object.mesh.movePoint", None), ("object.mesh.movePoint", Some(0)), ("object.envelope.setMeshPoint", Some(0))] {
            if id == a && cmd == "object.envelope.setMeshPoint" {
                continue;
            }
            let mut params = json!({"id": id.0, "index": 4, "x": -2.0 * MAX_COORD, "y": 150});
            if let Some(h) = handle {
                params["handle"] = json!(h);
            }
            let err = s.execute(cmd, &params).unwrap_err();
            assert!(err.to_string().contains("coordinate out of range"), "{cmd}: {err}");
            assert_eq!((node(&s, id), undo_len(&s)), (before.clone(), n));
        }
    }
}

/// Run `f` on the outline of top object envelope `e`, without a command.
fn set_outline(s: &mut Session, e: NodeId, f: impl FnOnce(&mut craft_geom::PathData)) {
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(e).unwrap();
    let NodeKind::Envelope { kind, .. } = &mut n.kind else { panic!("expected an envelope") };
    let EnvelopeKind::TopObject { path, .. } = &mut **kind else { panic!("expected a top object envelope") };
    f(path);
}

/// A handle end of an outline can't go past the canvas's coordinate range, also where the curve
/// it bends stays inside: not when it is placed, and not when its anchor moves.
#[test]
fn unselected_outline_handles_cannot_move_past_the_canvas() {
    let mut s = session();
    let e = in_top_object(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    let x = -2.0 * MAX_COORD;
    let refused = |s: &mut Session, cmd: &str, params: Value| {
        let (before, undo) = (node(s, e), undo_len(s));
        let err = s.execute(cmd, &params).unwrap_err();
        assert!(err.to_string().contains("coordinate out of range"), "{cmd} {params}: {err}");
        assert_eq!((node(s, e), undo_len(s)), (before, undo), "{cmd} {params}");
    };
    for cmd in ["object.mesh.movePoint", "object.envelope.setMeshPoint"] {
        for handle in [0, 1] {
            refused(&mut s, cmd, json!({"id": e.0, "index": 0, "handle": handle, "x": x, "y": 100, "independent": true}));
        }
    }
    // A handle end inside the range, on its edge.
    let edge = json!({"id": e.0, "index": 0, "handle": 0, "x": -MAX_COORD, "y": 100, "independent": true});
    s.execute("object.mesh.movePoint", &edge).unwrap();
    assert!(drawn(&s, e).x0 > -0.6 * MAX_COORD, "the curve stays well inside");
    refused(&mut s, "object.mesh.movePoints", json!({"id": e.0, "points": [0], "dx": -1, "dy": 0}));
    refused(&mut s, "object.mesh.movePoint", json!({"id": e.0, "index": 0, "x": 99, "y": 100}));
    s.execute("object.mesh.movePoints", &json!({"id": e.0, "points": [0], "dx": 1, "dy": 0})).unwrap();
}

/// On an infinite canvas the points of a mesh envelope and of an outline can go past the range of a
/// standard one, up to the infinite canvas's own limit.
#[test]
fn envelope_points_follow_the_canvas_kinds_coordinate_limit() {
    for top_object in [true, false] {
        let mut s = session();
        s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
        let e = if top_object { in_top_object(&mut s) } else { enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 1, "cols": 1})).1 };
        s.execute("select.none", &json!({})).unwrap();
        let to = |x: f64| json!({"id": e.0, "index": 0, "x": x, "y": 100});
        s.execute("object.mesh.movePoint", &to(-2.0 * MAX_COORD)).unwrap_or_else(|err| panic!("top object {top_object}: {err}"));
        let before = node(&s, e);
        let err = s.execute("object.mesh.movePoint", &to(-1.5 * vectorcraft_doc::MAX_COORD_INFINITE)).unwrap_err();
        assert!(err.to_string().contains("coordinate out of range"), "top object {top_object}: {err}");
        assert_eq!(node(&s, e), before, "top object {top_object}");
    }
}

/// An outline can come with a handle end past the canvas's coordinate range, as a path can. Its
/// other points can still be edited, and that handle can be put back inside.
#[test]
fn a_handle_that_was_past_the_canvas_does_not_lock_the_outline() {
    let mut s = session();
    let e = in_top_object(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    let x = -1.5 * MAX_COORD;
    set_outline(&mut s, e, |path| path.anchor_mut(0, 0).unwrap().h_out = Point::new(x, 100.0));
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 3, "x": 320, "y": 210})).unwrap();
    s.execute("object.mesh.movePoints", &json!({"id": e.0, "points": [2], "dx": 5, "dy": 0})).unwrap();
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 0, "handle": 1, "x": 90, "y": 150, "independent": true})).unwrap();
    assert_eq!(outline(&s, e).anchors().next().unwrap().2.h_out, Point::new(x, 100.0));
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 0, "handle": 0, "x": 120, "y": 90})).unwrap();
    assert_eq!(outline(&s, e).anchors().next().unwrap().2.h_out, Point::new(120.0, 90.0));
    // Removing anchor 1 makes anchor 4 number 3, and leaves its handle there. The small subpath
    // before them goes with two of its anchors.
    set_outline(&mut s, e, |path| {
        path.anchor_mut(0, 4).unwrap().h_out = Point::new(x, 200.0);
        let small = [(150.0, 150.0), (155.0, 150.0), (155.0, 155.0)].map(|p| craft_geom::Anchor::corner(Point::from(p)));
        path.subpaths.insert(0, craft_geom::SubPath::new(small.to_vec(), true));
    });
    let points = [0, 1, 4].map(|i| json!({"id": e.0, "index": i}));
    s.execute("edit.clear", &json!({ "points": points })).unwrap();
    let path = outline(&s, e);
    assert_eq!((path.subpaths.len(), path.anchor_count()), (1, 4));
    assert_eq!(path.anchors().nth(3).unwrap().2.h_out, Point::new(x, 200.0));
}

/// Another handle can't be put where one past the canvas's coordinate range is, also when that one
/// turns back inside with it, as the handles of a smooth anchor do.
#[test]
fn a_handle_cannot_take_the_place_of_one_past_the_canvas() {
    let mut s = session();
    let e = in_top_object(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    let far = Point::new(MAX_COORD + 50.0, 100.0);
    set_outline(&mut s, e, |path| *path.anchor_mut(0, 0).unwrap() = craft_geom::Anchor::smooth(Point::new(100.0, 100.0), far));
    set_outline(&mut s, e, |path| path.anchor_mut(0, 0).unwrap().h_in = Point::new(90.0, 100.0));
    let before = node(&s, e);
    for (index, handle) in [(0, 1), (3, 0)] {
        let p = json!({"id": e.0, "index": index, "handle": handle, "x": far.x, "y": far.y});
        let err = s.execute("object.mesh.movePoint", &p).unwrap_err();
        assert!(err.to_string().contains("coordinate out of range"), "{p}: {err}");
        assert_eq!(node(&s, e), before, "{p}");
    }
}

/// Removing an anchor refits its neighbors' handles, so a removal that leaves the outline past the
/// canvas's coordinate range fails and changes nothing, for an envelope that isn't selected too.
#[test]
fn unselected_envelope_outline_removal_checks_the_canvas_range() {
    let mut s = session();
    let e = in_top_object(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    // Move a surviving corner beyond the limit. Deleting anchor 1 on the top edge leaves it there.
    set_outline(&mut s, e, |path| {
        let a = path.anchor_mut(0, 3).unwrap();
        a.translate(Vec2::new(0.0, 2.0 * MAX_COORD - a.p.y));
    });
    let before = node(&s, e);
    let (undo, redo) = (undo_len(&s), s.doc().unwrap().history.redo.len());
    for (cmd, params) in [("object.mesh.deletePoint", json!({"id": e.0, "index": 1})), ("edit.clear", json!({"points": [{"id": e.0, "index": 1}]}))] {
        let err = s.execute(cmd, &params).unwrap_err();
        assert!(err.to_string().contains("coordinate out of range"), "{cmd}: {err}");
        assert_eq!(node(&s, e), before, "{cmd}");
        assert!(s.doc().unwrap().selection.objects.is_empty(), "{cmd}");
        assert_eq!((undo_len(&s), s.doc().unwrap().history.redo.len()), (undo, redo), "{cmd}");
    }
}

/// The outline of top object envelope `e`.
fn outline(s: &Session, e: NodeId) -> craft_geom::PathData {
    match kind(s, e) {
        EnvelopeKind::TopObject { path, .. } => path,
        k => panic!("{k:?}"),
    }
}

/// Where the anchors of top object envelope `e`'s outline are.
fn outline_points(s: &Session, e: NodeId) -> Vec<Point> {
    outline(s, e).anchors().map(|(.., a)| a.p).collect()
}

/// The box of the distorted contents of envelope `e`, as drawn (with their 1 pt stroke).
fn drawn(s: &Session, e: NodeId) -> craft_geom::Rect {
    vectorcraft_render::effects::expanded_live_group(Some(&s.doc().unwrap().doc), &node(s, e)).geometric_bounds().unwrap()
}

/// Press at `from`, drag to `to` and release there with `mods`.
fn drag(s: &mut Session, from: (f64, f64), to: (f64, f64), mods: vectorcraft_tools::Mods) {
    for (kind, (x, y)) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        let mut ev = PointerEvent::new(kind, x, y);
        ev.mods = mods;
        s.pointer(&ev, ViewInfo::default()).unwrap();
    }
}

/// Direct Selection drags an anchor of a top object envelope's outline: the drawn contents follow,
/// the envelope stays a top object envelope, and the drag is one undo step, or none for a drag
/// that ends where it began. While the contents are edited a drag there leaves the outline's shape alone.
#[test]
fn direct_selection_reshapes_a_top_object_envelope() {
    let mut s = session();
    let e = in_top_object(&mut s);
    let (before, n) = (node(&s, e), undo_len(&s));
    let none = vectorcraft_tools::Mods::default();
    assert!((drawn(&s, e).y0 - 100.0).abs() < 2.0);
    drag(&mut s, (200.0, 100.0), (210.0, 60.0), none);
    // The other anchors stay, which a drag of the whole envelope would move.
    let points = [(100.0, 100.0), (210.0, 60.0), (300.0, 100.0), (300.0, 200.0), (100.0, 200.0)].map(Point::from);
    assert_eq!(outline_points(&s, e), points);
    assert!((drawn(&s, e).y0 - 60.0).abs() < 2.0, "{:?}", drawn(&s, e));
    assert_eq!(undo_len(&s), n + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, e), before);
    drag(&mut s, (200.0, 100.0), (200.0, 100.0), none);
    assert_eq!((node(&s, e), undo_len(&s)), (before.clone(), n), "nothing moved");

    s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    let shape = |s: &Session| -> Vec<Vec2> {
        let q = outline_points(s, e);
        q.iter().map(|p| *p - q[0]).collect()
    };
    let before = shape(&s);
    drag(&mut s, (200.0, 100.0), (210.0, 60.0), none);
    assert_eq!(shape(&s), before, "the drag moves the art it presses, not an anchor");
    let before = outline(&s, e);
    for (cmd, p) in [
        ("object.mesh.movePoint", json!({"id": e.0, "index": 1, "x": 0, "y": 0})),
        ("object.envelope.setMeshPoint", json!({"id": e.0, "index": 1, "x": 0, "y": 0})),
        ("object.mesh.movePoints", json!({"id": e.0, "points": [1], "dx": 5, "dy": 0})),
        ("object.mesh.deletePoint", json!({"id": e.0, "index": 1})),
        ("edit.clear", json!({"points": [{"id": e.0, "index": 1}]})),
    ] {
        let r = s.execute(cmd, &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains("Edit Contents")), "{cmd}: {r:?}");
    }
    assert_eq!(outline(&s, e), before);
}

/// Dragging a corner past other anchors keeps the contents' corner on it.
#[test]
fn a_dragged_corner_of_a_top_object_keeps_the_contents_corner() {
    let mut s = session();
    let e = in_top_object(&mut s);
    drag(&mut s, (100.0, 100.0), (190.0, 140.0), vectorcraft_tools::Mods::default());
    let dragged = node(&s, e);
    let map = EnvelopeMap::of(&dragged).unwrap();
    assert!(map.at(0.0, 0.0).distance(Point::new(190.0, 140.0)) < 1e-6, "{:?}", map.at(0.0, 0.0));
    assert!(map.at(1.0, 0.0).distance(Point::new(300.0, 100.0)) < 1e-6);
}

/// Shift-clicks and the marquee pick several anchors of an outline, which then move together in
/// one undo step, by a drag and by the arrow keys' nudge.
#[test]
fn several_anchors_of_a_top_object_move_together() {
    let mut s = session();
    let e = in_top_object(&mut s);
    let n = undo_len(&s);
    click(&mut s, (200.0, 100.0), false);
    click(&mut s, (300.0, 100.0), true);
    drag(&mut s, (200.0, 100.0), (200.0, 80.0), vectorcraft_tools::Mods::default());
    let at = |v: [(f64, f64); 5]| v.map(Point::from).to_vec();
    assert_eq!(outline_points(&s, e), at([(100.0, 100.0), (200.0, 80.0), (300.0, 80.0), (300.0, 200.0), (100.0, 200.0)]));
    assert_eq!(undo_len(&s), n + 1);
    // The marquee round the bottom two.
    drag(&mut s, (60.0, 180.0), (340.0, 230.0), vectorcraft_tools::Mods::default());
    s.tool_key(vectorcraft_tools::ToolKey::Down, vectorcraft_tools::Mods::default(), ViewInfo::default()).unwrap();
    let q = outline_points(&s, e);
    assert_eq!((q[1], q[2]), (Point::new(200.0, 80.0), Point::new(300.0, 80.0)));
    assert!(q[3].y > 200.0 && q[3].y == q[4].y, "{q:?}");
    assert!(matches!(kind(&s, e), EnvelopeKind::TopObject { .. }));
}

/// A smooth anchor's handles turn together unless Alt is held; an outline's anchor has no up or
/// down handle, and a bad index, handle or `independent` changes nothing.
#[test]
fn a_top_objects_handles_turn_together_unless_alt_is_held() {
    let mut s = session();
    let a = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap());
    let top = id_of(&s.execute("shape.ellipse", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap());
    s.execute("select.set", &json!({"ids": [a.0, top.0]})).unwrap();
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    let (i, top) = outline(&s, e).anchors().enumerate().find(|(_, (.., a))| a.p.y < 100.5).map(|(i, (.., a))| (i, *a)).unwrap();
    click(&mut s, (top.p.x, top.p.y), false);
    let to = (top.h_out.x, top.h_out.y - 20.0);
    let moved = |s: &Session| *outline(s, e).anchors().nth(i).unwrap().2;
    for alt in [false, true] {
        drag(&mut s, (top.h_out.x, top.h_out.y), to, vectorcraft_tools::Mods { alt, ..Default::default() });
        let q = moved(&s);
        assert_eq!(q.h_out, Point::from(to), "alt {alt}");
        assert_eq!(q.h_in == top.h_in, alt, "alt {alt}: {q:?}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(moved(&s), top);
    }
    let (before, n) = (node(&s, e), undo_len(&s));
    for p in [
        json!({"id": e.0, "index": 99, "x": 0, "y": 0}),
        json!({"id": e.0, "index": i, "x": 0, "y": 0, "handle": 2}),
        json!({"id": e.0, "index": i, "x": 0, "y": 0, "handle": 0, "independent": "yes"}),
    ] {
        for cmd in ["object.mesh.movePoint", "object.envelope.setMeshPoint"] {
            assert!(matches!(s.execute(cmd, &p), Err(EngineError::BadParams { .. })), "{cmd} {p}");
        }
    }
    // A handle and an anchor placed where they are.
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": i, "x": top.h_out.x, "y": top.h_out.y, "handle": 0})).unwrap();
    s.execute("object.envelope.setMeshPoint", &json!({"id": e.0, "index": i, "x": top.p.x, "y": top.p.y})).unwrap();
    s.execute("object.mesh.movePoints", &json!({"id": e.0, "points": [i], "dx": 0, "dy": 0})).unwrap();
    assert_eq!((node(&s, e), undo_len(&s)), (before, n));
}

/// The straight closing segment of an open outline has no handles to move.
#[test]
fn an_open_top_object_has_no_handles_on_its_closing_segment() {
    let mut s = session();
    let a = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap());
    let top = id_of(&s.execute("path.create", &json!({"d": "M100 100 C150 100 250 100 300 100 L300 200 L100 200"})).unwrap());
    s.execute("select.set", &json!({"ids": [a.0, top.0]})).unwrap();
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    assert!(!outline(&s, e).subpaths[0].closed);
    let (before, n) = (node(&s, e), undo_len(&s));
    for cmd in ["object.mesh.movePoint", "object.envelope.setMeshPoint"] {
        for (index, handle) in [(0, 1), (3, 0)] {
            let r = s.execute(cmd, &json!({"id": e.0, "index": index, "handle": handle, "x": 120, "y": 80}));
            assert!(matches!(r, Err(EngineError::BadParams { msg, .. }) if msg.contains("straight closing segment")));
            assert_eq!((node(&s, e), undo_len(&s)), (before.clone(), n));
        }
    }
    let first = outline(&s, e).subpaths[0].anchors[0];
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 0, "handle": 0, "x": 150, "y": 80})).unwrap();
    let moved = outline(&s, e).subpaths[0].anchors[0];
    assert_eq!(moved.h_out, Point::new(150.0, 80.0));
    assert_eq!(moved.h_in, first.h_in);
    assert_eq!(undo_len(&s), n + 1);
}

/// Delete with an anchor of an outline picked removes the anchor and keeps the envelope selected,
/// in one undo step that the journal repeats; the anchors left are unpicked. Too few anchors left
/// is an error that changes nothing, and with every anchor picked the envelope is deleted.
#[test]
fn delete_removes_the_picked_anchors_of_a_top_object() {
    let mut s = session();
    let e = in_top_object(&mut s);
    let n = undo_len(&s);
    s.execute("object.mesh.movePoint", &json!({"id": e.0, "index": 1, "x": 200, "y": 50})).unwrap();
    let bent = node(&s, e);
    click(&mut s, (200.0, 50.0), false);
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(outline_points(&s, e), [(100.0, 100.0), (300.0, 100.0), (300.0, 200.0), (100.0, 200.0)].map(Point::from));
    assert!((drawn(&s, e).y0 - 100.0).abs() < 2.0, "{:?}", drawn(&s, e));
    assert_eq!((undo_len(&s), &s.doc().unwrap().selection.objects), (n + 2, &vec![e]));
    assert!(s.tool_mesh_points().is_none());
    let (cmd, params) = s.journal.last().unwrap().clone();
    assert_eq!((cmd.as_str(), &params["points"]), ("edit.clear", &json!([{"id": e.0, "points": [1]}])));
    let after = node(&s, e);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, e), bent);
    s.execute(&cmd, &params).unwrap();
    assert_eq!(node(&s, e), after, "the journal repeats it with nothing picked");

    // Two of the four left: two anchors make no outline.
    click(&mut s, (100.0, 100.0), false);
    click(&mut s, (300.0, 100.0), true);
    let n = undo_len(&s);
    assert!(s.execute("edit.clear", &json!({})).is_err());
    assert_eq!((node(&s, e), undo_len(&s)), (after, n));
    click(&mut s, (300.0, 200.0), true);
    click(&mut s, (100.0, 200.0), true);
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(e).is_none(), "every anchor picked");

    s.execute("edit.undo", &json!({})).unwrap();
    s.set_tool_option("meshPoints", &json!([]));
    assert!(s.tool_mesh_points().is_none());
    s.execute("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(e).is_none());
    let (cmd, params) = s.journal.last().unwrap().clone();
    assert_eq!((cmd.as_str(), &params["points"]), ("edit.clear", &json!([])));
    s.execute("edit.undo", &json!({})).unwrap();
    click(&mut s, (100.0, 100.0), false);
    assert!(s.tool_mesh_points().is_some_and(|p| p.contains(&(e, 0))));
    s.execute(&cmd, &params).unwrap();
    assert!(s.doc().unwrap().doc.node(e).is_none());
}

#[test]
fn saved_clear_without_points_deletes_the_whole_envelope() {
    let mut s = session();
    let e = in_top_object(&mut s);
    click(&mut s, (100.0, 100.0), false);
    assert!(s.tool_mesh_points().is_some_and(|p| p.contains(&(e, 0))));
    s.replay("edit.clear", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(e).is_none());
}

#[test]
fn delete_refuses_outline_picks_inside_a_selected_group() {
    let mut s = session();
    let e = in_top_object(&mut s);
    let a = id_of(&s.execute("shape.rectangle", &json!({"x": 400, "y": 100, "width": 50, "height": 50})).unwrap());
    s.execute("select.set", &json!({"ids": [e.0, a.0]})).unwrap();
    let g = id_of(&s.execute("object.group", &json!({})).unwrap());
    let before = (node(&s, g), undo_len(&s));
    let err = s.execute("edit.clear", &json!({"points": [{"id": e.0, "index": 1}]})).unwrap_err();
    assert!(err.to_string().contains("`points` names an object inside a selected object"), "{err}");
    assert_eq!((node(&s, g), undo_len(&s)), before);
}

/// Delete with points of a mesh or a warp envelope picked removes the mesh lines through them all in
/// one undo step and keeps the envelope, its content and its selection; a warp becomes a mesh
/// envelope. While the contents are edited, every command that edits the points is an error.
#[test]
fn delete_removes_the_picked_points_of_mesh_and_warp_envelopes() {
    for (cmd, params) in
        [("object.envelope.makeWithMesh", json!({"rows": 4, "cols": 4})), ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 30}))]
    {
        let mut s = session();
        let (a, e) = enveloped(&mut s, cmd, params);
        let before = node(&s, e);
        let grid = vectorcraft_tools::meshedit::grid_of(&before).unwrap().into_owned();
        assert_eq!((grid.rows, grid.cols), (4, 4), "{cmd}");
        s.select_tool("directSelection", ViewInfo::default()).unwrap();
        let n = undo_len(&s);
        // (1, 1) and (2, 3): rows 1 and 2, columns 1 and 3.
        let at = |i: usize| (grid.points[i].p.x, grid.points[i].p.y);
        click(&mut s, at(6), false);
        click(&mut s, at(13), true);
        s.execute("edit.clear", &json!({})).unwrap();
        let (rows, cols, points, _) = mesh(&s, e);
        assert_eq!((rows, cols), (2, 2), "{cmd}");
        let kept: Vec<Point> = [0, 2, 4, 15, 17, 19, 20, 22, 24].iter().map(|i| grid.points[*i].p).collect();
        assert_eq!(points, kept, "{cmd}: the other points stay");
        assert_eq!((undo_len(&s), &s.doc().unwrap().selection.objects), (n + 1, &vec![e]));
        assert!(s.doc().unwrap().doc.node(a).is_some(), "the content stays");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(node(&s, e), before);

        s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
        let (before, n) = (node(&s, e), undo_len(&s));
        for (cmd, p) in [
            ("edit.clear", json!({"meshPoints": [{"id": e.0, "index": 6}]})),
            ("object.mesh.deletePoint", json!({"id": e.0, "index": 6})),
            ("object.mesh.movePoint", json!({"id": e.0, "index": 6, "x": 160, "y": 130})),
            ("object.mesh.movePoints", json!({"id": e.0, "points": [6], "dx": 5, "dy": 5})),
            ("object.mesh.addLine", json!({"id": e.0, "x": 160, "y": 130})),
            ("object.envelope.setMeshPoint", json!({"id": e.0, "index": 6, "x": 160, "y": 130})),
        ] {
            let r = s.execute(cmd, &p);
            assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains("Edit Contents")), "{cmd}: {r:?}");
        }
        assert_eq!((node(&s, e), undo_len(&s)), (before, n));
    }
}

/// The Mesh tool's click on a point of an envelope that is not selected selects the envelope, so
/// Delete removes the lines through that point and leaves the object selected before.
#[test]
fn delete_after_the_mesh_tool_picks_a_point_of_an_unselected_envelope() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}));
    let other = id_of(&s.execute("shape.rectangle", &json!({"x": 400, "y": 400, "width": 20, "height": 20})).unwrap());
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    let at = mesh(&s, e).2[4];
    click(&mut s, (at.x, at.y), false);
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!((mesh(&s, e).0, mesh(&s, e).1), (1, 1));
    assert!(s.doc().unwrap().doc.node(other).is_some());
}

/// Delete takes a mesh envelope's points with the direct-selected anchor of a path in one undo
/// step, and an index past the grid changes neither.
#[test]
fn delete_takes_mesh_points_with_a_paths_anchors() {
    let mut s = session();
    let line = id_of(&s.execute("path.create", &json!({"d": "M400 300 L450 300 L500 300"})).unwrap());
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}));
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": line.0, "anchors": [[0, 2]], "mode": "add"})).unwrap();
    s.execute("object.lock", &json!({"ids": [e.0]})).unwrap();
    let r = s.execute("edit.clear", &json!({"meshPoints": [{"id": e.0, "index": 4}]}));
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg.contains("locked")), "{r:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": line.0, "anchors": [[0, 2]], "mode": "add"})).unwrap();
    let (before, n) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    assert!(s.execute("edit.clear", &json!({"meshPoints": [{"id": e.0, "index": 9}]})).is_err());
    assert_eq!((&s.doc().unwrap().doc, undo_len(&s)), (&before, n));
    s.execute("edit.clear", &json!({"meshPoints": [{"id": e.0, "index": 4}]})).unwrap();
    assert_eq!((mesh(&s, e).0, mesh(&s, e).1, undo_len(&s)), (1, 1, n + 1));
    assert!(s.doc().unwrap().selection.objects.contains(&e), "the envelope stays selected");
    let d = &s.doc().unwrap().doc;
    let left = d.layers[0].children().unwrap().iter().filter_map(|c| c.path_data()).map(|p| p.anchor_count()).sum::<usize>();
    assert_eq!(left, 2, "the line lost its last anchor");
}

/// An index past one envelope's outline fails the whole removal, the other envelope's included.
#[test]
fn delete_with_an_invalid_outline_index_changes_neither_envelope() {
    let mut s = session();
    let e = in_top_object(&mut s);
    let f = in_top_object(&mut s);
    s.execute("select.set", &json!({"ids": [e.0, f.0]})).unwrap();
    let before = (node(&s, e), node(&s, f), undo_len(&s));
    assert!(s.execute("edit.clear", &json!({"points": [{"id": e.0, "index": 1}, {"id": f.0, "index": 99999}]})).is_err());
    assert_eq!((node(&s, e), node(&s, f), undo_len(&s)), before);
}

/// A point deleted or a line added by a command gives the points after it other numbers, so the
/// tool's picked points of that object are unpicked, and those of another object stay picked.
#[test]
fn renumbered_points_of_an_object_are_unpicked() {
    let mut s = session();
    let (_, m) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}));
    let e = in_top_object(&mut s);
    let picks = json!([{"id": m.0, "index": 8}, {"id": e.0, "index": 2}]);
    for (cmd, p, left) in [
        ("object.mesh.deletePoint", json!({"id": e.0, "index": 1}), m),
        ("edit.undo", json!({}), m),
        ("edit.redo", json!({}), m),
        ("object.mesh.addLine", json!({"id": m.0, "x": 130, "y": 120}), e),
        ("object.mesh.deletePoint", json!({"id": m.0, "index": 5}), e),
    ] {
        s.set_tool_option("meshPoints", &picks);
        s.execute(cmd, &p).unwrap();
        let picked = s.tool_mesh_points().unwrap();
        assert!(picked.iter().all(|(id, _)| *id == left) && picked.len() == 1, "{picked:?}");
    }

    let g = id_of(&s.execute("shape.rectangle", &json!({"x": 400, "y": 100, "width": 100, "height": 100})).unwrap());
    s.execute("object.mesh.create", &json!({"ids": [g.0], "rows": 1, "cols": 1})).unwrap();
    s.set_tool_option("meshPoints", &json!([{"id": g.0, "index": 0}, {"id": e.0, "index": 1}]));
    let picked = s.tool_mesh_points().unwrap().clone();
    let NodeKind::Mesh(before) = node(&s, g).kind else { panic!("expected a gradient mesh") };
    let q = before.points[0].p;
    s.execute("object.mesh.addLine", &json!({"id": g.0, "x": q.x, "y": q.y, "color": "#ff0000"})).unwrap();
    let NodeKind::Mesh(after) = node(&s, g).kind else { panic!("expected a gradient mesh") };
    assert_eq!((after.rows, after.cols), (before.rows, before.cols));
    assert_ne!(after.points[0].color, before.points[0].color);
    assert_eq!(s.tool_mesh_points(), Some(&picked));

    // A batch that fails after its first step gives back the document and the picks.
    let (before, add) = (node(&s, g), json!({"command": "object.mesh.addLine", "params": {"id": g.0, "x": 450, "y": 150}}));
    let fails = json!({"commands": [add,{"command": "object.mesh.addLine", "params": {"id": g.0, "x": 900, "y": 900}}]});
    assert!(s.execute("command.batch", &fails).is_err());
    assert_eq!((node(&s, g), s.tool_mesh_points()), (before, Some(&picked)));
    // Steps that work unpick the renumbered mesh alone.
    s.execute("command.batch", &json!({"commands": [add]})).unwrap();
    assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(e, 1)]);
}

/// A batch that removes one line of a mesh and adds another leaves as many points under other numbers, so the picked
/// points are unpicked, by its Undo and its Redo too. A moved point and a moved mesh keep the picks.
#[test]
fn points_numbered_anew_in_a_mesh_of_the_same_size_are_unpicked() {
    let mut s = session();
    let g = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 90})).unwrap());
    s.execute("object.mesh.create", &json!({"ids": [g.0], "rows": 3, "cols": 1})).unwrap();
    let points = |s: &Session| match node(s, g).kind {
        NodeKind::Mesh(m) => (m.rows, m.cols, m.points.iter().map(|q| q.p).collect::<Vec<_>>()),
        k => panic!("{k:?}"),
    };
    let first = points(&s);
    // The line at y = 30 goes, and one at y = 75 comes: point 4 was at y = 60, and is at y = 75.
    let steps = [
        json!({"command": "object.mesh.deletePoint", "params": {"id": g.0, "index": 2}}),
        json!({"command": "object.mesh.addLine", "params": {"id": g.0, "x": 0, "y": 75}}),
    ];
    let picks = json!([{"id": g.0, "index": 4}]);
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    for (command, params) in [("command.batch", json!({"commands": steps})), ("edit.undo", json!({})), ("edit.redo", json!({}))] {
        let before = points(&s);
        s.set_tool_option("meshPoints", &picks);
        assert_eq!(s.tool_mesh_points().map(|picked| picked.len()), Some(1), "{command}");
        s.execute(command, &params).unwrap();
        let after = points(&s);
        assert_eq!((after.0, after.1), (first.0, first.1), "{command}: the size stays");
        assert_ne!(after.2[4], before.2[4], "{command}");
        assert!(s.tool_mesh_points().is_none_or(|picked| picked.is_empty()), "{command}");
    }

    s.set_tool_option("meshPoints", &picks);
    for (command, params) in
        [("object.mesh.movePoint", json!({"id": g.0, "index": 4, "x": 10, "y": 60})), ("object.move", json!({"ids": [g.0], "dx": 0, "dy": 30}))]
    {
        s.execute(command, &params).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(g, 4)], "{command}");
    }

    // The lines at y = 60 and 75 move down by 15 together: the first is now where the second was.
    let both = json!({"id": g.0, "points": [2, 3, 4, 5], "dx": 0, "dy": 15});
    assert_eq!([points(&s).2[2].y, points(&s).2[4].y], [60.0, 75.0]);
    for (command, params) in [("object.mesh.movePoints", both), ("edit.undo", json!({}))] {
        s.execute(command, &params).unwrap();
        assert_eq!(s.tool_mesh_points().unwrap().iter().copied().collect::<Vec<_>>(), [(g, 4)], "{command}");
    }
}

/// A batch that moves a point to where another one was, and that one away, renumbers nothing: the picks stay, for a
/// mesh through its Undo and Redo too. So they do when both ends of a line move to the ends of the next one.
#[test]
fn a_batch_that_only_moves_points_keeps_the_picks() {
    let mut s = session();
    let g = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 90})).unwrap());
    s.execute("object.mesh.create", &json!({"ids": [g.0], "rows": 3, "cols": 1})).unwrap();
    let e = in_top_object(&mut s);
    s.select_tool("directSelection", ViewInfo::default()).unwrap();
    let place = |s: &Session, id: NodeId, i: usize| EditPoints::of(&node(s, id)).unwrap().get(i).unwrap().0;
    let picked = |s: &Session| s.tool_mesh_points().map(|points| points.iter().copied().collect::<Vec<_>>()).unwrap_or_default();
    let step = |id: NodeId, i: usize, x: f64, y: f64| json!({"command": "object.mesh.movePoint", "params": {"id": id.0, "index": i, "x": x, "y": y}});
    // Each point goes to where the point `step` numbers on is, and those there go down by 10.
    for (id, points, by, undone) in [(g, vec![2], 2, true), (g, vec![2, 3], 2, false), (e, vec![1], 1, false)] {
        let mut steps = Vec::new();
        for &i in &points {
            let to = place(&s, id, i + by);
            steps.extend([step(id, i, to.x, to.y), step(id, i + by, to.x, to.y + 10.0)]);
        }
        s.set_tool_option("meshPoints", &json!([{"id": id.0, "index": points[0]}]));
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        assert_eq!(picked(&s), [(id, points[0])], "{id:?} {points:?}");
        for command in ["edit.undo", "edit.redo"].into_iter().filter(|_| undone) {
            s.execute(command, &json!({})).unwrap();
            assert_eq!(picked(&s), [(id, points[0])], "{command}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// A null `points` or `meshPoints` is an error of Clear, with and without a selection, and deletes nothing. A step
/// saved by an older version with a null still plays as one without it.
#[test]
fn clear_refuses_null_points() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}));
    let (before, n) = (node(&s, e), undo_len(&s));
    for selected in [vec![e.0], vec![]] {
        s.execute("select.set", &json!({"ids": selected})).unwrap();
        for key in ["points", "meshPoints"] {
            let r = s.execute("edit.clear", &json!({key: null}));
            assert!(matches!(&r, Err(EngineError::BadParams { .. })), "{key}, {selected:?}: {r:?}");
            assert_eq!((node(&s, e), undo_len(&s)), (before.clone(), n), "{key}, {selected:?}");
        }
    }
    s.execute("select.set", &json!({"ids": [e.0]})).unwrap();
    s.replay("edit.clear", &json!({"points": null})).unwrap();
    assert!(s.doc().unwrap().doc.node(e).is_none());
}

/// The Eyedropper returns held outline picks only while their point numbers still match.
#[test]
fn eyedropper_returns_only_valid_outline_picks() {
    let mut s = session();
    let e = in_top_object(&mut s);
    let v = ViewInfo::default();
    click(&mut s, (300.0, 100.0), false);
    let picked = s.tool_mesh_points().unwrap().clone();
    assert_eq!(picked.iter().copied().collect::<Vec<_>>(), [(e, 2)]);

    s.select_tool("eyedropper", v).unwrap();
    assert!(s.tool_mesh_points().is_none());
    s.execute("object.move", &json!({"ids": [e.0], "dx": 10, "dy": 0})).unwrap();
    s.select_tool("directSelection", v).unwrap();
    assert_eq!(s.tool_mesh_points(), Some(&picked));

    s.select_tool("eyedropper", v).unwrap();
    let params = json!({"id": e.0, "index": 1});
    s.begin_interaction("Delete Point").unwrap();
    s.preview("object.mesh.deletePoint", &params).unwrap();
    assert!(s.tool_options().get("meshPoints").is_none());
    s.cancel_interaction().unwrap();
    s.select_tool("directSelection", v).unwrap();
    assert_eq!(s.tool_mesh_points(), Some(&picked));

    s.select_tool("eyedropper", v).unwrap();
    s.execute("object.mesh.deletePoint", &params).unwrap();
    s.select_tool("directSelection", v).unwrap();
    assert!(s.tool_mesh_points().is_none_or(|points| points.iter().all(|(id, _)| *id != e)));
}

/// Canceling a preview that renumbered an outline's anchors gives back the picks it dropped, and
/// keeping it leaves them dropped. An independent edit that renumbers the baseline leaves them dropped too.
#[test]
fn cancel_restores_points_unpicked_by_a_preview() {
    let mut s = session();
    let e = in_top_object(&mut s);
    click(&mut s, (200.0, 100.0), false);
    let picked = s.tool_mesh_points().unwrap().clone();
    assert_eq!(picked.len(), 1);
    assert!(picked.contains(&(e, 1)));
    let before = node(&s, e);
    let params = json!({"id": e.0, "index": 1});

    s.begin_interaction("Delete Point").unwrap();
    s.preview("edit.clear", &json!({})).unwrap();
    assert_eq!(outline(&s, e).anchor_count(), 4);
    assert!(s.tool_mesh_points().is_none());
    s.preview("edit.clear", &json!({})).unwrap();
    assert_eq!(outline(&s, e).anchor_count(), 4);
    assert!(s.tool_mesh_points().is_none());
    s.cancel_interaction().unwrap();
    assert_eq!(node(&s, e), before);
    assert_eq!(s.tool_mesh_points(), Some(&picked));
    assert_eq!(s.doc().unwrap().selection.objects, vec![e]);

    s.begin_interaction("Delete Point").unwrap();
    s.preview("object.mesh.deletePoint", &params).unwrap();
    s.commit_interaction().unwrap();
    assert_eq!(outline(&s, e).anchor_count(), 4);
    assert!(s.tool_mesh_points().is_none());

    let mut s = session();
    let e = in_top_object(&mut s);
    click(&mut s, (200.0, 100.0), false);
    assert!(s.tool_mesh_points().is_some_and(|p| p.contains(&(e, 1))));
    let n = undo_len(&s);
    s.begin_interaction("Delete Point").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    s.preview("object.mesh.deletePoint", &json!({"id": e.0, "index": 1})).unwrap();
    assert_eq!(outline(&s, e).anchor_count(), 4);
    assert!(s.tool_mesh_points().is_none());
    s.execute("object.mesh.deletePoint", &json!({"id": e.0, "index": 0})).unwrap();
    assert!(s.in_interaction());
    s.cancel_interaction().unwrap();
    assert_eq!(outline_points(&s, e), [(200.0, 100.0), (300.0, 100.0), (300.0, 200.0), (100.0, 200.0)].map(Point::from));
    assert_eq!(undo_len(&s), n + 1);
    assert!(s.tool_mesh_points().is_none());
}

/// Delete takes the picked anchors of an outline, the direct-selected anchors of a path and an
/// object selected whole in one undo step. `points` is refused with `ids` and for other objects.
#[test]
fn delete_takes_outline_anchors_with_the_rest_of_the_selection() {
    let mut s = session();
    let whole = id_of(&s.execute("shape.rectangle", &json!({"x": 400, "y": 100, "width": 50, "height": 50})).unwrap());
    let line = id_of(&s.execute("path.create", &json!({"d": "M400 300 L450 300 L500 300"})).unwrap());
    let e = in_top_object(&mut s);
    let points = json!([{"id": e.0, "index": 1}]);
    let bad =
        [json!({"points": points, "ids": [e.0]}), json!({"points": [{"id": whole.0, "index": 0}]}), json!({"points": [{"id": e.0, "points": []}]})];
    for p in bad {
        assert!(s.execute("edit.clear", &p).is_err(), "{p}");
    }
    let start = s.doc().unwrap().doc.clone();
    let n = undo_len(&s);
    // Named with nothing selected, the anchor goes and its envelope is selected.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("edit.clear", &json!({"points": points})).unwrap();
    assert_eq!((outline(&s, e).anchor_count(), s.doc().unwrap().selection.objects.clone()), (4, vec![e]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, start);
    s.execute("select.set", &json!({"ids": [whole.0, e.0]})).unwrap();
    s.execute("edit.clear", &json!({"points": points})).unwrap();
    assert!(s.doc().unwrap().doc.node(whole).is_none());
    assert_eq!((outline(&s, e).anchor_count(), undo_len(&s)), (4, n + 1));
    assert_eq!(s.doc().unwrap().selection.objects, vec![e]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, start);

    s.execute("select.set", &json!({"ids": [whole.0, e.0]})).unwrap();
    s.execute("select.anchors", &json!({"id": line.0, "anchors": [[0, 2]], "mode": "add"})).unwrap();
    s.execute("edit.clear", &json!({"points": points})).unwrap();
    assert!(s.doc().unwrap().doc.node(whole).is_none());
    assert_eq!((outline(&s, e).anchor_count(), undo_len(&s)), (4, n + 1));
    assert!(s.doc().unwrap().selection.objects.contains(&e), "the envelope stays selected");
    let d = &s.doc().unwrap().doc;
    let rest = d.layers[0].children().unwrap().iter().filter_map(|c| c.path_data()).map(|p| p.anchor_count()).sum::<usize>();
    assert_eq!(rest, 2, "the line lost its last anchor");
}

/// The Mesh tool drags an outline's anchor and Alt-click removes one; a click inside adds no line.
/// An outside command that removes an anchor ends a drag in progress.
#[test]
fn the_mesh_tool_edits_a_top_objects_anchors() {
    let mut s = session();
    let e = in_top_object(&mut s);
    s.select_tool("mesh", ViewInfo::default()).unwrap();
    drag(&mut s, (200.0, 100.0), (200.0, 70.0), vectorcraft_tools::Mods::default());
    assert_eq!(outline_points(&s, e)[1], Point::new(200.0, 70.0));
    let before = node(&s, e);
    click(&mut s, (200.0, 150.0), false);
    assert_eq!(node(&s, e), before, "no line through a top object");
    // The drag's anchor numbers stop fitting the outline.
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, 300.0, 200.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 320.0, 220.0), v).unwrap();
    assert!(s.tool_mesh_points().unwrap().contains(&(e, 3)));
    s.execute("object.mesh.deletePoint", &json!({"id": e.0, "index": 1})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 330.0, 230.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 330.0, 230.0), v).unwrap();
    assert_eq!(outline_points(&s, e), [(100.0, 100.0), (300.0, 100.0), (300.0, 200.0), (100.0, 200.0)].map(Point::from));
    assert!(s.tool_mesh_points().is_none_or(|picked| picked.iter().all(|(id, _)| *id != e)));
    let alt = vectorcraft_tools::Mods { alt: true, ..Default::default() };
    let n = undo_len(&s);
    drag(&mut s, (300.0, 200.0), (300.0, 200.0), alt);
    assert_eq!((outline(&s, e).anchor_count(), undo_len(&s)), (3, n + 1));
    assert!(s.execute("object.mesh.deletePoint", &json!({"id": e.0, "index": 0})).is_err(), "three anchors are the fewest");
    assert!(s.execute("object.mesh.deletePoint", &json!({"id": e.0, "index": 3})).is_err());
    assert_eq!(undo_len(&s), n + 1);
}

#[test]
fn reset_with_mesh_keeps_the_warp_shape_along_the_grid() {
    let mut s = session();
    let (_, e) = enveloped(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 60}));
    let warp = EnvelopeMap::of(&node(&s, e)).unwrap().surface_mesh(2, 2, vectorcraft_color::Color::BLACK);
    s.execute("object.envelope.resetWithMesh", &json!({"rows": 2, "cols": 2})).unwrap();
    let (_, _, points, handles) = mesh(&s, e);
    for (q, (p, h)) in warp.points.iter().zip(points.iter().zip(&handles)) {
        assert!(q.p.distance(*p) < 1e-9 && q.handles == *h);
    }
}

/// Type in an envelope goes with it when it is reflected, rotated or sheared, by itself or with its
/// group: where the envelope puts each place of the type moves as the type's own frame does. With a top
/// object whose corners lie on anchors and one whose corners lie inside curves, as with a warp and a
/// mesh (#16208).
#[test]
fn the_contents_of_an_envelope_turn_with_it() {
    let tops = ["M80 90 L330 120 L300 260 L90 230 Z", "M80 170 C80 60 330 60 330 170 C330 280 80 280 80 170 Z"];
    let makers = [
        ("object.envelope.makeWithTopObject", json!({}), Some(tops[0])),
        ("object.envelope.makeWithTopObject", json!({}), Some(tops[1])),
        ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 40}), None),
        ("object.envelope.makeWithMesh", json!({"rows": 2, "cols": 2}), None),
    ];
    let turns = [
        ("object.reflect", json!({"axis": "vertical"})),
        ("object.reflect", json!({"axis": "horizontal"})),
        ("object.rotate", json!({"angle": 90})),
        ("object.rotate", json!({"angle": 180})),
        ("object.rotate", json!({"angle": 25})),
        ("object.shear", json!({"angle": 30})),
        ("object.transformEach", json!({"rotate": 180})),
        ("object.transformEach", json!({"reflectX": true})),
    ];
    for (make, params, top) in &makers {
        for (turn, by) in &turns {
            for grouped in [false, true] {
                let what = format!("{make} {top:?}, {turn} {by}, grouped: {grouped}");
                let mut s = session();
                let t = id_of(&s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Turn", "size": 72})).unwrap());
                let mut ids = vec![t.0];
                ids.extend(top.map(|d| id_of(&s.execute("path.create", &json!({ "d": d })).unwrap()).0));
                s.execute("select.set", &json!({ "ids": ids })).unwrap();
                let e = id_of(&s.execute(make, params).unwrap());
                if grouped {
                    s.execute("object.group", &json!({})).unwrap();
                }
                let frame = |s: &Session| match node(s, t).kind {
                    NodeKind::Text(t) => t.xf,
                    k => panic!("{k:?}"),
                };
                let places = [(110.0, 150.0), (150.0, 190.0), (230.0, 160.0), (180.0, 140.0)].map(Point::from);
                let (was, before) = (frame(&s), node(&s, e));
                let map = EnvelopeMap::of(&before).unwrap();
                s.execute(turn, by).unwrap();
                let (moved, after) = (frame(&s) * was.inverse(), node(&s, e));
                assert_ne!(moved, Affine::IDENTITY, "{what}");
                let turned = EnvelopeMap::of(&after).unwrap();
                let off = places.map(|p| turned.map(moved * p).distance(moved * map.map(p))).into_iter().fold(0.0, f64::max);
                assert!(off < 0.01, "{what}: the contents are {off} pt off");
            }
        }
    }
}

/// The corner axes, corners and point map of a top object envelope of type in `s`, made with outline
/// `d` and then set to how files from before the axes hold it.
fn upright_envelope(s: &mut Session, d: &str) -> NodeId {
    let t = id_of(&s.execute("text.create", &json!({"x": 100, "y": 200, "text": "Turn", "size": 72})).unwrap());
    let top = id_of(&s.execute("path.create", &json!({ "d": d })).unwrap());
    s.execute("select.set", &json!({"ids": [t.0, top.0]})).unwrap();
    let e = id_of(&s.execute("object.envelope.makeWithTopObject", &json!({})).unwrap());
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(e).unwrap();
    let NodeKind::Envelope { kind, .. } = &mut n.kind else { panic!("expected an envelope") };
    let EnvelopeKind::TopObject { corners, axes, .. } = &mut **kind else { panic!("expected a top object envelope") };
    (*corners, *axes) = (None, None);
    e
}

/// Turning a live shape, parametric shape or symbol instance turns the contents of a legacy envelope in its linked mask.
#[test]
fn turning_an_object_turns_its_linked_envelope_mask_contents() {
    use std::sync::Arc;
    use vectorcraft_doc::OpacityMask;

    // Three noncollinear anchors give a frame for measuring the outline's transform.
    let outline_frame = |n: &Node| {
        let NodeKind::Envelope { kind, .. } = &n.kind else { panic!("expected an envelope") };
        let EnvelopeKind::TopObject { path, .. } = &**kind else { panic!("expected a top object envelope") };
        let anchors = &path.subpaths[0].anchors;
        let [p, q, r] = [0, 1, 2].map(|i| anchors[i].p);
        let (x, y) = (q - p, r - p);
        Affine::new([x.x, x.y, y.x, y.y, p.x, p.y])
    };
    for (cmd, mut params) in [
        ("object.setLiveShape", json!({"rectangleAngle": 180})),
        ("addon.pathtools.shape.set", json!({"rotation": 180})),
        // At full intensity, repeated samples at the instance center add up to about half a turn.
        ("symbol.adjust", json!({"tool": "spin", "points": vec![[200, 150]; 63], "intensity": 10})),
    ] {
        let mut s = session();
        let e = upright_envelope(&mut s, "M80 90 L330 120 L300 260 L90 230 Z");
        let id = if cmd == "addon.pathtools.shape.set" {
            id_of(&s.execute("addon.pathtools.shape.create", &json!({"kind": "rectangle", "center": [200, 150]})).unwrap())
        } else {
            let rect = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap());
            if cmd == "symbol.adjust" { id_of(&s.execute("symbol.new", &json!({"ids": [rect.0], "name": "Tile"})).unwrap()) } else { rect }
        };
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let before = Arc::unwrap_or_clone(d.remove(e).unwrap());
        d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(before.clone(), true)));
        if cmd != "symbol.adjust" {
            params["id"] = json!(id.0);
        }
        s.execute(cmd, &params).unwrap();

        let turned = node(&s, id);
        let after = turned.extras().mask.as_ref().unwrap().art.as_ref();
        let (was, now) = (outline_frame(&before), outline_frame(after));
        assert!(now.as_coeffs()[0] < 0.0 && was.as_coeffs()[0] > 0.0, "{cmd}: the outline turns");
        let turn = now * was.inverse();
        let (before, after) = (EnvelopeMap::of(&before).unwrap(), EnvelopeMap::of(after).unwrap());
        for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.3, 0.6), (1.0, 1.0)] {
            let want = turn * before.at(u, v);
            assert!(after.at(u, v).distance(want) < 0.01, "{cmd} ({u}, {v}): {:?}, expected {want:?}", after.at(u, v));
        }
    }
}

/// An envelope saved before top objects had corner axes looks as it did when art is placed turned to be
/// drawn, also after a stretch, and its contents turn with it once it is turned by an edit, whichever
/// way it was turned before.
#[test]
fn an_older_top_object_envelope_keeps_its_look_until_it_is_turned() {
    for d in ["M80 90 L330 120 L300 260 L90 230 Z", "M80 170 C80 60 330 60 330 170 C330 280 80 280 80 170 Z"] {
        let mut s = session();
        let e = upright_envelope(&mut s, d);
        s.execute("object.scale", &json!({"sx": 150, "sy": 80})).unwrap();
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(e).unwrap();
        n.transform(Affine::rotate_about(std::f64::consts::PI, Point::new(200.0, 170.0)), false);
        let placed = node(&s, e);
        let map = EnvelopeMap::of(&placed).unwrap();
        // Upright: the top left of the contents, now at the bottom right, is still drawn at the top left.
        assert!(map.at(0.0, 0.0).x < 200.0 && map.at(0.0, 0.0).y < 170.0, "{d}: {:?}", map.at(0.0, 0.0));
        s.execute("object.reflect", &json!({"axis": "vertical"})).unwrap();
        let turned = node(&s, e);
        let (b, after) = (turned.geometric_bounds().unwrap(), EnvelopeMap::of(&turned).unwrap());
        for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.3, 0.6), (1.0, 1.0)] {
            let was = map.at(u, v);
            let want = Point::new(b.x0 + b.x1 - was.x, was.y);
            assert!(after.at(u, v).distance(want) < 0.01, "{d}, ({u}, {v}): {:?}, not {want:?}", after.at(u, v));
        }
    }
}

/// The contents of an envelope saved before top objects had corner axes turn with it in the turned copies
/// of Step and Repeat, and under Free Distort and a turn by Replace Art.
#[test]
fn an_older_top_object_envelopes_contents_turn_with_every_edit_that_turns_it() {
    let edits = [
        ("object.stepAndRepeat", json!({"columns": 2, "rotate": "columns"})),
        // Each corner of the box goes to the opposite one: half a turn.
        ("object.distort", json!({"from": [80, 90, 330, 260], "corners": [[330, 260], [80, 260], [80, 90], [330, 90]]})),
        ("art.replace", json!({"objectType": "envelope", "rotateDeg": 180})),
    ];
    for d in ["M80 90 L330 120 L300 260 L90 230 Z", "M80 170 C80 60 330 60 330 170 C330 280 80 280 80 170 Z"] {
        for (cmd, params) in &edits {
            let mut s = session();
            let e = upright_envelope(&mut s, d);
            let before = node(&s, e);
            let r = s.execute(cmd, params).unwrap();
            let turned = if *cmd == "object.stepAndRepeat" { NodeId(r["ids"][1].as_u64().unwrap()) } else { e };
            let turned = node(&s, turned);
            let (was, now) = (before.geometric_bounds().unwrap(), turned.geometric_bounds().unwrap());
            let (map, after) = (EnvelopeMap::of(&before).unwrap(), EnvelopeMap::of(&turned).unwrap());
            for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.3, 0.6), (1.0, 1.0)] {
                let p = map.at(u, v);
                let want = Point::new(now.x1 - (p.x - was.x0), now.y1 - (p.y - was.y0));
                assert!(after.at(u, v).distance(want) < 0.01, "{cmd}, {d}, ({u}, {v}): {:?}, not {want:?}", after.at(u, v));
            }
        }
    }
}

/// An envelope with stored corners and no corner axes, as an older file can hold it: a shear takes the
/// contents along a side made of segments in different directions, and the contents stay turned when the
/// anchor at one of the corners is removed.
#[test]
fn an_envelope_with_stored_corners_goes_with_a_shear_and_stays_turned_without_a_corner_anchor() {
    let mut s = session();
    let e = upright_envelope(&mut s, "M80 90 L140 60 L330 120 L300 260 L90 230 Z");
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(e).unwrap();
    let NodeKind::Envelope { kind, .. } = &mut n.kind else { panic!("expected an envelope") };
    let EnvelopeKind::TopObject { corners, .. } = &mut **kind else { panic!("expected a top object envelope") };
    *corners = Some([0, 2, 3, 4]);
    let before = node(&s, e);
    let map = EnvelopeMap::of(&before).unwrap();
    // Half a turn and a shear.
    let m = [-1.0, 0.0, -0.6, -1.0, 600.0, 400.0];
    s.execute("object.transform", &json!({ "matrix": m })).unwrap();
    let turned = node(&s, e);
    let after = EnvelopeMap::of(&turned).unwrap();
    let m = Affine::new(m);
    for (u, v) in [(0.0, 0.0), (0.3, 0.0), (0.6, 0.2), (1.0, 1.0)] {
        let want = m * map.at(u, v);
        assert!(after.at(u, v).distance(want) < 0.01, "({u}, {v}): {:?}, not {want:?}", after.at(u, v));
    }
    s.execute("object.mesh.deletePoint", &json!({"id": e.0, "index": 0})).unwrap();
    let without = node(&s, e);
    let after = EnvelopeMap::of(&without).unwrap();
    // In the outline before the turn, whose box is centered on (205, 160).
    let [first, last] = [(0.0, 0.0), (1.0, 1.0)].map(|(u, v)| m.inverse() * after.at(u, v));
    assert!(first.x < 205.0 && first.y < 160.0 && last.x > 205.0 && last.y > 160.0, "{first:?}, {last:?}");
}
