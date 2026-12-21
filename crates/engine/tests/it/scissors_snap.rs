//! Scissors receives the view's Smart Guides setting and keeps the split endpoint selected.

use craft_geom::{Affine, PathData, Point};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::{Overlay, PointerEvent, PointerKind};

fn path(session: &Session, id: NodeId) -> PathData {
    session.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
}

/// Pixel Preview disables Smart Guides at the Session boundary, rather than asking the tool to
/// interpret that view option. A selected rectangle wins the cut over the crossing line above it.
#[test]
fn scissors_snap_follows_pixel_preview_and_restores_the_cut_selection() {
    let mut observed = Vec::new();
    for pixel_preview in [false, true] {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let rectangle =
            NodeId(session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
        let crossing = NodeId(session.execute("shape.line", &json!({"x1": 145, "y1": 90, "x2": 165, "y2": 130})).unwrap()["id"].as_u64().unwrap());
        session.execute("select.set", &json!({"ids": [rectangle.0]})).unwrap();
        let view = ViewInfo { pixel_preview, ..ViewInfo::default() };
        session.select_tool("scissors", view).unwrap();
        let original = path(&session, rectangle);
        let line = path(&session, crossing);
        let selection_before = session.doc().unwrap().selection.clone();
        let undo_before = session.doc().unwrap().history.undo.len();
        assert!(original.is_closed());

        session.pointer(&PointerEvent::new(PointerKind::Move, 152.0, 101.5), view).unwrap();
        let intersection = session.overlays(view).iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "intersect"));
        for kind in [PointerKind::Down, PointerKind::Up] {
            session.pointer(&PointerEvent::new(kind, 152.0, 101.5), view).unwrap();
        }

        let opened = path(&session, rectangle);
        assert_eq!(opened.subpaths.len(), 1);
        assert!(!opened.is_closed());
        let anchors = &opened.subpaths[0].anchors;
        assert_eq!(anchors.len(), 6);
        let cut = anchors.first().unwrap().p;
        assert_eq!(anchors.last().unwrap().p, cut, "the cut ends coincide");
        let selected = &session.doc().unwrap().selection;
        assert_eq!(selected.objects, [rectangle]);
        assert_eq!(selected.anchors.len(), 1);
        assert_eq!(selected.partial(rectangle).unwrap().iter().copied().collect::<Vec<_>>(), [(0, 0)]);
        assert!(selected.segments.is_empty(), "one cut endpoint, not a segment, is selected");
        let selection_after = selected.clone();
        assert_eq!(path(&session, crossing), line);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);

        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&session, rectangle), original);
        assert_eq!(path(&session, crossing), line);
        assert_eq!(session.doc().unwrap().selection, selection_before);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(path(&session, rectangle), opened);
        assert_eq!(path(&session, crossing), line);
        assert_eq!(session.doc().unwrap().selection, selection_after);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);
        observed.push((pixel_preview, cut, intersection));
    }

    // Observe both producer rows before checking the original failure: without Scissors snapping,
    // Smart Guides on cuts at (152, 100), rather than the intersection at (150, 100).
    for (pixel_preview, cut, intersection) in observed {
        let expected = Point::new(if pixel_preview { 152.0 } else { 150.0 }, 100.0);
        assert!(cut.distance(expected) < 1e-6, "Pixel Preview {pixel_preview}: cut {cut:?}, expected {expected:?}");
        assert_eq!(intersection, !pixel_preview, "Pixel Preview {pixel_preview}: intersection feedback");
    }
}

/// A command that ends an actual drag must settle its deferred move before Scissors reads the
/// document. Real-time drawing is the control: both routes cut the same moved geometry.
#[test]
fn scissors_cuts_after_a_command_settles_a_deferred_move() {
    for real_time_drawing in [true, false] {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        let rectangle =
            NodeId(session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
        let crossing = NodeId(session.execute("shape.line", &json!({"x1": 185, "y1": 110, "x2": 205, "y2": 150})).unwrap()["id"].as_u64().unwrap());
        session.execute("select.set", &json!({"ids": [rectangle.0]})).unwrap();
        session.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time_drawing})).unwrap();
        let drag_view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
        session.select_tool("selection", drag_view).unwrap();
        let original = path(&session, rectangle);
        let moved = original.transformed(Affine::translate((40.0, 20.0)));
        let line = path(&session, crossing);
        let undo_before = session.doc().unwrap().history.undo.len();

        session.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 150.0), drag_view).unwrap();
        session.pointer(&PointerEvent::new(PointerKind::Drag, 190.0, 170.0), drag_view).unwrap();
        assert!(session.in_interaction(), "the pointer drag is still held");
        if real_time_drawing {
            assert_eq!(path(&session, rectangle), moved);
            assert!(!session.interaction_unapplied(), "the real-time preview is already applied");
        } else {
            assert_eq!(path(&session, rectangle), original, "the non-real-time drag has not changed the stored geometry yet");
            assert!(session.interaction_unapplied(), "an actual Selection move is pending");
            let state = session.doc().unwrap();
            let (command, params) = state.interaction.as_ref().unwrap().preview.as_ref().unwrap();
            assert_eq!(command, "object.transform");
            let matrix: Vec<f64> = params["matrix"].as_array().unwrap().iter().map(|value| value.as_f64().unwrap()).collect();
            assert_eq!(matrix, [1.0, 0.0, 0.0, 1.0, 40.0, 20.0], "the pending move keeps its exact translation");
        }
        // command.batch settles the interaction before its steps; selecting the same object
        // changes no geometry and adds no separate undo step.
        session
            .execute(
                "command.batch",
                &json!({
                    "label": "Keep selection", "commands": [{"command": "select.set", "params": {"ids": [rectangle.0]}}]
                }),
            )
            .unwrap();
        assert!(!session.in_interaction());
        assert_eq!(path(&session, rectangle), moved, "the command keeps the pending move: real-time={real_time_drawing}");
        assert!(path(&session, rectangle).is_closed());
        assert_eq!(path(&session, crossing), line);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);

        // Finish the physical gesture before changing tools. Releasing after the command has
        // settled it must neither repeat the transform nor discard its committed geometry.
        session.pointer(&PointerEvent::new(PointerKind::Up, 190.0, 170.0), drag_view).unwrap();
        assert!(!session.in_interaction());
        assert_eq!(path(&session, rectangle), moved, "release keeps exactly one move");
        assert_eq!(path(&session, crossing), line);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);

        let cut_view = ViewInfo::default();
        session.select_tool("scissors", cut_view).unwrap();
        session.pointer(&PointerEvent::new(PointerKind::Move, 192.0, 121.5), cut_view).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            session.pointer(&PointerEvent::new(kind, 192.0, 121.5), cut_view).unwrap();
        }
        let opened = path(&session, rectangle);
        assert!(!opened.is_closed());
        let anchors = &opened.subpaths[0].anchors;
        let cut = anchors.first().unwrap().p;
        assert!(cut.distance(Point::new(190.0, 120.0)) < 1e-6, "the current moved path snaps to its intersection");
        assert_eq!(anchors.last().unwrap().p, cut);
        assert_eq!(path(&session, crossing), line);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 2);
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&session, rectangle), moved, "undoing the cut retains the earlier settled move");
        assert_eq!(path(&session, crossing), line);
        assert_eq!(session.doc().unwrap().selection.objects, [rectangle]);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);
    }
}

/// Real Session composition: the hovered feedback must be the endpoint the actual split creates,
/// while the selected crossing owner, history and Undo/Redo contracts remain intact.
#[test]
fn review_8655_scissors_session_feedback_is_the_committed_cut_endpoint() {
    let mut observed = Vec::new();
    for pixel_preview in [true, false] {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width":800,"height":600})).unwrap();
        let rectangle =
            NodeId(session.execute("shape.rectangle", &json!({"x":100,"y":100,"width":100,"height":100})).unwrap()["id"].as_u64().unwrap());
        let crossing = NodeId(session.execute("shape.line", &json!({"x1":145,"y1":90,"x2":165,"y2":130})).unwrap()["id"].as_u64().unwrap());
        session.execute("select.set", &json!({"ids":[rectangle.0]})).unwrap();
        let view = ViewInfo { pixel_preview, ..ViewInfo::default() };
        session.select_tool("scissors", view).unwrap();
        let original = path(&session, rectangle);
        let other = path(&session, crossing);
        let selection_before = session.doc().unwrap().selection.clone();
        let undo_before = session.doc().unwrap().history.undo.len();
        let raw = Point::new(152.0, 101.5);
        session.pointer(&PointerEvent::new(PointerKind::Move, raw.x, raw.y), view).unwrap();
        let overlays = session.overlays(view);
        let markers: Vec<_> = overlays
            .iter()
            .filter_map(|o| match o {
                Overlay::Anchor { p, color, filled: false, size } if *color == vectorcraft_tools::draw2::FEEDBACK && *size == 7.0 => Some(*p),
                _ => None,
            })
            .collect();
        let intersection = overlays.iter().any(|o| matches!(o, Overlay::Label { text, .. } if text == "intersect"));
        assert_eq!(intersection, !pixel_preview, "CONTROL: native view boundary retains Smart Guides policy");
        for kind in [PointerKind::Down, PointerKind::Up] {
            session.pointer(&PointerEvent::new(kind, raw.x, raw.y), view).unwrap();
        }
        let opened = path(&session, rectangle);
        assert!(!opened.is_closed());
        let anchors = &opened.subpaths[0].anchors;
        assert_eq!(anchors.len(), 6);
        let cut = anchors[0].p;
        assert_eq!(anchors.last().unwrap().p, cut);
        let expected = Point::new(if pixel_preview { 152.0 } else { 150.0 }, 100.0);
        assert!(cut.distance(expected) < 1e-6, "CONTROL: actual cut geometry respects view snapping");
        assert!(cut.distance(raw) > 1.0, "CONTROL: feedback is projected to the path, not raw input");
        let selection_after = session.doc().unwrap().selection.clone();
        assert_eq!(selection_after.objects, [rectangle]);
        assert_eq!(selection_after.partial(rectangle).unwrap().iter().copied().collect::<Vec<_>>(), [(0, 0)]);
        assert!(selection_after.segments.is_empty());
        assert_eq!(path(&session, crossing), other);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);
        assert!(
            session.overlays(view).iter().all(|o| !matches!(o, Overlay::Anchor { color, filled:false, size, .. }
            if *color == vectorcraft_tools::draw2::FEEDBACK && *size == 7.0)),
            "CONTROL: Up clears cut feedback"
        );
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(path(&session, rectangle), original);
        assert_eq!(path(&session, crossing), other);
        assert_eq!(session.doc().unwrap().selection, selection_before);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(path(&session, rectangle), opened);
        assert_eq!(path(&session, crossing), other);
        assert_eq!(session.doc().unwrap().selection, selection_after);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);
        observed.push((pixel_preview, markers, cut));
    }
    let endpoint_controls = review_8655_session_endpoint_controls();
    for (pixel_preview, markers, cut) in observed {
        assert_eq!(markers.len(), 1, "REGRESSION: Pixel Preview{pixel_preview} needs one hollow7px FEEDBACK anchor");
        assert!(markers[0].distance(cut) < 1e-6, "REGRESSION: preview{markers:?} must mark the actual committed endpoint{cut:?}");
    }
    for (markers, cut) in endpoint_controls {
        assert_eq!(markers.len(), 1, "a successful interior/canonicalized cut has one marker");
        assert!(markers[0].distance(cut) < 1e-6, "marker{markers:?} must equal the actual Engine cut{cut:?}");
    }
}

fn review_8655_session_nearest_markers(overlays: &[Overlay]) -> Vec<Point> {
    overlays
        .iter()
        .filter_map(|o| match o {
            Overlay::Anchor { p, color, filled: true, size } if *color == vectorcraft_tools::draw2::FEEDBACK && *size == 7.0 => Some(*p),
            _ => None,
        })
        .collect()
}

/// With Highlight Nearest Scissors Cut Point on, hovering away from a path highlights the
/// nearest point that could be cut (solid); a press there cuts nothing and adds no undo
/// step, and at an open path's end within reach nothing is marked.
#[test]
fn scissors_pref_on_highlights_the_nearest_point_and_press_away_cuts_nothing() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width":800,"height":600})).unwrap();
    let rectangle = NodeId(session.execute("shape.rectangle", &json!({"x":100,"y":100,"width":100,"height":100})).unwrap()["id"].as_u64().unwrap());
    session.execute("shape.line", &json!({"x1":100,"y1":300,"x2":200,"y2":300})).unwrap();
    session.execute("select.set", &json!({"ids":[rectangle.0]})).unwrap();
    let mut prefs = session.prefs.clone();
    prefs.highlight_nearest_scissors_cut = true;
    session.apply_prefs(prefs);
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let document = json!(session.doc().unwrap().doc.as_ref());
    let undo = session.doc().unwrap().history.undo.len();

    session.pointer(&PointerEvent::new(PointerKind::Move, 150.0, 92.0), view).unwrap();
    let overlays = session.overlays(view);
    let nearest = review_8655_session_nearest_markers(&overlays);
    assert_eq!(nearest.len(), 1, "{nearest:?}");
    assert!(nearest[0].distance(Point::new(150.0, 100.0)) < 1e-6, "{nearest:?}");
    assert!(review_8655_session_markers(&overlays).is_empty(), "no cut is under the pointer");
    for kind in [PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, 150.0, 92.0), view).unwrap();
    }
    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document, "a press away from a path cuts nothing");
    assert_eq!(session.doc().unwrap().history.undo.len(), undo, "and adds no undo step");

    session.pointer(&PointerEvent::new(PointerKind::Move, 100.0, 300.0), view).unwrap();
    let overlays = session.overlays(view);
    assert!(review_8655_session_nearest_markers(&overlays).is_empty(), "a refused point within reach marks nothing");
    assert!(review_8655_session_markers(&overlays).is_empty());
}

/// A click snapped to where another path's anchor sits on a horizontal line cuts the line (#11788):
/// under the open end of a vertical line, which cannot be cut, whether the horizontal line is
/// selected or not, and, when the horizontal line is selected, under the middle anchor of a V.
#[test]
fn scissors_cuts_the_path_under_another_paths_anchor() {
    let junction = Point::new(150.0, 300.0);
    for (other_d, select_line) in [("M150 200 L150 300", true), ("M150 200 L150 300", false), ("M130 250 L150 300 L170 250", true)] {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width":800,"height":600})).unwrap();
        let line = NodeId(session.execute("shape.line", &json!({"x1":100,"y1":300,"x2":200,"y2":300})).unwrap()["id"].as_u64().unwrap());
        let other = NodeId(session.execute("path.create", &json!({"d": other_d})).unwrap()["id"].as_u64().unwrap());
        let ids: Vec<u64> = if select_line { vec![line.0] } else { vec![] };
        session.execute("select.set", &json!({"ids": ids})).unwrap();
        let view = ViewInfo::default();
        session.select_tool("scissors", view).unwrap();
        let other_before = path(&session, other);
        let undo_before = session.doc().unwrap().history.undo.len();

        // The pointer is off the junction; Smart Guides snap it there.
        let raw = Point::new(150.8, 300.9);
        session.pointer(&PointerEvent::new(PointerKind::Move, raw.x, raw.y), view).unwrap();
        let markers = review_8655_session_markers(&session.overlays(view));
        for kind in [PointerKind::Down, PointerKind::Up] {
            session.pointer(&PointerEvent::new(kind, raw.x, raw.y), view).unwrap();
        }

        let case = format!("{other_d}, line selected: {select_line}");
        assert_eq!(path(&session, other), other_before, "{case}: the other path is not cut");
        let left = path(&session, line);
        assert_eq!(left.subpaths[0].anchors.len(), 2, "{case}");
        assert!(left.subpaths[0].anchors[1].p.distance(junction) < 1e-6, "{case}: the line ends at the cut");
        let right_id = session.doc().unwrap().selection.objects[0];
        assert!(right_id != line && right_id != other, "{case}: the cut makes a new piece");
        assert!(path(&session, right_id).subpaths[0].anchors[0].p.distance(junction) < 1e-6, "{case}: the new piece starts at the cut");
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1, "{case}");
        assert_eq!(markers.len(), 1, "{case}: the hover marks the cut");
        assert!(markers[0].distance(junction) < 1e-6, "{case}");
    }
}

/// An open endpoint cannot mask a cuttable segment in another subpath of the same object.
#[test]
fn scissors_cuts_a_subpath_under_another_subpaths_endpoint() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = NodeId(session.execute("path.create", &json!({"d": "M150 200 L150 300 M100 300 L200 300"})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let view = ViewInfo::default();
    session.select_tool("scissors", view).unwrap();
    let original = path(&session, id);
    let undo_before = session.doc().unwrap().history.undo.len();
    let junction = Point::new(150.0, 300.0);

    for kind in [PointerKind::Move, PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, junction.x, junction.y), view).unwrap();
    }

    let result = path(&session, id);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);
    assert_eq!(result.subpaths.len(), 3, "both cut pieces remain in the original object");
    assert_eq!(result.subpaths[0].anchors, original.subpaths[0].anchors);
    for (piece, start, end) in [(&result.subpaths[1], Point::new(100.0, 300.0), junction), (&result.subpaths[2], junction, Point::new(200.0, 300.0))]
    {
        assert!(!piece.closed);
        assert_eq!(piece.anchors.len(), 2);
        assert!(piece.anchors[0].p.distance(start) < 1e-6);
        assert!(piece.anchors[1].p.distance(end) < 1e-6);
    }
}

/// With nothing selected, a cuttable anchor wins over a segment of a higher path at the same point.
#[test]
fn scissors_cuts_an_unselected_anchor_under_another_paths_segment() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width":800,"height":600})).unwrap();
    let v = NodeId(session.execute("path.create", &json!({"d": "M130 250 L150 300 L170 250"})).unwrap()["id"].as_u64().unwrap());
    let line = NodeId(session.execute("shape.line", &json!({"x1":100,"y1":300,"x2":200,"y2":300})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": []})).unwrap();
    let view = ViewInfo::default();
    session.select_tool("scissors", view).unwrap();
    let line_before = path(&session, line);
    let undo_before = session.doc().unwrap().history.undo.len();
    let junction = Point::new(150.0, 300.0);

    session.pointer(&PointerEvent::new(PointerKind::Move, junction.x, junction.y), view).unwrap();
    let markers = review_8655_session_markers(&session.overlays(view));
    for kind in [PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, junction.x, junction.y), view).unwrap();
    }

    assert_eq!(path(&session, line), line_before, "the higher line is unchanged");
    let left = path(&session, v);
    assert_eq!(left.subpaths[0].anchors.len(), 2);
    assert!(left.subpaths[0].anchors.last().unwrap().p.distance(junction) < 1e-6, "the V ends at its middle anchor");
    let right_id = session.doc().unwrap().selection.objects[0];
    assert!(right_id != v && right_id != line, "the cut makes a new piece");
    let right = path(&session, right_id);
    assert_eq!(right.subpaths[0].anchors.len(), 2);
    assert!(right.subpaths[0].anchors[0].p.distance(junction) < 1e-6, "the new piece starts at the middle anchor");
    assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);
    assert_eq!(markers.len(), 1, "the hover marks the cut");
    assert!(markers[0].distance(junction) < 1e-6);
}

/// Without snapping, a click on the open end of a vertical line lying on a selected horizontal
/// line cuts the horizontal line, while a click on the middle anchor of a V there still cuts the
/// V: an anchor that can be cut comes before the segments.
#[test]
fn scissors_without_snapping_passes_an_uncut_end_on_and_keeps_anchors_first() {
    let junction = Point::new(150.0, 300.0);
    for (other_d, line_cut) in [("M150 200 L150 300", true), ("M130 250 L150 300 L170 250", false)] {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width":800,"height":600})).unwrap();
        let line = NodeId(session.execute("shape.line", &json!({"x1":100,"y1":300,"x2":200,"y2":300})).unwrap()["id"].as_u64().unwrap());
        let other = NodeId(session.execute("path.create", &json!({"d": other_d})).unwrap()["id"].as_u64().unwrap());
        session.execute("select.set", &json!({"ids": [line.0]})).unwrap();
        let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
        session.select_tool("scissors", view).unwrap();
        let (line_before, other_before) = (path(&session, line), path(&session, other));
        let undo_before = session.doc().unwrap().history.undo.len();
        for kind in [PointerKind::Move, PointerKind::Down, PointerKind::Up] {
            session.pointer(&PointerEvent::new(kind, junction.x, junction.y), view).unwrap();
        }
        let (cut, kept, kept_before) = if line_cut { (line, other, other_before) } else { (other, line, line_before) };
        assert_eq!(path(&session, kept), kept_before, "{other_d}: only one path is cut");
        let first_piece = path(&session, cut);
        assert!(first_piece.subpaths[0].anchors.last().unwrap().p.distance(junction) < 1e-6, "{other_d}: the cut path ends at the click");
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1, "{other_d}");
    }
}

/// An open endpoint click without snapping must not cut a separate path within pick reach.
#[test]
fn scissors_without_snapping_preserves_an_endpoint_above_a_nearby_path() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let line = NodeId(session.execute("shape.line", &json!({"x1": 100, "y1": 300, "x2": 200, "y2": 300})).unwrap()["id"].as_u64().unwrap());
    let stub = NodeId(session.execute("path.create", &json!({"d": "M150 200 L150 298"})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": [stub.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let (line_before, stub_before) = (path(&session, line), path(&session, stub));
    let document = json!(session.doc().unwrap().doc.as_ref());
    let selection = session.doc().unwrap().selection.clone();
    let undo = session.doc().unwrap().history.undo.len();
    let redo = session.doc().unwrap().history.redo.len();

    session.pointer(&PointerEvent::new(PointerKind::Move, 150.0, 298.0), view).unwrap();
    assert!(review_8655_session_markers(&session.overlays(view)).is_empty());
    let error = session.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 298.0), view).unwrap_err();
    assert!(error.to_string().contains("cannot split an open path at its end point"), "{error}");
    session.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 298.0), view).unwrap();

    assert_eq!(path(&session, line), line_before);
    assert_eq!(path(&session, stub), stub_before);
    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document);
    assert_eq!(session.doc().unwrap().selection, selection);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    assert_eq!(session.doc().unwrap().history.redo.len(), redo);
}

/// An exact endpoint stays ahead of a nearby interior anchor in another subpath.
#[test]
fn scissors_without_snapping_preserves_an_exact_endpoint_across_subpaths() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = NodeId(session.execute("path.create", &json!({"d": "M100 300 L150 300 M90 302 L100 302 L110 302"})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let document = json!(session.doc().unwrap().doc.as_ref());
    let selection = session.doc().unwrap().selection.clone();
    let undo = session.doc().unwrap().history.undo.len();
    let redo = session.doc().unwrap().history.redo.len();

    session.pointer(&PointerEvent::new(PointerKind::Move, 100.0, 300.0), view).unwrap();
    assert!(review_8655_session_markers(&session.overlays(view)).is_empty());
    let error = session.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 300.0), view).unwrap_err();
    assert!(error.to_string().contains("cannot split an open path at its end point"), "{error}");
    session.pointer(&PointerEvent::new(PointerKind::Up, 100.0, 300.0), view).unwrap();

    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document);
    assert_eq!(session.doc().unwrap().selection, selection);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    assert_eq!(session.doc().unwrap().history.redo.len(), redo);
}

/// A nearby selected endpoint cannot mask the exact junction under the pointer.
#[test]
fn scissors_without_snapping_cuts_an_exact_junction_before_a_nearby_endpoint() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let line = NodeId(session.execute("shape.line", &json!({"x1": 100, "y1": 300, "x2": 200, "y2": 300})).unwrap()["id"].as_u64().unwrap());
    let stub = NodeId(session.execute("path.create", &json!({"d": "M150 200 L150 298"})).unwrap()["id"].as_u64().unwrap());
    let junction_stub = NodeId(session.execute("path.create", &json!({"d": "M150 350 L150 300"})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": [stub.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let (stub_before, junction_stub_before) = (path(&session, stub), path(&session, junction_stub));
    let undo = session.doc().unwrap().history.undo.len();
    let junction = Point::new(150.0, 300.0);

    session.pointer(&PointerEvent::new(PointerKind::Move, junction.x, junction.y), view).unwrap();
    let markers = review_8655_session_markers(&session.overlays(view));
    for kind in [PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, junction.x, junction.y), view).unwrap();
    }

    assert_eq!(path(&session, stub), stub_before);
    assert_eq!(path(&session, junction_stub), junction_stub_before);
    let left = path(&session, line);
    assert_eq!(left.subpaths[0].anchors.len(), 2);
    assert!(left.subpaths[0].anchors.last().unwrap().p.distance(junction) < 1e-6);
    let right_id = session.doc().unwrap().selection.objects[0];
    assert!(right_id != line && right_id != stub && right_id != junction_stub);
    let right = path(&session, right_id);
    assert_eq!(right.subpaths[0].anchors.len(), 2);
    assert!(right.subpaths[0].anchors[0].p.distance(junction) < 1e-6);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(markers.len(), 1);
    assert!(markers[0].distance(junction) < 1e-6);
}

/// A snap to the end of a lone open line, which cannot be cut, gives way to the pointer's own
/// position when a path there can be cut: the hover marks that cut and the click makes it.
#[test]
fn scissors_snap_to_an_uncuttable_end_gives_way_to_a_cut_at_the_pointer() {
    for (raw_y, select_stub) in [(298.6, false), (297.4, true)] {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width":800,"height":600})).unwrap();
        let line = NodeId(session.execute("shape.line", &json!({"x1":100,"y1":300,"x2":200,"y2":300})).unwrap()["id"].as_u64().unwrap());
        let stub = NodeId(session.execute("shape.line", &json!({"x1":150,"y1":250,"x2":150,"y2":298})).unwrap()["id"].as_u64().unwrap());
        session.execute("select.set", &json!({"ids": [if select_stub { stub.0 } else { line.0 }]})).unwrap();
        let view = ViewInfo::default();
        session.select_tool("scissors", view).unwrap();
        let stub_before = path(&session, stub);
        let undo_before = session.doc().unwrap().history.undo.len();

        // The stub's end is nearer the pointer than the line, so Smart Guides snap to it.
        let raw = Point::new(150.0, raw_y);
        session.pointer(&PointerEvent::new(PointerKind::Move, raw.x, raw.y), view).unwrap();
        let markers = review_8655_session_markers(&session.overlays(view));
        for kind in [PointerKind::Down, PointerKind::Up] {
            session.pointer(&PointerEvent::new(kind, raw.x, raw.y), view).unwrap();
        }

        let cut = Point::new(150.0, 300.0);
        assert_eq!(path(&session, stub), stub_before, "the stub is not cut");
        let left = path(&session, line);
        assert_eq!(left.subpaths[0].anchors.len(), 2);
        assert!(left.subpaths[0].anchors[1].p.distance(cut) < 1e-6, "the line is cut under the pointer");
        assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);
        assert_eq!(markers.len(), 1, "the hover marks the cut");
        assert!(markers[0].distance(cut) < 1e-6);
    }
}

/// The fallback keeps its horizontal target even where the selected stub crosses that target.
#[test]
fn scissors_fallback_does_not_pick_the_excluded_stub_again() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let line = NodeId(session.execute("shape.line", &json!({"x1": 100, "y1": 300, "x2": 200, "y2": 300})).unwrap()["id"].as_u64().unwrap());
    let stub = NodeId(session.execute("shape.line", &json!({"x1": 150, "y1": 350, "x2": 150, "y2": 298})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": [stub.0]})).unwrap();
    let view = ViewInfo { smart_guides: true, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let stub_before = path(&session, stub);
    let undo_before = session.doc().unwrap().history.undo.len();

    // The nearest anchor is above the pointer; the fallback line is below it on the stub.
    let raw = Point::new(150.0, 298.6);
    session.pointer(&PointerEvent::new(PointerKind::Move, raw.x, raw.y), view).unwrap();
    let markers = review_8655_session_markers(&session.overlays(view));
    for kind in [PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, raw.x, raw.y), view).unwrap();
    }

    let cut = Point::new(150.0, 300.0);
    assert_eq!(path(&session, stub), stub_before, "the excluded stub is unchanged");
    assert!(path(&session, line).subpaths[0].anchors.last().unwrap().p.distance(cut) < 1e-6);
    let right_id = session.doc().unwrap().selection.objects[0];
    assert!(right_id != line && right_id != stub, "the line has a new cut piece");
    assert!(path(&session, right_id).subpaths[0].anchors[0].p.distance(cut) < 1e-6);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo_before + 1);
    assert_eq!(markers.len(), 1);
    assert!(markers[0].distance(cut) < 1e-6);
}

/// A snap to the end of a lone open line stays: the line is not cut just inside its end, and
/// the click reports that an open path cannot be cut at its end.
#[test]
fn scissors_preserves_the_endpoint_snap_on_a_lone_open_line() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width":800,"height":600})).unwrap();
    let line = NodeId(session.execute("shape.line", &json!({"x1":100,"y1":300,"x2":200,"y2":300})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": [line.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: true, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let document = json!(session.doc().unwrap().doc.as_ref());
    let selection = session.doc().unwrap().selection.clone();
    let undo = session.doc().unwrap().history.undo.len();
    let redo = session.doc().unwrap().history.redo.len();

    let raw = Point::new(100.8, 300.0);
    session.pointer(&PointerEvent::new(PointerKind::Move, raw.x, raw.y), view).unwrap();
    assert!(review_8655_session_markers(&session.overlays(view)).is_empty(), "the snapped endpoint has no cut marker");
    let error = session.pointer(&PointerEvent::new(PointerKind::Down, raw.x, raw.y), view).unwrap_err();
    assert!(error.to_string().contains("cannot split an open path at its end point"), "preserve the snapped endpoint error: {error}");
    session.pointer(&PointerEvent::new(PointerKind::Up, raw.x, raw.y), view).unwrap();

    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document, "the endpoint snap must not create a tiny separate piece");
    assert_eq!(session.doc().unwrap().selection, selection);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    assert_eq!(session.doc().unwrap().history.redo.len(), redo);
}

/// Without snapping, a click on the open end of a path that doubles back past it does not cut
/// the path's own nearby segment instead: the click reports that the end cannot be cut.
#[test]
fn scissors_without_snapping_does_not_redirect_an_endpoint_to_its_own_subpath() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = NodeId(session.execute("path.create", &json!({"d": "M100 300 L200 300 L200 302 L120 302"})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let document = json!(session.doc().unwrap().doc.as_ref());
    let selection = session.doc().unwrap().selection.clone();
    let undo = session.doc().unwrap().history.undo.len();
    let redo = session.doc().unwrap().history.redo.len();

    // The first segment is within pick reach, but the click is on this subpath's end.
    session.pointer(&PointerEvent::new(PointerKind::Move, 120.0, 302.0), view).unwrap();
    assert!(review_8655_session_markers(&session.overlays(view)).is_empty());
    let error = session.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 302.0), view).unwrap_err();
    assert!(error.to_string().contains("cannot split an open path at its end point"), "{error}");
    session.pointer(&PointerEvent::new(PointerKind::Up, 120.0, 302.0), view).unwrap();

    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document);
    assert_eq!(session.doc().unwrap().selection, selection);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    assert_eq!(session.doc().unwrap().history.redo.len(), redo);
}

/// An exact open endpoint click must not cut the next anchor on a short segment.
#[test]
fn scissors_without_snapping_preserves_an_exact_endpoint_on_a_short_segment() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = NodeId(session.execute("path.create", &json!({"d": "M100 300 L102 300 L150 300"})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let document = json!(session.doc().unwrap().doc.as_ref());
    let selection = session.doc().unwrap().selection.clone();
    let undo = session.doc().unwrap().history.undo.len();
    let redo = session.doc().unwrap().history.redo.len();

    session.pointer(&PointerEvent::new(PointerKind::Move, 100.0, 300.0), view).unwrap();
    assert!(review_8655_session_markers(&session.overlays(view)).is_empty());
    let error = session.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 300.0), view).unwrap_err();
    assert!(error.to_string().contains("cannot split an open path at its end point"), "{error}");
    session.pointer(&PointerEvent::new(PointerKind::Up, 100.0, 300.0), view).unwrap();

    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document);
    assert_eq!(session.doc().unwrap().selection, selection);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    assert_eq!(session.doc().unwrap().history.redo.len(), redo);
}

/// A new document holding the selected path `d` and the Scissors tool, in a view that snaps only to
/// a 10 pt grid.
fn scissors_on_a_grid(d: &str) -> (Session, NodeId, ViewInfo) {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = NodeId(session.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
    let mut prefs = session.prefs.clone();
    prefs.gridline_every = 10.0;
    prefs.grid_subdivisions = 1;
    session.apply_prefs(prefs);
    session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: true, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    (session, id, view)
}

/// A grid snap just past an open end must not cut a farther segment of the same subpath, nor a
/// line 2 pt below the snapped point, inside the pick radius, whether that line is a separate
/// path or a second subpath of the same path, and whether it is farther than the end or as near.
#[test]
fn scissors_grid_snap_does_not_redirect_an_endpoint_to_its_own_subpath() {
    for open in ["M100 298 L200 298 L200 300 L120.5 300", "M120 250 L120 298"] {
        for second_subpath in [false, true] {
            scissors_grid_snap_keeps_the_endpoint_error(open, second_subpath);
        }
    }
}

/// The grid puts the click at (120, 300). An open end there that is off by rounding error does not
/// stop the cut of a second subpath running through the point.
#[test]
fn scissors_grid_snap_cuts_a_subpath_under_an_endpoint_off_by_roundoff() {
    let (mut session, id, view) = scissors_on_a_grid("M120 250 L120 299.9999999 M100 300.0000002 L200 300.0000002");
    let before = path(&session, id);

    session.pointer(&PointerEvent::new(PointerKind::Move, 120.2, 300.2), view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, 120.2, 300.2), view).unwrap();
    }

    let after = path(&session, id);
    assert_eq!(after.subpaths.len(), 3, "the horizontal subpath is cut in two");
    assert_eq!(after.subpaths[0].anchors, before.subpaths[0].anchors, "the ending subpath is not cut");
    assert!(after.subpaths[1].anchors.last().unwrap().p.distance(Point::new(120.0, 300.0)) < 1e-5);
}

fn scissors_grid_snap_keeps_the_endpoint_error(open: &str, second_subpath: bool) {
    let d = if second_subpath { format!("{open} M100 302 L200 302") } else { open.to_owned() };
    let (mut session, id, view) = scissors_on_a_grid(&d);
    if !second_subpath {
        session.execute("shape.line", &json!({"x1": 100, "y1": 302, "x2": 200, "y2": 302})).unwrap();
        session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    }
    let case = format!("{open}, second subpath: {second_subpath}");
    let document = json!(session.doc().unwrap().doc.as_ref());
    let selection = session.doc().unwrap().selection.clone();
    let undo = session.doc().unwrap().history.undo.len();
    let redo = session.doc().unwrap().history.redo.len();

    // The grid puts the click at (120, 300), just past the open end.
    let raw = Point::new(120.2, 300.2);
    session.pointer(&PointerEvent::new(PointerKind::Move, raw.x, raw.y), view).unwrap();
    let error = session.pointer(&PointerEvent::new(PointerKind::Down, raw.x, raw.y), view).expect_err(&case);
    assert!(error.to_string().contains("cannot split an open path at its end point"), "{case}: {error}");
    session.pointer(&PointerEvent::new(PointerKind::Up, raw.x, raw.y), view).unwrap();

    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document, "{case}");
    assert_eq!(session.doc().unwrap().selection, selection);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    assert_eq!(session.doc().unwrap().history.redo.len(), redo);
}

/// Every subpath ending at the click must be excluded from the nearby segment search.
#[test]
fn scissors_without_snapping_excludes_all_subpaths_with_endpoint_hits() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let id = NodeId(
        session.execute("path.create", &json!({"d": "M100 300 L200 300 L200 302 L120 302 M100 304 L200 304 L200 302 L120 302"})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let document = json!(session.doc().unwrap().doc.as_ref());
    let undo = session.doc().unwrap().history.undo.len();

    session.pointer(&PointerEvent::new(PointerKind::Move, 120.0, 302.0), view).unwrap();
    assert!(review_8655_session_markers(&session.overlays(view)).is_empty());
    let error = session.pointer(&PointerEvent::new(PointerKind::Down, 120.0, 302.0), view).unwrap_err();
    assert!(error.to_string().contains("cannot split an open path at its end point"), "{error}");
    session.pointer(&PointerEvent::new(PointerKind::Up, 120.0, 302.0), view).unwrap();
    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn scissors_without_snapping_preserves_a_click_just_inside_a_lone_endpoint() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let line = NodeId(session.execute("shape.line", &json!({"x1": 100, "y1": 300, "x2": 200, "y2": 300})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids": [line.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let document = json!(session.doc().unwrap().doc.as_ref());
    let selection = session.doc().unwrap().selection.clone();
    let undo = session.doc().unwrap().history.undo.len();
    let redo = session.doc().unwrap().history.redo.len();

    let raw = Point::new(101.5, 300.0);
    session.pointer(&PointerEvent::new(PointerKind::Move, raw.x, raw.y), view).unwrap();
    let markers = review_8655_session_markers(&session.overlays(view));
    let error = session.pointer(&PointerEvent::new(PointerKind::Down, raw.x, raw.y), view).unwrap_err();
    assert!(error.to_string().contains("cannot split an open path at its end point"), "{error}");
    session.pointer(&PointerEvent::new(PointerKind::Up, raw.x, raw.y), view).unwrap();

    assert!(markers.is_empty(), "the endpoint hit must not offer a cut on its own subpath");
    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document);
    assert_eq!(session.doc().unwrap().selection, selection);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    assert_eq!(session.doc().unwrap().history.redo.len(), redo);
}

#[test]
fn scissors_preserves_a_snap_to_a_shared_endpoint_of_two_open_lines() {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let line = NodeId(session.execute("shape.line", &json!({"x1": 100, "y1": 300, "x2": 200, "y2": 300})).unwrap()["id"].as_u64().unwrap());
    session.execute("shape.line", &json!({"x1": 100, "y1": 300, "x2": 200, "y2": 300.5})).unwrap();
    session.execute("select.set", &json!({"ids": [line.0]})).unwrap();
    let view = ViewInfo::default();
    session.select_tool("scissors", view).unwrap();
    let document = json!(session.doc().unwrap().doc.as_ref());
    let selection = session.doc().unwrap().selection.clone();
    let undo = session.doc().unwrap().history.undo.len();
    let redo = session.doc().unwrap().history.redo.len();

    // As in the junction tests, the nearby anchor wins over path projections. Both lines
    // share that anchor, and neither midpoint nor far endpoint is within snapping reach.
    let raw = Point::new(101.5, 300.0);
    session.pointer(&PointerEvent::new(PointerKind::Move, raw.x, raw.y), view).unwrap();
    let overlays = session.overlays(view);
    let markers = review_8655_session_markers(&overlays);
    let error = session.pointer(&PointerEvent::new(PointerKind::Down, raw.x, raw.y), view).unwrap_err();
    assert!(error.to_string().contains("cannot split an open path at its end point"), "{error}");
    session.pointer(&PointerEvent::new(PointerKind::Up, raw.x, raw.y), view).unwrap();

    assert!(overlays.iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == Point::new(100.0, 300.0) && text == "anchor")));
    assert!(markers.is_empty(), "neither subpath ending at the rejected snap offers a cut");
    assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document);
    assert_eq!(session.doc().unwrap().selection, selection);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo);
    assert_eq!(session.doc().unwrap().history.redo.len(), redo);
}

fn review_8655_session_markers(overlays: &[Overlay]) -> Vec<Point> {
    overlays
        .iter()
        .filter_map(|o| match o {
            Overlay::Anchor { p, color, filled: false, size } if *color == vectorcraft_tools::draw2::FEEDBACK && *size == 7.0 => Some(*p),
            _ => None,
        })
        .collect()
}

fn review_8655_session_endpoint_controls() -> Vec<(Vec<Point>, Point)> {
    let mut session = Session::new();
    session.execute("file.new", &json!({"width":800,"height":600})).unwrap();
    let line = NodeId(session.execute("shape.line", &json!({"x1":100,"y1":300,"x2":200,"y2":300})).unwrap()["id"].as_u64().unwrap());
    session.execute("select.set", &json!({"ids":[line.0]})).unwrap();
    let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: false, snap_to_pixel: false, ..ViewInfo::default() };
    session.select_tool("scissors", view).unwrap();
    let original = path(&session, line);
    let document = json!(session.doc().unwrap().doc.as_ref());
    let selection = session.doc().unwrap().selection.clone();
    let undo = session.doc().unwrap().history.undo.len();
    let redo = session.doc().unwrap().history.redo.len();
    assert!(!original.is_closed());
    assert_eq!(original.subpaths[0].anchors.len(), 2, "CONTROL: ordinary minimal drawable open line");
    for endpoint in [Point::new(100.0, 300.0), Point::new(200.0, 300.0)] {
        session.pointer(&PointerEvent::new(PointerKind::Move, endpoint.x, endpoint.y), view).unwrap();
        let endpoint_markers = review_8655_session_markers(&session.overlays(view));
        let error = session.pointer(&PointerEvent::new(PointerKind::Down, endpoint.x, endpoint.y), view).unwrap_err();
        assert!(error.to_string().contains("cannot split an open path at its end point"), "CONTROL: preserve baseline endpoint error: {error}");
        assert_eq!(json!(session.doc().unwrap().doc.as_ref()), document, "a failed endpoint cut changes no document data");
        assert_eq!(session.doc().unwrap().selection, selection);
        assert_eq!(session.doc().unwrap().history.undo.len(), undo);
        assert_eq!(session.doc().unwrap().history.redo.len(), redo);
        assert!(endpoint_markers.is_empty(), "an endpoint that Engine rejects has no successful-cut feedback");
        session.pointer(&PointerEvent::new(PointerKind::Up, endpoint.x, endpoint.y), view).unwrap();
    }
    let interior = Point::new(150.0, 300.0);
    session.pointer(&PointerEvent::new(PointerKind::Move, interior.x, interior.y), view).unwrap();
    let interior_markers = review_8655_session_markers(&session.overlays(view));
    for kind in [PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, interior.x, interior.y), view).unwrap();
    }
    let right_id = session.doc().unwrap().selection.objects[0];
    assert_ne!(right_id, line);
    let right = path(&session, right_id);
    let left = path(&session, line);
    let actual_interior = right.subpaths[0].anchors[0].p;
    assert!(actual_interior.distance(interior) < 1e-6);
    assert_eq!(left.subpaths[0].anchors.last().unwrap().p, actual_interior);
    assert_eq!(session.doc().unwrap().history.undo.len(), undo + 1);
    session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&session, line), original);
    assert!(session.doc().unwrap().doc.node(right_id).is_none());
    assert_eq!(session.doc().unwrap().selection, selection);

    let (canonical_markers, canonical) = review_8655_session_canonical_control(session, view);
    vec![(interior_markers, actual_interior), (canonical_markers, canonical)]
}

fn review_8655_session_canonical_control(mut session: Session, view: ViewInfo) -> (Vec<Point>, Point) {
    let closed = NodeId(
        session
            .execute(
                "path.create",
                &json!({"d":"M99.99995 100 C133.33328333333333 100 166.66661666666666 100 199.99995 100 L199.99995 200 L99.99995 200 Z"}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let mut prefs = session.prefs.clone();
    prefs.gridline_every = 10.0;
    prefs.grid_subdivisions = 1;
    session.apply_prefs(prefs);
    assert_eq!(session.doc().unwrap().doc.grid.spacing, 10.0);
    assert_eq!(session.doc().unwrap().doc.grid.subdivisions, 1);
    session.execute("select.set", &json!({"ids":[closed.0]})).unwrap();
    let grid = ViewInfo { snap_to_grid: true, ..view };
    let original_closed = path(&session, closed);
    assert!(original_closed.is_closed());
    let canonical = original_closed.subpaths[0].anchors[0].p;
    let (_, segment, t, projected, _) = original_closed.nearest(Point::new(100.0, 100.0)).unwrap();
    assert_eq!(segment, 0);
    assert!(t > 0.0 && t <= 1e-6, "CONTROL: stored native cubic reaches actual canonicalization threshold: {t}");
    assert!(projected.distance(canonical) > 1e-5, "CONTROL: projected point differs from canonical stored anchor");
    let raw = Point::new(100.1, 100.2);
    session.pointer(&PointerEvent::new(PointerKind::Move, raw.x, raw.y), grid).unwrap();
    let canonical_markers = review_8655_session_markers(&session.overlays(grid));
    let before = session.doc().unwrap().history.undo.len();
    for kind in [PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, raw.x, raw.y), grid).unwrap();
    }
    let opened = path(&session, closed);
    assert!(!opened.is_closed());
    let anchors = &opened.subpaths[0].anchors;
    assert_eq!(anchors.first().unwrap().p, canonical, "Engine commits the original anchor rather than curve.eval(t)");
    assert_eq!(anchors.last().unwrap().p, canonical);
    assert_eq!(session.doc().unwrap().history.undo.len(), before + 1);
    session.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&session, closed), original_closed);
    session.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(path(&session, closed), opened);
    (canonical_markers, canonical)
}

/// Near-end segment parameters use the stored endpoint for pass-through. An exact
/// crossing at the snapped click wins over one at that endpoint; nearby paths do not.
#[test]
fn scissors_canonical_endpoint_passes_on_at_the_click_then_the_stored_anchor() {
    for end in [false, true] {
        for crossing in ["stored", "click", "nearby", "none"] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
            let d = if end {
                "M0.00005 100 C33.33338333333333 100 66.66671666666667 100 100.00005 100"
            } else {
                "M99.99995 100 C133.33328333333333 100 166.66661666666666 100 199.99995 100"
            };
            let source = NodeId(session.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
            let original = path(&session, source);
            let stored = if end { original.subpaths[0].anchors.last().unwrap().p } else { original.subpaths[0].anchors[0].p };
            let (_, _, t, _, _) = original.nearest(Point::new(100.0, 100.0)).unwrap();
            assert!(if end { (1.0 - 1e-6..1.0).contains(&t) } else { t > 0.0 && t <= 1e-6 }, "{t}");
            let mut target = None;
            for x in match crossing {
                "stored" => vec![stored.x],
                "click" => vec![stored.x, 100.0],
                "nearby" => vec![stored.x + 0.01],
                _ => vec![],
            } {
                target =
                    Some(NodeId(session.execute("shape.line", &json!({"x1": x, "y1": 50, "x2": x, "y2": 150})).unwrap()["id"].as_u64().unwrap()));
            }
            session.execute("select.set", &json!({"ids": [source.0]})).unwrap();
            let mut prefs = session.prefs.clone();
            prefs.gridline_every = 10.0;
            prefs.grid_subdivisions = 1;
            session.apply_prefs(prefs);
            let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: true, snap_to_pixel: false, ..ViewInfo::default() };
            session.select_tool("scissors", view).unwrap();
            let before = json!(session.doc().unwrap().doc.as_ref());
            let undo = session.doc().unwrap().history.undo.len();
            session.pointer(&PointerEvent::new(PointerKind::Move, 100.1, 100.2), view).unwrap();
            let markers = review_8655_session_markers(&session.overlays(view));
            let result = session.pointer(&PointerEvent::new(PointerKind::Down, 100.1, 100.2), view);
            if matches!(crossing, "stored" | "click") {
                result.unwrap();
                let expected = if crossing == "click" { Point::new(100.0, 100.0) } else { stored };
                assert!(markers.iter().any(|p| p.distance(expected) < 1e-6), "{end} {crossing}: {markers:?}");
                let cut = path(&session, target.unwrap());
                assert!(cut.subpaths[0].anchors.last().unwrap().p.distance(expected) < 1e-6);
                assert_eq!(session.doc().unwrap().history.undo.len(), undo + 1);
            } else {
                assert!(result.unwrap_err().to_string().contains("cannot split an open path at its end point"));
                assert!(markers.is_empty());
                assert_eq!(json!(session.doc().unwrap().doc.as_ref()), before);
                assert_eq!(session.doc().unwrap().history.undo.len(), undo);
            }
            assert_eq!(path(&session, source), original);
        }
    }
}

/// A canonical endpoint must not offer a later (or earlier) segment of its own
/// subpath. An exact crossing in another subpath of the object remains eligible.
#[test]
fn scissors_canonical_endpoint_excludes_its_own_crossing_subpath() {
    use craft_geom::kurbo::ParamCurveNearest;
    for end in [false, true] {
        for other in [false, true] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
            let mut d = if end {
                "M50 50 L150 150 L0.00005 100 C33.33338333333333 100 66.66671666666667 100 100.00005 100".to_owned()
            } else {
                "M99.99995 100 C133.33328333333333 100 166.66661666666666 100 199.99995 100 L150 150 L50 50".to_owned()
            };
            if other {
                d.push_str(" M100 50 L100 150");
            }
            let id = NodeId(session.execute("path.create", &json!({"d": d})).unwrap()["id"].as_u64().unwrap());
            session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
            let original = path(&session, id);
            let sp = &original.subpaths[0];
            let seg = if end { sp.segment_count() - 1 } else { 0 };
            let t = sp.segment(seg).nearest(Point::new(100.0, 100.0), 1e-6).t;
            assert!(if end { (1.0 - 1e-6..1.0).contains(&t) } else { t > 0.0 && t <= 1e-6 }, "end={end}: {t}");
            let mut prefs = session.prefs.clone();
            prefs.gridline_every = 10.0;
            prefs.grid_subdivisions = 1;
            session.apply_prefs(prefs);
            let view = ViewInfo { smart_guides: false, snap_to_point: false, snap_to_grid: true, snap_to_pixel: false, ..ViewInfo::default() };
            session.select_tool("scissors", view).unwrap();
            let before = json!(session.doc().unwrap().doc.as_ref());
            let undo = session.doc().unwrap().history.undo.len();
            session.pointer(&PointerEvent::new(PointerKind::Move, 100.1, 100.2), view).unwrap();
            let markers = review_8655_session_markers(&session.overlays(view));
            let result = session.pointer(&PointerEvent::new(PointerKind::Down, 100.1, 100.2), view);
            if other {
                result.unwrap();
                let cut = path(&session, id);
                assert_eq!(cut.subpaths[0], original.subpaths[0]);
                assert!(cut.subpaths.len() > original.subpaths.len());
                assert!(markers.iter().any(|p| p.distance(Point::new(100.0, 100.0)) < 1e-6));
                assert_eq!(session.doc().unwrap().history.undo.len(), undo + 1);
            } else {
                let error = result.expect_err("a canonical endpoint must reject its own crossing");
                assert!(error.to_string().contains("cannot split an open path at its end point"), "end={end}, other={other}: {error}");
                assert!(markers.is_empty());
                assert_eq!(json!(session.doc().unwrap().doc.as_ref()), before);
                assert_eq!(session.doc().unwrap().history.undo.len(), undo);
            }
        }
    }
}
