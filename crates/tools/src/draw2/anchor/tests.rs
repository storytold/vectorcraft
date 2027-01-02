use super::*;
use crate::testutil::*;
use craft_geom::{Anchor, ParamCurve};
use vectorcraft_doc::Selection;

/// The Anchor Point tool has its own caret cursor, not the Pen's start-a-path one, and over a
/// segment the Reshape Segment cursor, kept while the segment is dragged.
#[test]
fn anchor_point_tool_shows_its_caret_and_reshape_over_segments() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = AnchorTool::new("anchorPoint");
    let none = Mods::default();
    for at in [Point::new(20.0, 20.0), Point::new(200.0, 100.0)] {
        assert_eq!(t.cursor(&cx, at, none), Cursor::AnchorPoint, "{at:?}");
    }
    assert_eq!(t.cursor(&cx, Point::new(150.0, 101.0), none), Cursor::ReshapeSegment);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 101.0));
    t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 140.0));
    assert_eq!(t.cursor(&cx, Point::new(150.0, 140.0), none), Cursor::ReshapeSegment);
}

#[test]
fn anchor_point_and_pen_with_alt_show_only_the_anchor_being_converted() {
    let (mut d, id) = doc_with_rect();
    let path = d.node_mut(id).unwrap().path_data_mut().unwrap();
    let at = path.subpaths[0].anchors[0].p;
    let other = path.anchor_mut(0, 1).unwrap();
    other.h_out = other.p + craft_geom::Vec2::new(10.0, 20.0);
    let end = at + craft_geom::Vec2::new(20.0, 30.0);
    let mut sel = Selection::default();
    sel.set([id]);
    let p = paint();
    let tools: [(Box<dyn Tool>, bool); 2] = [(Box::new(AnchorTool::new("anchorPoint")), false), (Box::new(crate::pen::PenTool::default()), true)];
    for (mut tool, alt) in tools {
        let mut d = d.clone();
        let c = ToolContext { handles_multiple: false, smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) };
        let mods = Mods { alt, ..Mods::default() };
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(mods));
        let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, end.x, end.y).with_mods(mods));
        assert!(acts.iter().any(|a| matches!(a, Action::Preview(cmd, _) if cmd == "path.convertAnchor")));
        // Apply the conversion preview before asking for overlays.
        let anchor = Anchor::smooth(at, end);
        *d.node_mut(id).unwrap().path_data_mut().unwrap().anchor_mut(0, 0).unwrap() = anchor;
        let c = ToolContext { handles_multiple: false, smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) };
        let handles =
            tool.overlays(&c).into_iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(p) } else { None }).collect::<Vec<_>>();
        assert_eq!(handles, [anchor.h_in, anchor.h_out]);
    }
}

/// The anchor being converted shows its handles where the selection does not show them: on a path
/// that is not selected, or beside another anchor selected on its own, with the preference on or off.
#[test]
fn anchor_point_shows_the_converted_anchor_of_a_path_whose_handles_do_not_show() {
    let (d, id) = doc_with_rect();
    let at = d.node(id).unwrap().path_data().unwrap().subpaths[0].anchors[0].p;
    let anchor = Anchor::smooth(at, at + craft_geom::Vec2::new(20.0, 30.0));
    let mut opposite = Selection::default();
    opposite.set([id]);
    opposite.anchors.insert(id, [(0, 2)].into());
    let p = paint();
    for sel in [Selection::default(), opposite] {
        for handles_multiple in [true, false] {
            let mut d = d.clone();
            let mut tool = AnchorTool::new("anchorPoint");
            let c = ToolContext { handles_multiple, smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) };
            tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
            let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, anchor.h_out.x, anchor.h_out.y));
            assert!(acts.iter().any(|a| matches!(a, Action::Preview(cmd, _) if cmd == "path.convertAnchor")));
            // Apply the conversion preview before asking for overlays.
            *d.node_mut(id).unwrap().path_data_mut().unwrap().anchor_mut(0, 0).unwrap() = anchor;
            let c = ToolContext { handles_multiple, smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) };
            let handles: Vec<Point> =
                tool.overlays(&c).into_iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(p) } else { None }).collect();
            assert_eq!(handles, [anchor.h_in, anchor.h_out], "selected: {:?}, preference on: {handles_multiple}", sel.objects);
        }
    }
}

/// Selected three-anchor blend spine; the end anchors stay pinned to the
/// centres of the two key objects.
fn blend_spine_doc(smooth: bool) -> (vectorcraft_doc::Document, NodeId, Selection) {
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let (id, first, last) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let key = |id, x| {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 300.0, x + 20.0, 320.0));
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art()))
    };
    let mut path = craft_geom::SubPath::polyline(&[Point::new(110.0, 310.0), Point::new(160.0, 310.0), Point::new(210.0, 310.0)], false);
    if smooth {
        path.anchors[1] = Anchor::smooth(Point::new(160.0, 310.0), Point::new(190.0, 330.0));
    }
    let spec = vectorcraft_doc::live::BlendSpec { spine: Some(craft_geom::PathData::single(path)), key_anchors: vec![0, 2], ..Default::default() };
    let blend = vectorcraft_doc::Node::new(
        id,
        vectorcraft_doc::NodeKind::Blend { children: vec![key(first, 100.0), key(last, 200.0)], spec: Box::new(spec) },
    );
    d.insert(Some(layer), 1, blend).unwrap();
    let mut selected = Selection::default();
    selected.set([id]);
    (d, id, selected)
}

/// Owner priority applies to anchors, visible handles and segments alike, regardless
/// of selection insertion order; cursor and emitted command must agree.
#[test]
fn overlapping_path_and_blend_follow_selection_then_stacking() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_doc::{Appearance, Node};
    for path_on_top in [false, true] {
        for path_selected in [false, true] {
            for blend_first in [false, true] {
                let (d, blend, sel) = blend_spine_doc(true);
                let paint = paint();
                let spine = crate::direct::spines(&cx(&d, &sel, &paint)).pop().unwrap().1;
                let curve = spine.subpaths[0].segment(1).eval(0.5);
                // Point, handle and segment overlaps, including different cursor kinds.
                for (at, path_is_segment) in [
                    (Point::new(160.0, 310.0), false),
                    (Point::new(190.0, 330.0), false),
                    (Point::new(160.0, 310.0), true),
                    (Point::new(190.0, 330.0), true),
                    (curve, false),
                    (curve, true),
                ] {
                    let (mut d, mut sel) = (d.clone(), sel.clone());
                    let path = d.alloc_id();
                    let points = if path_is_segment {
                        vec![at - craft_geom::Vec2::new(0.0, 30.0), at + craft_geom::Vec2::new(0.0, 30.0)]
                    } else {
                        vec![at, at + craft_geom::Vec2::new(0.0, 60.0)]
                    };
                    let node = Node::path(path, PathData::single(SubPath::polyline(&points, false)), Appearance::default_art());
                    d.insert(Some(d.layers[0].id), if path_on_top { 2 } else { 1 }, node).unwrap();
                    if path_selected {
                        sel.set(if blend_first { vec![blend, path] } else { vec![path, blend] });
                    }
                    let c = cx(&d, &sel, &paint);
                    let path_wins = path_selected && path_on_top;
                    let expected_id = if path_wins { path } else { blend };
                    let spine = crate::direct::spines(&c).into_iter().find(|(id, _)| *id == blend).unwrap().1;
                    let spine_segment = AnchorTool::spine_point(&spine, at, c.point_tol()).is_none()
                        && AnchorTool::spine_handle(&c, &spine, at, c.point_tol()).is_none();
                    let reshape = if path_wins { path_is_segment } else { spine_segment };
                    let mut tool = AnchorTool::new("anchorPoint");
                    assert_eq!(tool.cursor(&c, at, Mods::default()), if reshape { Cursor::ReshapeSegment } else { Cursor::AnchorPoint });
                    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
                    let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x + 10.0, at.y + 20.0));
                    let Some(Action::Preview(cmd, args)) = actions.get(1) else { panic!("missing preview: {actions:?}") };
                    assert_eq!(
                        args["id"], expected_id.0,
                        "top={path_on_top}, selected={path_selected}, blend_first={blend_first}, at={at:?}, segment={path_is_segment}: {cmd}"
                    );
                    assert_eq!(cmd.starts_with("path."), path_wins);
                    assert_eq!(cmd.ends_with("reshapeSegment"), reshape);
                }
            }
        }
    }
}

#[test]
fn anchor_point_converts_a_blend_spine_point_before_reshaping_its_segment() {
    let (d, id, sel) = blend_spine_doc(false);
    let p = paint();
    let c = cx(&d, &sel, &p);
    let mut tool = AnchorTool::new("anchorPoint");
    assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0)).is_empty());
    let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 160.0, 340.0));
    assert_eq!(actions.first(), Some(&Action::Begin("Convert Anchor Point".into())));
    assert!(matches!(actions.get(1), Some(Action::Preview(cmd, args))
        if cmd == "object.blend.spine.convertAnchor"
        && args["id"] == id.0 && args["anchor"] == 1
        && args["to"] == "smooth" && args["y"] == 340.0));
    assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 160.0, 340.0)), vec![Action::Commit]);
}

#[test]
fn shift_reshapes_a_blend_spine_segment_perpendicular() {
    let (d, id, sel) = blend_spine_doc(true);
    let p = paint();
    let c = cx(&d, &sel, &p);
    let spine = crate::direct::spines(&c).pop().unwrap().1;
    let at = spine.subpaths[0].segment(1).eval(0.5);
    for shift in [false, true] {
        let mut tool = AnchorTool::new("anchorPoint");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x, at.y + 20.0).with_mods(Mods { shift, ..Mods::default() }));
        assert!(
            matches!(actions.get(1), Some(Action::Preview(cmd, args))
            if cmd == "object.blend.spine.reshapeSegment" && args["id"] == id.0
            && args["perpendicular"] == shift),
            "{actions:?}"
        );
    }
}

#[test]
fn anchor_point_keeps_blend_spine_handles_visible_and_editable_after_switch() {
    let (d, id, sel) = blend_spine_doc(true);
    let p = paint();
    let c = cx(&d, &sel, &p);
    // A new tool instance models switching from Direct Selection.
    let mut tool = AnchorTool::new("anchorPoint");
    let overlays = tool.overlays(&c);
    assert!(overlays.iter().any(|o| matches!(o, Overlay::Handle { p, .. } if *p == Point::new(190.0, 330.0))));
    assert!(overlays.iter().any(|o| matches!(o, Overlay::Handle { p, .. } if *p == Point::new(130.0, 290.0))));
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 190.0, 330.0));
    let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 190.0, 350.0));
    assert!(matches!(actions.get(1), Some(Action::Preview(cmd, args))
        if cmd == "object.blend.spine.moveAnchor"
        && args["id"] == id.0 && args["anchor"] == 1 && args["handle"] == "out"
        && args["independent"] == true));
    assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 190.0, 350.0)), vec![Action::Commit]);

    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    assert_eq!(
        tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 160.0, 310.0)),
        vec![Action::Exec("object.blend.spine.convertAnchor".into(), json!({"id": id.0, "anchor": 1, "to": "corner"}),)],
    );
}

#[test]
fn anchor_point_shows_only_the_blend_spine_point_being_converted() {
    let handles = |tool: &AnchorTool, c: &ToolContext| -> Vec<Point> {
        tool.overlays(c).into_iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(p) } else { None }).collect()
    };
    let (d, _, sel) = blend_spine_doc(false);
    let p = paint();
    let c = ToolContext { handles_multiple: false, smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) };
    let mut tool = AnchorTool::new("anchorPoint");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    let acts = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 190.0, 330.0));
    assert!(acts.iter().any(|a| matches!(a, Action::Preview(cmd, _) if cmd == "object.blend.spine.convertAnchor")));
    // The same blend with the preview applied.
    let (d, _, sel) = blend_spine_doc(true);
    let c = ToolContext { handles_multiple: false, smart_guides: false, snap_to_point: false, ..cx(&d, &sel, &p) };
    assert_eq!(handles(&tool, &c), [Point::new(130.0, 290.0), Point::new(190.0, 330.0)]);
    assert!(handles(&AnchorTool::new("anchorPoint"), &c).is_empty());
}

#[test]
fn anchor_point_labels_a_visible_blend_spine_handle() {
    let (d, _, sel) = blend_spine_doc(true);
    let p = paint();
    let c = ToolContext { smart_guides: true, anchor_path_labels: true, ..cx(&d, &sel, &p) };
    let mut tool = AnchorTool::new("anchorPoint");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 190.0, 330.0));
    assert!(tool.overlays(&c).iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == Point::new(190.0, 330.0) && text == "handle")));
}

/// P1-1: a handle 2pt from its anchor must not intercept a click at the anchor centre;
/// dragging the anchor converts it, while a click on an eligible handle still retracts it.
#[test]
fn anchor_point_prefers_a_blend_spine_anchor_over_its_short_handle() {
    let (mut d, _) = doc_with_rect();
    let layer = d.layers[0].id;
    let (id, first, last) = (d.alloc_id(), d.alloc_id(), d.alloc_id());
    let key = |id, x| {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 300.0, x + 20.0, 320.0));
        std::sync::Arc::new(vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art()))
    };
    let mut path = craft_geom::SubPath::polyline(&[Point::new(110.0, 310.0), Point::new(160.0, 310.0), Point::new(210.0, 310.0)], false);
    path.anchors[1] = Anchor::smooth(Point::new(160.0, 310.0), Point::new(162.0, 310.0));
    let spec = vectorcraft_doc::live::BlendSpec { spine: Some(craft_geom::PathData::single(path)), key_anchors: vec![0, 2], ..Default::default() };
    let blend = vectorcraft_doc::Node::new(
        id,
        vectorcraft_doc::NodeKind::Blend { children: vec![key(first, 100.0), key(last, 200.0)], spec: Box::new(spec) },
    );
    d.insert(Some(layer), 1, blend).unwrap();
    let mut selected = Selection::default();
    selected.set([id]);
    let p = paint();
    let c = cx(&d, &selected, &p);
    // Clicking the anchor centre converts the smooth point to a corner.
    let mut tool = AnchorTool::new("anchorPoint");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    assert_eq!(
        tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 160.0, 310.0)),
        vec![Action::Exec("object.blend.spine.convertAnchor".into(), json!({"id": id.0, "anchor": 1, "to": "corner"}),)],
    );
    // Clicking the eligible handle end retracts only that handle.
    let mut tool = AnchorTool::new("anchorPoint");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 162.0, 310.0));
    assert_eq!(
        tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 162.0, 310.0)),
        vec![Action::Exec(
            "object.blend.spine.moveAnchor".into(),
            json!({"id": id.0, "anchor": 1, "handle": "out", "x": 160.0, "y": 310.0, "independent": true}),
        )],
    );
}

#[test]
fn spine_hits_use_only_the_first_subpath_and_keep_its_order() {
    let (d, _) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let c = ToolContext { handles_multiple: false, ..cx(&d, &s, &p) };
    let anchor = |x| Anchor::smooth(Point::new(x, 100.0), Point::new(x + 30.0, 100.0));
    let path = craft_geom::PathData::new(vec![SubPath::new(vec![anchor(100.0)], false), SubPath::new(vec![anchor(200.0)], false)]);
    assert_eq!(AnchorTool::spine_point(&path, Point::new(100.0, 100.0), 5.0), Some(0));
    assert_eq!(AnchorTool::spine_point(&path, Point::new(200.0, 100.0), 5.0), None);
    assert_eq!(AnchorTool::spine_handle(&c, &path, Point::new(130.0, 100.0), 5.0), Some((0, true)));
    assert_eq!(AnchorTool::spine_handle(&c, &path, Point::new(230.0, 100.0), 5.0), None);
    let path = craft_geom::PathData::new(vec![SubPath::new(vec![anchor(100.0), anchor(120.0)], false), SubPath::new(vec![anchor(110.0)], false)]);
    assert_eq!(AnchorTool::spine_point(&path, Point::new(110.0, 100.0), 12.0), Some(0));
    assert_eq!(AnchorTool::spine_handle(&c, &path, Point::new(150.0, 100.0), 5.0), None);
}

/// P2-2: with Show handles when multiple anchors are selected off, spine handles hide
/// and cannot intercept pointer input, as for ordinary paths.
#[test]
fn anchor_point_hides_blend_spine_handles_when_multiple_is_off() {
    let (d, _, sel) = blend_spine_doc(true);
    let p = paint();
    let single = ToolContext { handles_multiple: false, ..cx(&d, &sel, &p) };
    let tool = AnchorTool::new("anchorPoint");
    assert!(tool.overlays(&single).iter().all(|o| !matches!(o, Overlay::Handle { .. })));
    // The hidden handle endpoint is neither an editable handle nor on the curve.
    let mut tool = AnchorTool::new("anchorPoint");
    tool.pointer(&single, &PointerEvent::new(PointerKind::Down, 190.0, 330.0));
    assert!(matches!(tool.state, State::Idle));
    assert!(tool.pointer(&single, &PointerEvent::new(PointerKind::Up, 190.0, 330.0)).is_empty());
    // A drag on the curve away from anchors and handles reshapes the spine segment.
    let (_, spine) = crate::direct::spines(&single).pop().unwrap();
    let at = spine.subpaths[0].segment(1).eval(0.5);
    assert!(AnchorTool::spine_handle(&single, &spine, at, single.point_tol()).is_none());
    assert!(AnchorTool::spine_point(&spine, at, single.point_tol()).is_none());
    let mut tool = AnchorTool::new("anchorPoint");
    assert_eq!(tool.cursor(&single, at, Mods::default()), Cursor::ReshapeSegment);
    tool.pointer(&single, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    let actions = tool.pointer(&single, &PointerEvent::new(PointerKind::Drag, at.x, at.y + 20.0));
    assert!(matches!(actions.get(1), Some(Action::Preview(cmd, _)) if cmd == "object.blend.spine.reshapeSegment"));
}

/// Hover and click agree: the caret shows where a press converts a spine point or
/// edits a spine handle, and ReshapeSegment only where a press reshapes a segment.
#[test]
fn anchor_point_cursor_matches_spine_press_precedence() {
    let (d, _, sel) = blend_spine_doc(true);
    let p = paint();
    let c = cx(&d, &sel, &p);
    let tool = AnchorTool::new("anchorPoint");
    let none = Mods::default();
    assert_eq!(tool.cursor(&c, Point::new(160.0, 310.0), none), Cursor::AnchorPoint);
    assert_eq!(tool.cursor(&c, Point::new(190.0, 330.0), none), Cursor::AnchorPoint);
    let spine = crate::direct::spines(&c).pop().unwrap().1;
    assert_eq!(tool.cursor(&c, spine.subpaths[0].segment(1).eval(0.5), none), Cursor::ReshapeSegment);
}

/// P1-2: Shift-dragging a blend spine handle constrains it to 45-degree steps round
/// its anchor, as for ordinary Anchor Point handles.
#[test]
fn anchor_point_shift_constrains_a_blend_spine_handle() {
    let (d, id, sel) = blend_spine_doc(true);
    let p = paint();
    let c = cx(&d, &sel, &p);
    let shift = Mods { shift: true, ..Mods::default() };
    let mut tool = AnchorTool::new("anchorPoint");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 190.0, 330.0));
    let drag = PointerEvent { kind: PointerKind::Drag, pos: Point::new(200.0, 340.0), mods: shift, backquote: false, pressure: 1.0, pen: None };
    let actions = tool.pointer(&c, &drag);
    // The pointer (40, 30) keeps its length of 50; Shift snaps it to 45 degrees.
    assert!(matches!(actions.get(1), Some(Action::Preview(cmd, args))
        if cmd == "object.blend.spine.moveAnchor"
        && args["id"] == id.0 && args["anchor"] == 1 && args["handle"] == "out"
        && args["independent"] == true
        && (args["x"].as_f64().unwrap() - 160.0 - 50.0 * std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-6
        && (args["y"].as_f64().unwrap() - 310.0 - 50.0 * std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-6));
    assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 200.0, 340.0)), vec![Action::Commit]);
}

#[test]
fn add_and_delete_anchor_clicks() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = AnchorTool::new("addAnchor");
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 101.0));
    assert!(matches!(&a[0], Action::Exec(c, v) if c == "path.insertAnchor" && v["id"] == id.0 && v["segment"] == 0));
    assert!((t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 20.0, 20.0))).is_empty());
    let mut t = AnchorTool::new("deleteAnchor");
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 101.0));
    assert_eq!(a, vec![Action::Exec("path.removeAnchor".into(), json!({"id": id.0, "subpath": 0, "anchor": 1}))]);
}

#[test]
fn scissors_splits_at_segment() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = AnchorTool::new("scissors");
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 150.0));
    assert!(
        matches!(&a[0], Action::Exec(c, v) if c == "path.split" && v["id"] == id.0 && v["segment"] == 1 && (v["t"].as_f64().unwrap() - 0.5).abs() < 1e-6)
    );
}

fn scissors_crossing() -> (vectorcraft_doc::Document, NodeId, Selection) {
    scissors_crossing_at(150.0)
}

/// The rectangle of [`doc_with_rect`], selected, with a line above it that crosses its top edge at `x`.
fn scissors_crossing_at(x: f64) -> (vectorcraft_doc::Document, NodeId, Selection) {
    let (mut d, rect) = doc_with_rect();
    let line = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        1,
        vectorcraft_doc::Node::path(
            line,
            craft_geom::shapes::line(Point::new(x - 5.0, 90.0), Point::new(x + 15.0, 130.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    // The selected rectangle is the cut target even though the crossing line is above it.
    let mut selected = Selection::default();
    selected.set([rect]);
    (d, rect, selected)
}

fn scissors_cut_at(d: &vectorcraft_doc::Document, id: NodeId, actions: &[Action]) -> Point {
    let [Action::Exec(command, args)] = actions else { panic!("expected one split: {actions:?}") };
    assert_eq!(command, "path.split");
    assert_eq!(args["id"], id.0);
    let si = args["subpath"].as_u64().unwrap() as usize;
    let sp = &d.node(id).unwrap().path_data().unwrap().subpaths[si];
    if let Some(anchor) = args["anchor"].as_u64() {
        sp.anchors[anchor as usize].p
    } else {
        // A straight segment still has cubic parameters: check geometry, not a linear t.
        sp.segment(args["segment"].as_u64().unwrap() as usize).eval(args["t"].as_f64().unwrap())
    }
}

fn scissors_labels(tool: &AnchorTool, cx: &ToolContext) -> Vec<(String, Point)> {
    tool.overlays(cx).into_iter().filter_map(|o| if let Overlay::Label { text, p, .. } = o { Some((text, p)) } else { None }).collect()
}

/// #6470: the hover and the cut use the drawing tools' intersection, with their existing pixel,
/// grid and Smart Guides/Snap to Point precedence. Turning Smart Guides off restores the raw cut.
#[test]
fn scissors_snaps_intersections_with_the_drawing_options() {
    let (mut d, rect, selected) = scissors_crossing();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 20.0, subdivisions: 1 };
    let paint = paint();
    for (smart, point, pixel, grid, x, label) in [
        (true, true, false, false, 150.0, Some("intersect")),
        (false, false, false, false, 152.0, None),
        (false, true, false, false, 152.0, None),
        (true, true, true, false, 152.0, None),
        (true, true, false, true, 160.0, None),
    ] {
        let c = ToolContext { smart_guides: smart, snap_to_point: point, snap_to_pixel: pixel, snap_to_grid: grid, ..cx(&d, &selected, &paint) };
        let mut tool = AnchorTool::new("scissors");
        assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 152.0, 101.5)).is_empty());
        let hovered = scissors_labels(&tool, &c);
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 152.0, 101.5));
        let cut = scissors_cut_at(&d, rect, &actions);
        assert!(cut.distance(Point::new(x, 100.0)) < 1e-6, "smart={smart}, point={point}, pixel={pixel}, grid={grid}: {cut:?}");
        assert_eq!(hovered, label.map(|s| (s.to_string(), Point::new(x, 100.0))).into_iter().collect::<Vec<_>>());
        assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 152.0, 101.5)).is_empty());
        assert!(tool.overlays(&c).is_empty());
    }
}

/// Snapping chooses the path it names, rather than a selected path merely within pick tolerance.
/// With every snap off, the existing selected-path priority still applies to the raw pointer.
#[test]
fn scissors_snapped_path_beats_nearby_selected_path() {
    let (mut d, rect) = doc_with_rect();
    let line = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        1,
        vectorcraft_doc::Node::path(
            line,
            craft_geom::shapes::line(Point::new(120.0, 102.0), Point::new(240.0, 102.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let mut selected = Selection::default();
    selected.set([rect]);
    let paint = paint();
    for (smart, point, at, owner, target) in [
        (false, false, (150.0, 101.6), rect, (150.0, 100.0)),
        (true, true, (150.0, 101.6), line, (150.0, 102.0)),
        (false, true, (150.0, 101.6), rect, (150.0, 100.0)),
        (false, true, (150.0, 102.0), line, (150.0, 102.0)),
    ] {
        let (at, target) = (Point::from(at), Point::from(target));
        let c = ToolContext { smart_guides: smart, snap_to_point: point, snap_to_pixel: false, snap_to_grid: false, ..cx(&d, &selected, &paint) };
        let mut tool = AnchorTool::new("scissors");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        let labels = scissors_labels(&tool, &c);
        if smart {
            assert_eq!(labels.len(), 1, "{labels:?}");
            assert_eq!(labels[0].0, "path");
            assert!(labels[0].1.distance(Point::new(150.0, 102.0)) < 1e-6, "{labels:?}");
        } else {
            assert!(labels.is_empty(), "{labels:?}");
        }
        assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::Scissors);
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert!(scissors_cut_at(&d, owner, &actions).distance(target) < 1e-6, "smart={smart}, point={point}: {actions:?}");
    }
}

/// Outside art can give an isolated path useful guides, but an unusable art snap must not turn a
/// valid raw cut into a miss. Pixel/grid precedence still forbids falling back to the raw point.
#[test]
fn scissors_keeps_valid_isolated_cuts_when_outside_art_snaps() {
    let (mut d, rect) = doc_with_rect();
    let outside = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        1,
        vectorcraft_doc::Node::path(
            outside,
            craft_geom::shapes::line(Point::new(150.0, 103.5), Point::new(350.0, 350.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let mut selected = Selection::default();
    selected.set([rect]);
    let paint = paint();
    let at = Point::new(150.0, 100.0);
    for snapping in [false, true] {
        let c = ToolContext {
            isolation: Some(rect),
            smart_guides: snapping,
            snap_to_point: snapping,
            snap_to_pixel: false,
            snap_to_grid: false,
            ..cx(&d, &selected, &paint)
        };
        let mut tool = AnchorTool::new("scissors");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        let labels = scissors_labels(&tool, &c);
        let cursor = tool.cursor(&c, at, Mods::default());
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert!(scissors_cut_at(&d, rect, &actions).distance(at) < 1e-6, "snapping={snapping}: {actions:?}");
        assert_eq!(cursor, Cursor::Scissors, "snapping={snapping}");
        assert!(labels.is_empty(), "rejected outside snap must not guide the raw cut: {labels:?}");
        assert!(scissors_labels(&tool, &c).is_empty(), "the press also discards its rejected guide");
    }

    // The same isolation may still use an outside path's intersection on the eligible rectangle.
    let (d, rect, selected) = scissors_crossing();
    let c = ToolContext { isolation: Some(rect), ..cx(&d, &selected, &paint) };
    let mut tool = AnchorTool::new("scissors");
    let at = Point::new(152.0, 101.5);
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    let labels = scissors_labels(&tool, &c);
    assert_eq!(labels.len(), 1, "{labels:?}");
    assert_eq!(labels[0].0, "intersect");
    assert!(labels[0].1.distance(Point::new(150.0, 100.0)) < 1e-6, "{labels:?}");
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::Scissors);
    let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(scissors_cut_at(&d, rect, &actions).distance(Point::new(150.0, 100.0)) < 1e-6, "{actions:?}");

    // A grid snap away from the path remains a miss even though the raw point is cuttable.
    let (mut d, rect) = doc_with_rect();
    d.node_mut(rect).unwrap().transform(craft_geom::Affine::translate((0.0, 3.5)), true);
    d.grid = vectorcraft_doc::GridPrefs { spacing: 20.0, subdivisions: 1 };
    let mut selected = Selection::default();
    selected.set([rect]);
    let c = ToolContext { isolation: Some(rect), snap_to_grid: true, ..cx(&d, &selected, &paint) };
    let mut tool = AnchorTool::new("scissors");
    let at = Point::new(150.0, 103.5);
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::ScissorsNotAllowed);
    assert!(tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y)).is_empty());
    assert!(scissors_labels(&tool, &c).is_empty());
}

/// Path and alignment labels use the same targets as the Pen. A configured snap reach beyond the
/// anchor's pick radius proves that snapping chooses the anchor rather than a nearby segment.
#[test]
fn scissors_shows_paths_alignment_and_configured_anchor_snaps() {
    let (d, rect) = doc_with_rect();
    let (selected, paint) = (Selection::default(), paint());
    for (at, smart, point, reach, label, target, cuts) in [
        ((170.0, 201.0), true, true, 4.0, Some("path"), (170.0, 200.0), true),
        ((151.5, 431.0), true, true, 4.0, Some("align"), (150.0, 431.0), false),
        ((201.0, 105.5), true, true, 8.0, Some("anchor"), (200.0, 100.0), true),
        ((201.0, 105.5), true, true, 4.0, Some("path"), (200.0, 105.5), true),
        // Snap to Point keeps the anchor target without Smart Guides labels.
        ((201.0, 105.5), false, true, 8.0, None, (200.0, 100.0), true),
        // Outside Smart Guides' reach, but inside the legacy 4.5 px anchor pick radius.
        ((200.0, 104.25), true, true, 4.0, Some("path"), (200.0, 104.25), true),
        ((200.0, 104.25), false, false, 4.0, None, (200.0, 100.0), true),
    ] {
        let c =
            ToolContext { smart_guides: smart, snap_to_point: point, snapping_tolerance: reach, snap_tolerance: reach, ..cx(&d, &selected, &paint) };
        let mut tool = AnchorTool::new("scissors");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.0, at.1));
        let target = Point::from(target);
        let labels = scissors_labels(&tool, &c);
        if let Some(label) = label {
            assert_eq!(labels.len(), 1, "at={at:?}, smart={smart}, point={point}, reach={reach}, want={label}: {labels:?}");
            assert_eq!(labels[0].0, label);
            assert!(labels[0].1.distance(target) < 1e-6, "{labels:?}");
        } else {
            assert!(labels.is_empty(), "{labels:?}");
        }
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.0, at.1));
        if cuts {
            assert!(scissors_cut_at(&d, rect, &actions).distance(target) < 1e-6, "{actions:?}");
            if target == Point::new(200.0, 100.0) {
                assert!(matches!(&actions[..], [Action::Exec(_, v)] if v["anchor"] == 1));
            }
        } else {
            assert!(actions.is_empty(), "a guide away from every path must not cut: {actions:?}");
        }
    }
}

/// A cached snap is for the same raw position, document state and drawing options only. A press
/// gathers fresh targets when the document's revision moved since the hover.
#[test]
fn scissors_cursor_and_press_use_current_snaps() {
    let (d, rect) = doc_with_rect();
    let (selected, paint) = (Selection::default(), paint());
    let mut c = cx(&d, &selected, &paint);
    let mut tool = AnchorTool::new("scissors");
    let at = Point::new(204.0, 140.0);
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::Scissors);
    let other = Point::new(204.0, 160.0);
    assert_eq!(tool.cursor(&c, other, Mods::default()), Cursor::Scissors);
    let mut fresh = AnchorTool::new("scissors");
    let actions = fresh.pointer(&c, &PointerEvent::new(PointerKind::Down, other.x, other.y));
    assert!(scissors_cut_at(&d, rect, &actions).distance(Point::new(200.0, 160.0)) < 1e-6);
    assert!(!tool.overlays(&c).is_empty());
    // These interaction inputs can change without a document revision. The old hover must not
    // keep showing cached guides. The cursor freshly snaps exactly as a press does.
    c.selection_tolerance = 1.0;
    assert!(tool.current_scissors_hover(&c).is_none());
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::Scissors);
    let actions = fresh.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(scissors_cut_at(&d, rect, &actions).distance(Point::new(200.0, 140.0)) < 1e-6);
    assert!(tool.overlays(&c).is_empty());
    c.selection_tolerance = 3.0;
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::Scissors);
    assert!(!tool.overlays(&c).is_empty());
    c.isolation = Some(rect);
    assert!(tool.current_scissors_hover(&c).is_none());
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::Scissors);
    let actions = fresh.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(scissors_cut_at(&d, rect, &actions).distance(Point::new(200.0, 140.0)) < 1e-6);
    assert!(tool.overlays(&c).is_empty());
    c.isolation = Some(NodeId(u64::MAX));
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::ScissorsNotAllowed);
    assert!(tool.overlays(&c).is_empty());
    c.isolation = None;
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::Scissors);
    assert!(!tool.overlays(&c).is_empty());
    c.smart_guides = false;
    c.snap_to_point = false;
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::ScissorsNotAllowed);
    assert!(tool.overlays(&c).is_empty());
    c.smart_guides = true;
    c.snap_to_point = true;
    c.zoom = 2.0;
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::ScissorsNotAllowed);
    c.zoom = 1.0;
    c.revision.1 += 1;
    assert!(tool.current_scissors_hover(&c).is_none());
    assert!(tool.overlays(&c).is_empty());
    assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::Scissors);
    let actions = fresh.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(scissors_cut_at(&d, rect, &actions).distance(Point::new(200.0, 140.0)) < 1e-6);

    // The crossing is away from the middle of the edge, which takes the press too.
    let (crossing, crossed, selected) = scissors_crossing_at(170.0);
    let before = cx(&crossing, &selected, &paint);
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&before, &PointerEvent::new(PointerKind::Move, 172.0, 101.5));
    let actions = AnchorTool::new("scissors").pointer(&before, &PointerEvent::new(PointerKind::Down, 172.0, 101.5));
    assert!(scissors_cut_at(&crossing, crossed, &actions).distance(Point::new(170.0, 100.0)) < 1e-6, "CONTROL: {actions:?}");
    let after = ToolContext { revision: (0, 1), ..cx(&d, &selected, &paint) };
    let actions = tool.pointer(&after, &PointerEvent::new(PointerKind::Down, 172.0, 101.5));
    assert!(scissors_cut_at(&d, rect, &actions).distance(Point::new(172.0, 100.0)) < 1e-6, "{actions:?}");
}

/// Ending the hover, release, Escape (including a dropped touch) and switching tools clear the
/// cached hover and guides. A fresh cursor still snaps as a press does. Alt lends the raw
/// Add Anchor Point tool, with no Scissors guide.
#[test]
fn scissors_clears_its_snap_when_the_interaction_ends_or_alt_takes_over() {
    let (d, rect) = doc_with_rect();
    let (selected, paint) = (Selection::default(), paint());
    let c = cx(&d, &selected, &paint);
    for ending in 0..7 {
        let mut tool = AnchorTool::new("scissors");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 204.0, 140.0));
        assert!(!tool.overlays(&c).is_empty());
        match ending {
            0 => {
                tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 204.0, 140.0));
            }
            1 => {
                tool.key(&c, ToolKey::Escape, Mods::default());
            }
            2 => {
                tool.drop_press(&c);
            }
            3 => {
                tool.deactivate(&c);
            }
            4 => tool.hover_ended(&c),
            _ => {
                let alt = Mods { alt: true, ..Mods::default() };
                let kind = if ending == 5 { PointerKind::Move } else { PointerKind::Down };
                let event = PointerEvent::new(kind, 170.0, 201.0);
                let mut add = AnchorTool::new("addAnchor");
                let actions = tool.pointer(&c, &event.with_mods(alt));
                assert_eq!(actions, add.pointer(&c, &event));
                if kind == PointerKind::Down {
                    assert!(matches!(&actions[..], [Action::Exec(command, _)] if command == "path.insertAnchor"));
                }
                assert_eq!(tool.cursor(&c, event.pos, alt), Cursor::PenAdd);
            }
        }
        assert!(tool.overlays(&c).is_empty(), "ending {ending}");
        assert!(tool.current_scissors_hover(&c).is_none(), "ending {ending}");
        assert!(tool.scissors_snap.is_current(&c, &[]), "ending {ending}: valid geometry targets remain cached");
        assert_eq!(tool.cursor(&c, Point::new(204.0, 140.0), Mods::default()), Cursor::Scissors, "ending {ending}");
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 204.0, 140.0));
        assert!(scissors_cut_at(&d, rect, &actions).distance(Point::new(200.0, 140.0)) < 1e-6);
    }
}

/// With Alt held the Scissors tool acts as the Add Anchor Point tool: a click sends what the Add
/// Anchor Point tool's click sends (an anchor inserted on a segment, nothing away from every path)
/// and never splits, and the cursor is the Add Anchor Point tool's everywhere. Without Alt it cuts
/// again.
#[test]
fn scissors_with_alt_adds_an_anchor() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = AnchorTool::new("scissors");
    let mut add = AnchorTool::new("addAnchor");
    let alt = Mods { alt: true, ..Mods::default() };
    for (x, y) in [(200.0, 150.0), (150.0, 101.0), (200.0, 100.0), (400.0, 400.0)] {
        let down = PointerEvent::new(PointerKind::Down, x, y);
        let a = t.pointer(&cx, &down.with_mods(alt));
        assert_eq!(a, add.pointer(&cx, &down), "({x}, {y})");
        assert!(!a.iter().any(|a| matches!(a, Action::Exec(c, _) if c == "path.split")), "({x}, {y})");
        assert_eq!(t.cursor(&cx, Point::new(x, y), alt), Cursor::PenAdd, "({x}, {y})");
    }
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 150.0).with_mods(alt));
    assert!(matches!(&a[..], [Action::Exec(c, v)] if c == "path.insertAnchor" && v["id"] == id.0 && v["segment"] == 1));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 150.0));
    assert!(matches!(&a[..], [Action::Exec(c, v)] if c == "path.split" && v["id"] == id.0 && v["segment"] == 1));
    assert_eq!(t.cursor(&cx, Point::new(200.0, 150.0), Mods::default()), Cursor::Scissors);
    assert_eq!(t.cursor(&cx, Point::new(400.0, 400.0), Mods::default()), Cursor::ScissorsNotAllowed);
}

/// With Shift+Alt held the Scissors tool marks the cut and shows its cursors as a plain hover does, and a click cuts
/// there with the width profile cut too. Away from every path it does nothing.
#[test]
fn scissors_with_shift_alt_cuts_the_width_profile_too() {
    let (d, id) = doc_with_rect();
    let (selected, paint) = (Selection::default(), paint());
    let cx = cx(&d, &selected, &paint);
    let shift_alt = Mods { shift: true, alt: true, ..Mods::default() };
    let hover = |mods| {
        let mut tool = AnchorTool::new("scissors");
        tool.pointer(&cx, &PointerEvent::new(PointerKind::Move, 204.0, 140.0).with_mods(mods));
        tool
    };
    let (plain, mut tool) = (hover(Mods::default()), hover(shift_alt));
    assert_eq!(review_8655_markers(&tool, &cx).len(), 1, "the cut is marked");
    assert_eq!(tool.overlays(&cx), plain.overlays(&cx));
    let at = Point::new(204.0, 140.0);
    assert_eq!(tool.cursor(&cx, at, shift_alt), Cursor::Scissors);

    let actions = tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(shift_alt));
    assert!(scissors_cut_at(&d, id, &actions).distance(Point::new(200.0, 140.0)) < 1e-6);
    let cuts_profile = |actions: &[Action]| matches!(actions, [Action::Exec(_, args)] if args["cutWidthProfile"] == true);
    assert!(cuts_profile(&actions), "{actions:?}");
    let actions = tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(!cuts_profile(&actions), "a plain click leaves the profile alone: {actions:?}");

    let away = Point::new(400.0, 400.0);
    assert_eq!(tool.cursor(&cx, away, shift_alt), Cursor::ScissorsNotAllowed);
    assert_eq!(tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, away.x, away.y).with_mods(shift_alt)), vec![]);
}

/// The Add Anchor Point, Delete Anchor Point, Anchor Point and Scissors tools pick anchors and
/// segments only on the art a click can pick: not on a Shaper Group's original shapes unless
/// they are isolated (Construction mode), and in isolation mode only on the isolated object.
#[test]
fn anchor_tools_leave_out_shaper_sources_and_art_outside_isolation() {
    let (d, _, sources, face) = doc_with_shaper_group();
    let rect = d.layers[0].children().unwrap()[0].id;
    let b = d.node(sources).and_then(|n| n.children()).unwrap()[1].id;
    let (s, p) = (Selection::default(), paint());
    // The path the first command of a press with `tool` at (x, y) acts on.
    let picked = |isolation: Option<NodeId>, tool: &str, x: f64, y: f64| {
        let cx = ToolContext { isolation, ..cx(&d, &s, &p) };
        let mut t = AnchorTool::new(tool);
        let mut a = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, x, y));
        a.extend(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x + 20.0, y - 10.0)));
        a.iter().find_map(|a| match a {
            Action::Exec(_, v) | Action::Preview(_, v) => v["id"].as_u64().map(NodeId),
            _ => None,
        })
    };
    // The second square's top right corner and its right side, which only its original shape
    // has.
    for (tool, x, y) in [("deleteAnchor", 150.0, 300.0), ("anchorPoint", 150.0, 300.0), ("addAnchor", 150.0, 350.0), ("scissors", 150.0, 350.0)] {
        assert_eq!(picked(None, tool, x, y), None, "{tool}");
        assert_eq!(picked(Some(sources), tool, x, y), Some(b), "{tool}");
    }
    // The face's top left corner, outside the isolated rectangle.
    assert_eq!(picked(None, "deleteAnchor", 0.0, 300.0), Some(face));
    assert_eq!(picked(Some(rect), "deleteAnchor", 0.0, 300.0), None);
    assert_eq!(picked(Some(rect), "deleteAnchor", 100.0, 100.0), Some(rect));
}

/// #10862: selected type on a path's path takes the Anchor Point, Add and Delete Anchor Point tools
/// as a path does; Scissors leaves it alone, and type that is not selected is not picked.
#[test]
fn anchor_tools_edit_selected_type_on_a_path() {
    let (d, text) = doc_with_path_type();
    let p = paint();
    let mut s = Selection::default();
    s.add(text);
    let names = |a: &[Action]| -> Vec<(String, u64)> {
        a.iter()
            .filter_map(|x| match x {
                Action::Preview(c, v) | Action::Exec(c, v) => Some((c.clone(), v["id"].as_u64()?)),
                _ => None,
            })
            .collect()
    };
    let gesture = |sel: &Selection, tool: &str, from: (f64, f64), to: (f64, f64)| {
        let cx = cx(&d, sel, &p);
        let mut t = AnchorTool::new(tool);
        let mut out = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, from.0, from.1));
        if from != to {
            out.extend(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, to.0, to.1)));
        }
        out.extend(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, to.0, to.1)));
        names(&out)
    };
    let convert = gesture(&s, "anchorPoint", (400.0, 300.0), (420.0, 260.0));
    assert!(convert.contains(&("path.convertAnchor".into(), text.0)), "{convert:?}");
    assert_eq!(gesture(&s, "addAnchor", (250.0, 300.0), (250.0, 300.0)), vec![("path.insertAnchor".to_string(), text.0)]);
    assert_eq!(gesture(&s, "deleteAnchor", (400.0, 300.0), (400.0, 300.0)), vec![("path.removeAnchor".to_string(), text.0)]);
    assert!(gesture(&s, "scissors", (250.0, 300.0), (250.0, 300.0)).is_empty(), "Scissors does not cut type");
    let none = Selection::default();
    assert!(gesture(&none, "anchorPoint", (400.0, 300.0), (420.0, 260.0)).is_empty(), "type that is not selected");
}

/// #10862: the anchors of selected type on a path's path show with the tools that edit them (the
/// canvas draws only a path's own), not with Scissors, and not when the type is not selected.
#[test]
fn anchor_tools_show_the_anchors_of_selected_type_on_a_path() {
    let (d, text) = doc_with_path_type();
    let p = paint();
    let mut s = Selection::default();
    s.add(text);
    let anchors =
        |o: Vec<Overlay>| -> Vec<Point> { o.into_iter().filter_map(|o| if let Overlay::Anchor { p, .. } = o { Some(p) } else { None }).collect() };
    let ends = [Point::new(100.0, 300.0), Point::new(400.0, 300.0)];
    let selected = cx(&d, &s, &p);
    for tool in ["anchorPoint", "addAnchor", "deleteAnchor"] {
        assert_eq!(anchors(AnchorTool::new(tool).overlays(&selected)), ends, "{tool}");
    }
    assert_eq!(anchors(crate::pen::PenTool::default().overlays(&selected)), ends, "pen");
    assert!(anchors(AnchorTool::new("scissors").overlays(&selected)).is_empty());
    let none = Selection::default();
    assert!(anchors(AnchorTool::new("anchorPoint").overlays(&cx(&d, &none, &p))).is_empty());
}

#[test]
fn anchor_point_drag_pulls_handles_click_converts() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 120.0, 90.0));
    assert_eq!(a[0], Action::Begin("Convert Anchor Point".into()));
    assert!(matches!(&a[1], Action::Preview(c, v) if c == "path.convertAnchor" && v["to"] == "smooth" && v["id"] == id.0));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 120.0, 90.0)), vec![Action::Commit]);
    // Clicking a corner without handles does nothing.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 100.0, 100.0)).is_empty());
    // Dragging a segment reshapes it.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 200.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 150.0, 230.0));
    assert!(matches!(&a[1], Action::Preview(c, v) if c == "path.reshapeSegment" && v["dy"] == 30.0));
}

/// Shift held while a segment is dragged keeps its handles at right angles to the line between
/// its anchors (`perpendicular`).
#[test]
fn shift_reshapes_a_segment_perpendicular() {
    let (d, id) = doc_with_rect();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Mods::default() };
    for (mods, perpendicular) in [(Mods::default(), false), (shift, true)] {
        let mut t = AnchorTool::new("anchorPoint");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 200.0));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 160.0, 230.0).with_mods(mods));
        assert!(
            matches!(&a[1], Action::Preview(c, v) if c == "path.reshapeSegment" && v["id"] == id.0 && v["perpendicular"] == perpendicular),
            "{a:?}"
        );
    }
}

/// #494: the Anchor Point tool picks within Selection & Anchor Display → Tolerance, and drags
/// only the handles shown.
#[test]
fn anchor_point_picks_within_the_tolerance_and_drags_shown_handles() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0), Point::new(300.0, 300.0)], false);
    sp.anchors[1] = craft_geom::Anchor::smooth(Point::new(200.0, 300.0), Point::new(240.0, 300.0));
    let path = craft_geom::PathData::single(sp);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let press = |c: &ToolContext, x: f64, y: f64| {
        let mut t = AnchorTool::new("anchorPoint");
        t.pointer(c, &PointerEvent::new(PointerKind::Down, x, y));
        t.pointer(c, &PointerEvent::new(PointerKind::Drag, x + 10.0, y + 30.0))
    };
    let dragged = |a: Vec<Action>| match a.as_slice() {
        [Action::Begin(_), Action::Preview(c, _)] => c.clone(),
        _ => String::new(),
    };
    // The segment 6 px off: picked with an 8 px tolerance, not with the default 3 px.
    assert_eq!(dragged(press(&cx(&d, &s, &p), 150.0, 306.0)), "");
    let wide = ToolContext { selection_tolerance: 8.0, ..cx(&d, &s, &p) };
    assert_eq!(dragged(press(&wide, 150.0, 306.0)), "path.reshapeSegment");
    // The middle anchor's handle drags; with Show handles when multiple anchors are selected
    // off it's hidden (three anchors selected) and the press finds the segment under it.
    assert_eq!(dragged(press(&cx(&d, &s, &p), 240.0, 301.0)), "path.setHandle");
    let single = ToolContext { handles_multiple: false, ..cx(&d, &s, &p) };
    assert_eq!(dragged(press(&single, 240.0, 301.0)), "path.reshapeSegment");
}

#[test]
fn anchor_point_labels_the_visible_direction_handle() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0), Point::new(300.0, 300.0)], false);
    sp.anchors[1] = craft_geom::Anchor::smooth(Point::new(200.0, 300.0), Point::new(240.0, 300.0));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, craft_geom::PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let c = ToolContext { smart_guides: true, anchor_path_labels: true, ..cx(&d, &s, &p) };
    let mut t = AnchorTool::new("anchorPoint");
    let label = |t: &AnchorTool, c: &ToolContext| {
        t.overlays(c).iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == Point::new(240.0, 300.0) && text == "handle"))
    };
    t.pointer(&c, &PointerEvent::new(PointerKind::Move, 240.0, 301.0));
    assert!(label(&t, &c));
    assert!(!label(&t, &ToolContext { smart_guides: false, ..cx(&d, &s, &p) }));
    assert!(!label(&t, &ToolContext { anchor_path_labels: false, ..cx(&d, &s, &p) }));
    assert!(!label(&t, &ToolContext { handles_multiple: false, ..cx(&d, &s, &p) }));
    t.hover_ended(&c);
    assert!(!label(&t, &c));
}

/// #2267: clicking a handle end retracts that handle only; the anchor becomes a corner and
/// keeps the other handle, as Illustrator's Anchor Point tool does.
#[test]
fn anchor_point_click_on_a_handle_retracts_only_that_handle() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0), Point::new(300.0, 300.0)], false);
    sp.anchors[1] = craft_geom::Anchor::smooth(Point::new(200.0, 300.0), Point::new(240.0, 320.0));
    let path = craft_geom::PathData::single(sp);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let retract = |which: &str| {
        vec![Action::Exec(
            "path.setHandle".into(),
            json!({"id": id.0, "subpath": 0, "anchor": 1, "which": which, "x": 200.0, "y": 300.0, "independent": true}),
        )]
    };
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 240.0, 320.0));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 240.0, 320.0)), retract("out"));
    // A hand that shakes by a pixel still clicks; the incoming handle sits opposite, at (160, 280).
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 160.0, 280.0));
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 160.5, 280.5)).is_empty());
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 160.5, 280.5)), retract("in"));
    // The command leaves the other handle where it was.
    let mut a = craft_geom::Anchor::smooth(Point::new(200.0, 300.0), Point::new(240.0, 320.0));
    a.set_handle(true, a.p, true);
    assert!(!a.has_out());
    assert_eq!(a.h_in, Point::new(160.0, 280.0));
}

/// Shift held at the press on an anchor moves it, handles and all, instead of pulling out
/// handles; Shift still held keeps the move at 45° steps, released frees it. A Shift-click
/// that doesn't move leaves the anchor as it was.
#[test]
fn anchor_point_shift_drag_moves_the_anchor() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0), Point::new(300.0, 300.0)], false);
    sp.anchors[1] = craft_geom::Anchor::smooth(Point::new(200.0, 300.0), Point::new(240.0, 320.0));
    let path = craft_geom::PathData::single(sp);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let s = Selection::default();
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Mods::default() };
    let moved = |x: f64, y: f64| Action::Preview("path.moveAnchor".into(), json!({"id": id.0, "subpath": 0, "anchor": 1, "x": x, "y": y}));
    let mut t = AnchorTool::new("anchorPoint");
    // Pressed a pixel off the anchor: it keeps that offset to the pointer.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 201.0, 301.0).with_mods(shift));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 231.0, 341.0));
    assert_eq!(a, vec![Action::Begin("Move".into()), moved(230.0, 340.0)]);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 241.0, 306.0).with_mods(shift));
    assert!(
        matches!(&a[..], [Action::Preview(c, v)] if c == "path.moveAnchor" && v["y"].as_f64().is_some_and(|y| (y - 300.0).abs() < 1e-9)),
        "{a:?}"
    );
    assert_eq!(t.cursor(&cx, Point::new(241.0, 306.0), shift), Cursor::Arrow);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 241.0, 306.0)), vec![Action::Commit]);
    // Without Shift the same press still pulls out handles.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 300.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 230.0, 340.0));
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, _)] if c == "path.convertAnchor"), "{a:?}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 230.0, 340.0));
    // A Shift-click that doesn't move does nothing (no conversion to a corner).
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 300.0).with_mods(shift));
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 200.0, 300.0).with_mods(shift)).is_empty());
}

/// Shift pressed once a drag from an anchor is under way keeps the handles it pulls out at 45°
/// steps round the anchor, on a path and on a selected blend's spine; released, it frees them.
#[test]
fn anchor_point_shift_mid_drag_constrains_pulled_out_handles() {
    let shift = Mods { shift: true, ..Mods::default() };
    // The handle point a drag's preview gives `cmd`.
    let target = |a: &[Action], cmd: &str| match a.last() {
        Some(Action::Preview(c, v)) if c == cmd => v["x"].as_f64().zip(v["y"].as_f64()).map(|(x, y)| Point::new(x, y)),
        _ => None,
    };
    // The rectangle's corner at (100, 100).
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 140.0, 92.0));
    assert_eq!(target(&a, "path.convertAnchor"), Some(Point::new(140.0, 92.0)), "free without Shift: {a:?}");
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 140.0, 92.0).with_mods(shift));
    let q = target(&a, "path.convertAnchor").unwrap_or_default();
    assert!((q.y - 100.0).abs() < 1e-9 && q.x > 100.0, "level with the anchor: {a:?}");
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 106.0, 140.0).with_mods(shift));
    let q = target(&a, "path.convertAnchor").unwrap_or_default();
    assert!((q.x - 100.0).abs() < 1e-9 && q.y > 100.0, "straight below the anchor: {a:?}");
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 106.0, 140.0));
    assert_eq!(target(&a, "path.convertAnchor"), Some(Point::new(106.0, 140.0)), "free again once Shift is up: {a:?}");
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Up, 106.0, 140.0)), vec![Action::Commit]);
    // A selected blend's spine corner at (160, 310).
    let (d, _, sel) = blend_spine_doc(false);
    let c = cx(&d, &sel, &p);
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 160.0, 310.0));
    t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 160.0, 340.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 200.0, 318.0).with_mods(shift));
    let q = target(&a, "object.blend.spine.convertAnchor").unwrap_or_default();
    assert!((q.y - 310.0).abs() < 1e-9 && q.x > 160.0, "level with the spine point: {a:?}");
}

/// Shift on handles pulled out of an anchor constrains them round the anchor in the document a
/// preview edits (the document as the interaction began), not round where the last preview
/// showed it, so the handles the command makes stay on the 45° steps.
#[test]
fn anchor_point_shift_pulls_out_round_the_anchor_the_preview_edits() {
    let shift = Mods { shift: true, ..Mods::default() };
    // The rectangle's corner at (100, 100) as the interaction began.
    let (began, id) = doc_with_rect();
    // The document shown: every anchor moved by (10, 20), as a previewed edit left them.
    let mut shown = began.clone();
    if let Some(pd) = shown.node_mut(id).and_then(|n| n.path_data_mut()) {
        for sp in &mut pd.subpaths {
            for a in &mut sp.anchors {
                a.p = Point::new(a.p.x + 10.0, a.p.y + 20.0);
            }
        }
    }
    let (s, p) = (Selection::default(), paint());
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&cx(&began, &s, &p), &PointerEvent::new(PointerKind::Down, 100.0, 100.0));
    let c = ToolContext { interaction_doc: Some(&began), ..cx(&shown, &s, &p) };
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 140.0, 92.0).with_mods(shift));
    match a.last() {
        Some(Action::Preview(cmd, v)) if cmd == "path.convertAnchor" => {
            let y = v["y"].as_f64().unwrap_or(f64::NAN);
            assert!((y - 100.0).abs() < 1e-9, "level with the anchor as the interaction began: {a:?}");
        }
        other => panic!("expected a path.convertAnchor preview, got {other:?}"),
    }
}

const SPACE: Mods = Mods { alt: false, cmd: false, ctrl: false, shift: false, space: true };

/// A selected open path along y = 300 whose middle anchor, at (200, 300), is smooth with its outgoing
/// handle at (240, 320).
fn smooth_middle_doc() -> (vectorcraft_doc::Document, NodeId, Selection) {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0), Point::new(300.0, 300.0)], false);
    sp.anchors[1] = Anchor::smooth(Point::new(200.0, 300.0), Point::new(240.0, 320.0));
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, craft_geom::PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    (d, id, s)
}

/// The command of the only preview in `actions`, with where it puts the handle and `at`.
fn placed(actions: &[Action]) -> (&str, Point, Option<Point>) {
    let [Action::Preview(c, v)] = actions else { panic!("expected one preview: {actions:?}") };
    let point = |x: &serde_json::Value, y: &serde_json::Value| Some(Point::new(x.as_f64()?, y.as_f64()?));
    (c, point(&v["x"], &v["y"]).unwrap(), point(&v["at"][0], &v["at"][1]))
}

/// #3694: Space held mid-drag on a convert moves the anchor with the handles pulled out so far, and
/// once it is let go the drag shapes them round the anchor's new place.
#[test]
fn anchor_point_space_mid_drag_moves_the_anchor() {
    let (d, id, s) = smooth_middle_doc();
    let p = paint();
    let cx = ToolContext { measurement_labels: true, ..cx(&d, &s, &p) };
    let shaped = |x: f64, y: f64, at: [f64; 2]| {
        let params = json!({"id": id.0, "subpath": 0, "anchor": 1, "to": "smooth", "x": x, "y": y, "at": at});
        vec![Action::Preview("path.convertAnchor".into(), params)]
    };
    let measured = |t: &AnchorTool| t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Measure { .. }));
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 300.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 230.0, 340.0));
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(c, v)] if c == "path.convertAnchor" && v.get("at").is_none()), "{a:?}");
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 240.0, 350.0).with_mods(SPACE));
    assert_eq!(a, shaped(240.0, 350.0, [210.0, 310.0]));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 250.0, 365.0).with_mods(SPACE));
    assert_eq!(a, shaped(250.0, 365.0, [220.0, 325.0]));
    assert!(measured(&t), "the move is measured");
    assert_eq!(t.cursor(&cx, Point::new(250.0, 365.0), SPACE), Cursor::Arrow);
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 260.0, 370.0));
    assert_eq!(a, shaped(260.0, 370.0, [220.0, 325.0]), "the anchor stays where Space left it");
    assert!(!measured(&t), "the handles are not measured");
    assert_eq!(t.cursor(&cx, Point::new(260.0, 370.0), Mods::default()), Cursor::AnchorPoint);
    // Space again goes on from there.
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 265.0, 371.0).with_mods(SPACE));
    assert_eq!(a, shaped(265.0, 371.0, [225.0, 326.0]));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 265.0, 371.0)), vec![Action::Commit]);
    // The next drag starts without that move.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 300.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 230.0, 340.0));
    assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(_, v)] if v.get("at").is_none()), "{a:?}");
}

/// Space held before the drag has shaped anything moves the anchor with the handles it has, by the
/// moves made with it held; the handles are shaped from there once it is let go.
#[test]
fn anchor_point_space_before_shaping_moves_the_anchor_as_it_is() {
    let (d, _, s) = smooth_middle_doc();
    let p = paint();
    let plain = ToolContext { zoom: 1.0, smart_guides: false, snap_to_point: false, snap_to_pixel: false, snap_to_grid: false, ..cx(&d, &s, &p) };
    for (from, shaping) in [(Point::new(200.0, 300.0), "path.convertAnchor"), (Point::new(240.0, 320.0), "path.setHandle")] {
        let mut t = AnchorTool::new("anchorPoint");
        t.pointer(&plain, &PointerEvent::new(PointerKind::Down, from.x, from.y));
        // Inside the drag threshold.
        assert!(t.pointer(&plain, &PointerEvent::new(PointerKind::Drag, from.x + 1.0, from.y).with_mods(SPACE)).is_empty());
        let a = t.pointer(&plain, &PointerEvent::new(PointerKind::Drag, from.x + 11.0, from.y + 5.0).with_mods(SPACE));
        assert!(matches!(a.first(), Some(Action::Begin(_))), "{a:?}");
        let moved = ("path.moveAnchor", Point::new(210.0, 305.0), None);
        assert_eq!(placed(&a[1..]), moved, "{shaping}");
        // Space let go, then another key pressed, before the pointer moves on: nothing is shaped yet.
        for mods in [Mods::default(), Mods { alt: true, ..Mods::default() }] {
            let a = t.pointer(&plain, &PointerEvent::new(PointerKind::Drag, from.x + 11.0, from.y + 5.0).with_mods(mods));
            assert_eq!(placed(&a), moved, "{shaping}");
        }
        let to = from + Vec2::new(30.0, 25.0);
        let a = t.pointer(&plain, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
        assert_eq!(placed(&a), (shaping, to, Some(Point::new(210.0, 305.0))));
    }
}

/// With Shift, the handles stay at 45° steps round the place Space has moved the anchor to.
#[test]
fn anchor_point_shift_constrains_round_the_anchor_space_moved() {
    let (d, _, s) = smooth_middle_doc();
    let p = paint();
    let c = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let shift = Mods { shift: true, ..Mods::default() };
    for from in [Point::new(200.0, 300.0), Point::new(240.0, 320.0)] {
        let mut t = AnchorTool::new("anchorPoint");
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, from.x, from.y));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 250.0, 303.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 260.0, 343.0).with_mods(SPACE));
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 270.0, 345.0).with_mods(shift));
        let (_, q, at) = placed(&a);
        assert_eq!(at, Some(Point::new(210.0, 340.0)));
        assert!((q.y - 340.0).abs() < 1e-9 && q.x > 210.0, "level with the moved anchor: {a:?}");
        // Shift let go as Space goes down: the handle follows the pointer again, as with the Pen.
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 275.0, 350.0).with_mods(SPACE));
        let (_, q, at) = placed(&a);
        assert_eq!(at, Some(Point::new(215.0, 345.0)));
        assert_eq!(q, Point::new(275.0, 350.0));
    }
}

/// A handle that snapped to a guide keeps its distance from the pointer while Space moves it with its
/// anchor, does not jump when Space is let go, and is shaped from there. Alt links it on the way.
#[test]
fn anchor_point_space_carries_a_snapped_handle() {
    let (mut d, _, s) = smooth_middle_doc();
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(false, 330.0));
    d.add_ruler_guide(&vectorcraft_doc::Guide::new(true, 296.0));
    let p = paint();
    let c = cx(&d, &s, &p);
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 240.0, 320.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 285.0, 329.0));
    assert_eq!(placed(&a[1..]), ("path.setHandle", Point::new(285.0, 330.0), None));
    let to = PointerEvent::new(PointerKind::Drag, 295.0, 350.0);
    let carried = ("path.setHandle", Point::new(295.0, 351.0), Some(Point::new(210.0, 321.0)));
    assert_eq!(placed(&t.pointer(&c, &to.with_mods(SPACE))), carried);
    let a = t.pointer(&c, &to.with_mods(Mods { alt: true, ..SPACE }));
    assert_eq!(placed(&a), carried);
    assert!(matches!(&a[..], [Action::Preview(_, v)] if v["link"] == json!(true)), "{a:?}");
    assert_eq!(placed(&t.pointer(&c, &to)), carried, "Space let go without a move");
    let a = t.pointer(&c, &to.with_mods(Mods { alt: true, ..Mods::default() }));
    assert_eq!(placed(&a), carried, "Alt pressed without a move");
    assert!(matches!(&a[..], [Action::Preview(_, v)] if v["link"] == json!(true)), "{a:?}");
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 320.0, 350.0));
    assert_eq!(placed(&a), ("path.setHandle", Point::new(320.0, 351.0), Some(Point::new(210.0, 321.0))));

    let ev = PointerEvent::new(PointerKind::Drag, 325.0, 355.0);
    let a = t.pointer(&c, &ev.with_mods(Mods { shift: true, ..SPACE }));
    let (_, q, at) = placed(&a);
    assert_eq!(at, Some(Point::new(215.0, 326.0)));
    assert_eq!(q.y, 326.0);
    let a = t.pointer(&c, &ev.with_mods(SPACE));
    assert_eq!(placed(&a), ("path.setHandle", ev.pos, at));
}

#[test]
fn anchor_point_snaps_to_the_moved_anchor_with_deferred_previews() {
    let (d, _, s) = smooth_middle_doc();
    let p = paint();
    let c = ToolContext { smart_guides: false, snap_to_point: true, interaction_doc: Some(&d), ..cx(&d, &s, &p) };
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 240.0, 320.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 300.0, 370.0).with_mods(SPACE));
    assert_eq!(placed(&a[1..]), ("path.moveAnchor", Point::new(260.0, 350.0), None));

    for (x, y, expected) in [(201.0, 300.0, 201.0), (261.0, 350.0, 260.0), (301.0, 300.0, 300.0)] {
        let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, x, y));
        assert_eq!(placed(&a), ("path.setHandle", Point::new(expected, y), Some(Point::new(260.0, 350.0))));
    }
}

/// With handles hidden while several anchors are selected, the ones being shaped stay shown while
/// Space moves their anchor.
#[test]
fn anchor_point_shows_the_shaped_handles_during_a_space_move() {
    let (mut d, id, s) = smooth_middle_doc();
    let p = paint();
    let mut t = AnchorTool::new("anchorPoint");
    {
        let c = ToolContext { handles_multiple: false, ..cx(&d, &s, &p) };
        t.pointer(&c, &PointerEvent::new(PointerKind::Down, 200.0, 300.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 230.0, 340.0));
        t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 240.0, 350.0).with_mods(SPACE));
    }
    // The document as the last preview left it.
    let anchor = Anchor::smooth(Point::new(210.0, 310.0), Point::new(240.0, 350.0));
    *d.node_mut(id).unwrap().path_data_mut().unwrap().anchor_mut(0, 1).unwrap() = anchor;
    let c = ToolContext { handles_multiple: false, ..cx(&d, &s, &p) };
    let handles: Vec<Point> = t.overlays(&c).into_iter().filter_map(|o| if let Overlay::Handle { p, .. } = o { Some(p) } else { None }).collect();
    assert_eq!(handles, [anchor.h_in, anchor.h_out]);
}

#[test]
fn anchor_point_space_moves_the_original_spine_anchor_after_pinning() {
    let (began, id, sel) = blend_spine_doc(true);
    let mut shown = began.clone();
    let vectorcraft_doc::NodeKind::Blend { spec, .. } = &mut shown.node_mut(id).unwrap().kind else {
        panic!("expected a blend");
    };
    spec.spine.as_mut().unwrap().subpaths[0].anchors.insert(1, Anchor::corner(Point::new(145.0, 310.0)));
    spec.key_anchors = vec![0, 3];
    let paint = paint();
    let initial = cx(&began, &sel, &paint);
    let preview = ToolContext { interaction_doc: Some(&began), ..cx(&shown, &sel, &paint) };
    for (down, command) in
        [(Point::new(160.0, 310.0), "object.blend.spine.convertAnchor"), (Point::new(190.0, 330.0), "object.blend.spine.moveAnchor")]
    {
        let mut tool = AnchorTool::new("anchorPoint");
        tool.pointer(&initial, &PointerEvent::new(PointerKind::Down, down.x, down.y));
        let drag = PointerEvent::new(PointerKind::Drag, down.x + 5.0, down.y + 15.0);
        assert!(matches!(&tool.pointer(&initial, &drag)[..], [Action::Begin(_), Action::Preview(..)]));
        let to = down + Vec2::new(25.0, 20.0);
        let actions = tool.pointer(&preview, &PointerEvent::new(PointerKind::Drag, to.x, to.y).with_mods(SPACE));
        let moved = Some(Point::new(180.0, 315.0));
        assert_eq!(placed(&actions), (command, to, moved));
        assert!(matches!(&actions[..], [Action::Preview(_, v)] if v["anchor"] == 1), "{actions:?}");
        let to = to + Vec2::new(4.0, 6.0);
        let actions = tool.pointer(&preview, &PointerEvent::new(PointerKind::Drag, to.x, to.y));
        assert_eq!(placed(&actions), (command, to, moved), "shaped from the moved point");
        // Held from the start, Space moves the point with the handles it has.
        let mut tool = AnchorTool::new("anchorPoint");
        tool.pointer(&initial, &PointerEvent::new(PointerKind::Down, down.x, down.y));
        let actions = tool.pointer(&initial, &drag.with_mods(SPACE));
        assert_eq!(placed(&actions[1..]), ("object.blend.spine.moveAnchor", Point::new(165.0, 325.0), None));
        assert!(matches!(actions.last(), Some(Action::Preview(_, v)) if v.get("handle").is_none()), "{actions:?}");
    }
}

/// Escape during a drag cancels it, whatever the drag does, and the release after it does
/// nothing; Enter leaves the drag alone. After a press that has not moved, Escape drops the press,
/// so its release does not make the smooth anchor a corner.
#[test]
fn escape_cancels_an_anchor_point_drag() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0), Point::new(300.0, 300.0)], false);
    sp.anchors[1] = craft_geom::Anchor::smooth(Point::new(200.0, 300.0), Point::new(240.0, 320.0));
    let path = craft_geom::PathData::single(sp);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let shift = Mods { shift: true, ..Mods::default() };
    let space = Mods { space: true, ..Mods::default() };
    // (what, the press, its modifiers, Space held during the second drag step)
    for (what, x, y, mods, spaced) in [
        ("convert", 100.0, 300.0, Mods::default(), false),
        ("handle", 240.0, 320.0, Mods::default(), false),
        ("segment", 150.0, 200.0, Mods::default(), false),
        ("shift move", 200.0, 300.0, shift, false),
        ("space move", 100.0, 300.0, Mods::default(), true),
    ] {
        let mut t = AnchorTool::new("anchorPoint");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, x, y).with_mods(mods));
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x + 20.0, y + 30.0));
        assert!(matches!(&a[..], [Action::Begin(_), Action::Preview(..)]), "{what}: {a:?}");
        let step = if spaced { space } else { Mods::default() };
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x + 30.0, y + 40.0).with_mods(step));
        assert_eq!(matches!(&a[..], [Action::Preview(c, _)] if c == "path.moveAnchor"), what == "shift move", "{what}: {a:?}");
        assert_eq!(matches!(&a[..], [Action::Preview(c, v)] if c == "path.convertAnchor" && v.get("at").is_some()), spaced, "{what}: {a:?}");
        assert!(t.key(&cx, ToolKey::Enter, Mods::default()).is_empty(), "{what}: Enter leaves the drag alone");
        assert!(t.busy(), "{what}");
        assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel], "{what}: Escape cancels the drag");
        assert!(!t.busy(), "{what}");
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x + 40.0, y + 50.0)).is_empty(), "{what}: the drag is over");
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, x + 40.0, y + 50.0)).is_empty(), "{what}: the release does nothing");
        assert!(t.overlays(&cx).iter().all(|o| !matches!(o, Overlay::Measure { .. })), "{what}: no readout stays");
    }
    // A click on the smooth anchor makes it a corner; Escape between press and release drops it.
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 200.0, 300.0));
    assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty(), "nothing began, so nothing is canceled");
    assert!(!t.busy());
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 200.0, 300.0)).is_empty());
    // With nothing pressed, Escape is not the tool's.
    assert!(t.key(&cx, ToolKey::Escape, Mods::default()).is_empty());
}

#[test]
fn anchor_point_shift_drag_honors_measurement_labels() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, craft_geom::PathData::single(sp), vectorcraft_doc::Appearance::default_art())).unwrap();
    let s = Selection::default();
    let p = paint();
    let base = cx(&d, &s, &p);
    let on = ToolContext { measurement_labels: true, ..base };
    let off = ToolContext { measurement_labels: false, ..base };
    let shift = Mods { shift: true, ..Mods::default() };
    let mut t = AnchorTool::new("anchorPoint");
    t.pointer(&on, &PointerEvent::new(PointerKind::Down, 200.0, 300.0).with_mods(shift));
    t.pointer(&on, &PointerEvent::new(PointerKind::Drag, 230.0, 340.0));
    let want = on.offset_label(30.0, 40.0);
    assert!(t.overlays(&on).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == &want)));
    assert!(!t.overlays(&off).iter().any(|o| matches!(o, Overlay::Measure { .. })));
}

/// Disabled Drawing pixel snapping must behave like the same effective art-snap mode.
/// Drawing enabled is the ordinary pixel-priority control at this integer cut point, where a label
/// says what the cut lies on.
#[test]
fn scissors_drawing_pixel_option_keeps_valid_isolated_cuts() {
    let (mut d, rect) = doc_with_rect();
    let outside = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        1,
        vectorcraft_doc::Node::path(
            outside,
            craft_geom::shapes::line(Point::new(150.0, 103.5), Point::new(350.0, 350.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let mut selected = Selection::default();
    selected.set([rect]);
    let paint = paint();
    let at = Point::new(150.0, 100.0);
    for drawing in [true, false] {
        let c = ToolContext {
            isolation: Some(rect),
            smart_guides: true,
            snap_to_point: true,
            snap_to_pixel: true,
            pixel_snap: crate::PixelSnap { drawing, ..Default::default() },
            snap_to_grid: false,
            ..cx(&d, &selected, &paint)
        };
        let mut tool = AnchorTool::new("scissors");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        let labels = scissors_labels(&tool, &c);
        let cursor = tool.cursor(&c, at, Mods::default());
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert!(!actions.is_empty(), "drawing={drawing}: expected a valid isolated cut");
        assert!(scissors_cut_at(&d, rect, &actions).distance(at) < 1e-6, "drawing={drawing}: {actions:?}");
        assert_eq!(cursor, Cursor::Scissors, "drawing={drawing}");
        let pressed = scissors_labels(&tool, &c);
        if drawing {
            assert!(!labels.is_empty(), "the cut on a whole pixel says what it lies on");
            assert!(!pressed.is_empty(), "the press still says what the cut lies on");
            for (text, p) in labels.iter().chain(&pressed) {
                assert_eq!(*p, at, "{text}");
            }
        } else {
            assert!(labels.is_empty(), "rejected outside snap must not guide the raw cut: {labels:?}");
            assert!(pressed.is_empty(), "the press also discards its rejected guide");
        }
    }
}

/// Alt held while dragging a handle links it with the opposite handle (`link`), making the
/// anchor smooth; without Alt the handle moves on its own. Shift with Alt keeps the 45° steps, an
/// Alt-click still retracts the handle, and Escape cancels the linking drag. The Pen, lending the
/// tool for its Alt gestures, keeps moving the handle on its own.
#[test]
fn anchor_point_alt_drag_links_a_handle_with_the_opposite_one() {
    let (mut d, _) = doc_with_rect();
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut sp = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0), Point::new(300.0, 300.0)], false);
    // A corner: handles at (240, 320) and (170, 320), not in line.
    sp.anchors[1] = Anchor::with_handles(Point::new(200.0, 300.0), Point::new(170.0, 320.0), Point::new(240.0, 320.0));
    let path = craft_geom::PathData::single(sp);
    d.insert(Some(l), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let drag = |t: &mut AnchorTool, mods: Mods, x: f64, y: f64| {
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 240.0, 320.0).with_mods(mods));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, x, y).with_mods(mods))
    };
    let set = |x: f64, y: f64, key: &str| {
        let mut params = json!({"id": id.0, "subpath": 0, "anchor": 1, "which": "out", "x": x, "y": y});
        params[key] = json!(true);
        Action::Preview("path.setHandle".into(), params)
    };

    let mut t = AnchorTool::new("anchorPoint");
    assert_eq!(drag(&mut t, alt, 250.0, 340.0), vec![Action::Begin("Reshape".into()), set(250.0, 340.0, "link")]);
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 340.0).with_mods(alt)), vec![Action::Commit]);
    // Without Alt the handle moves on its own, as before.
    assert_eq!(drag(&mut t, Mods::default(), 250.0, 340.0), vec![Action::Begin("Reshape".into()), set(250.0, 340.0, "independent")]);
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 340.0));

    // Shift with Alt: the linked handle stays at 45° steps round its anchor.
    let shift_alt = Mods { shift: true, alt: true, ..Mods::default() };
    let a = drag(&mut t, shift_alt, 250.0, 345.0);
    let Some(Action::Preview(c, args)) = a.get(1) else { panic!("{a:?}") };
    assert_eq!((c.as_str(), &args["link"], args.get("independent")), ("path.setHandle", &json!(true), None));
    let (dx, dy) = (args["x"].as_f64().unwrap_or(f64::NAN) - 200.0, args["y"].as_f64().unwrap_or(f64::NAN) - 300.0);
    assert!(dx > 0.0 && (dx - dy).abs() < 1e-6, "{args}");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 345.0));

    // An Alt-click on the handle retracts it, as a click without Alt does.
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 240.0, 320.0).with_mods(alt));
    assert_eq!(
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 240.0, 320.0).with_mods(alt)),
        vec![Action::Exec(
            "path.setHandle".into(),
            json!({"id": id.0, "subpath": 0, "anchor": 1, "which": "out", "x": 200.0, "y": 300.0, "independent": true})
        )]
    );

    // Escape cancels the linking drag; its release does nothing.
    drag(&mut t, alt, 250.0, 340.0);
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 250.0, 340.0).with_mods(alt)).is_empty());

    // Lent by the Pen, Alt-drag moves the handle on its own.
    let mut lent = AnchorTool::lent_by_pen();
    assert_eq!(drag(&mut lent, alt, 250.0, 340.0), vec![Action::Begin("Reshape".into()), set(250.0, 340.0, "independent")]);
}

/// Alt-dragging a selected blend's spine handle links it with the opposite one.
#[test]
fn anchor_point_alt_drag_links_a_blend_spine_handle() {
    let (d, id, sel) = blend_spine_doc(true);
    let p = paint();
    let c = cx(&d, &sel, &p);
    let alt = Mods { alt: true, ..Mods::default() };
    let mut tool = AnchorTool::new("anchorPoint");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Down, 190.0, 330.0).with_mods(alt));
    let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Drag, 190.0, 350.0).with_mods(alt));
    assert_eq!(
        actions.get(1),
        Some(&Action::Preview(
            "object.blend.spine.moveAnchor".into(),
            json!({"id": id.0, "anchor": 1, "handle": "out", "x": 190.0, "y": 350.0, "link": true})
        ))
    );
    assert_eq!(tool.pointer(&c, &PointerEvent::new(PointerKind::Up, 190.0, 350.0).with_mods(alt)), vec![Action::Commit]);
}

fn review_8655_markers(tool: &AnchorTool, context: &ToolContext) -> Vec<Point> {
    tool.overlays(context)
        .into_iter()
        .filter_map(|overlay| match overlay {
            Overlay::Anchor { p, color, filled: false, size } if color == crate::draw2::FEEDBACK && size == 7.0 => Some(p),
            _ => None,
        })
        .collect()
}

/// Compare the public overlay to geometry reconstructed from the real path.split action,
/// including points projected off the raw pointer and a rejected outside-art snap.
#[test]
fn review_8655_scissors_marker_matches_the_fresh_split_geometry() {
    let paint = paint();
    let mut observed = Vec::new();
    for scenario in 0..5 {
        let (mut d, mut target, mut selected) = if scenario == 1 {
            scissors_crossing()
        } else {
            let (d, id) = doc_with_rect();
            (d, id, Selection::default())
        };
        if scenario == 3 {
            let outside = d.alloc_id();
            d.insert(
                Some(d.layers[0].id),
                1,
                vectorcraft_doc::Node::path(
                    outside,
                    craft_geom::shapes::line(Point::new(150.0, 103.5), Point::new(350.0, 350.0)),
                    vectorcraft_doc::Appearance::default_art(),
                ),
            )
            .unwrap();
        } else if scenario == 4 {
            let mut curve = craft_geom::SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false);
            curve.anchors[0].h_out = Point::new(120.0, 340.0);
            curve.anchors[1].h_in = Point::new(180.0, 340.0);
            target = d.alloc_id();
            d.insert(
                Some(d.layers[0].id),
                1,
                vectorcraft_doc::Node::path(target, craft_geom::PathData::single(curve), vectorcraft_doc::Appearance::default_art()),
            )
            .unwrap();
        }
        selected.set([target]);
        let (at, expected) = match scenario {
            0 => (Point::new(152.0, 101.5), Point::new(152.0, 100.0)),
            1 => (Point::new(152.0, 101.5), Point::new(150.0, 100.0)),
            2 => (Point::new(200.0, 104.25), Point::new(200.0, 100.0)),
            3 => (Point::new(150.0, 100.0), Point::new(150.0, 100.0)),
            _ => (Point::new(150.0, 331.5), Point::new(150.0, 330.0)),
        };
        let snapping = scenario == 1 || scenario == 3;
        let context = ToolContext {
            smart_guides: snapping,
            snap_to_point: snapping,
            snap_to_pixel: false,
            snap_to_grid: false,
            isolation: (scenario == 3).then_some(target),
            ..cx(&d, &selected, &paint)
        };
        let mut tool = AnchorTool::new("scissors");
        assert!(tool.pointer(&context, &PointerEvent::new(PointerKind::Move, at.x, at.y)).is_empty());
        let markers = review_8655_markers(&tool, &context);
        let labels = scissors_labels(&tool, &context);
        if scenario == 1 {
            assert_eq!(labels, [("intersect".to_string(), expected)], "CONTROL: existing intersection guides remain");
        } else {
            assert!(labels.is_empty(), "CONTROL: off/rejected snapping adds no guide: {labels:?}");
        }
        assert_eq!(tool.cursor(&context, at, Mods::default()), Cursor::Scissors);
        let actions = tool.pointer(&context, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let cut = scissors_cut_at(&d, target, &actions);
        assert!(cut.distance(expected) < 1e-5, "CONTROL: scenario{scenario} actual split {cut:?}, expected{expected:?}");
        if scenario == 2 {
            assert!(matches!(&actions[..], [Action::Exec(_, args)] if args["anchor"] == 1), "CONTROL: the actual stored anchor wins");
        }
        if scenario == 0 || scenario == 4 {
            assert!(cut.distance(at) > 1.0, "CONTROL: preview must show the path projection, not the raw point");
        }
        observed.push((scenario, markers, cut));
    }
    observed.extend(review_8655_endpoint_action_controls());
    // Every split/guide control above executes before the missing-feedback oracle on old code.
    for (scenario, markers, cut) in observed {
        assert_eq!(markers.len(), 1, "REGRESSION: scenario{scenario} needs exactly one hollow7px FEEDBACK anchor: {markers:?}");
        assert!(markers[0].distance(cut) < 1e-6, "REGRESSION: marker and actual fresh split disagree: {markers:?} versus{cut:?}");
    }
}

/// Two lines end at one point. Just inside one of them, the snap to the shared end stays, with
/// either line selected: the cursor, the marker and the press agree that the end cannot be cut,
/// and no short piece is cut off.
#[test]
fn scissors_cursor_marker_and_press_agree_at_a_shared_end_after_selection_changes() {
    let (mut d, _) = doc_with_rect();
    let above = d.alloc_id();
    let below = d.alloc_id();
    for (index, id, y) in [(1, above, 250.0), (2, below, 350.0)] {
        d.insert(
            Some(d.layers[0].id),
            index,
            vectorcraft_doc::Node::path(
                id,
                craft_geom::shapes::line(Point::new(150.0, y), Point::new(150.0, 300.0)),
                vectorcraft_doc::Appearance::default_art(),
            ),
        )
        .unwrap();
    }
    let mut below_selected = Selection::default();
    below_selected.set([below]);
    let mut above_selected = Selection::default();
    above_selected.set([above]);
    let paint = paint();
    let before = cx(&d, &below_selected, &paint);
    let after = cx(&d, &above_selected, &paint);
    let raw = Point::new(150.0, 300.8);
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&before, &PointerEvent::new(PointerKind::Move, raw.x, raw.y));
    assert!(tool.current_scissors_hover(&after).is_some(), "the hover stays current across the selection change");
    for (context, selected) in [(&before, below), (&after, above)] {
        assert_eq!(tool.cursor(context, raw, Mods::default()), Cursor::ScissorsNotAllowed, "{selected:?} selected");
        assert!(review_8655_markers(&tool, context).is_empty(), "{selected:?} selected");
    }
    let actions = tool.pointer(&after, &PointerEvent::new(PointerKind::Down, raw.x, raw.y));
    let [Action::Exec(command, args)] = &actions[..] else { panic!("the press still reports the end: {actions:?}") };
    assert_eq!(command, "path.split");
    assert!(args.get("anchor").is_some() && args.get("segment").is_none(), "the press targets the end, not a segment: {args}");
    assert_eq!(scissors_cut_at(&d, NodeId(args["id"].as_u64().unwrap()), &actions), Point::new(150.0, 300.0));
}

#[test]
fn review_8655_scissors_selection_change_cannot_reuse_the_wrong_marker() {
    let (mut d, rectangle) = doc_with_rect();
    let line = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        1,
        vectorcraft_doc::Node::path(
            line,
            craft_geom::shapes::line(Point::new(120.0, 102.0), Point::new(240.0, 102.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let mut rectangle_selected = Selection::default();
    rectangle_selected.set([rectangle]);
    let mut line_selected = Selection::default();
    line_selected.set([line]);
    let paint = paint();
    // Only the selection changes: these contexts have the same document and DrawSnap key inputs.
    let before = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &rectangle_selected, &paint) };
    let after = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &line_selected, &paint) };
    assert_eq!(before.revision, after.revision);
    assert!(std::ptr::eq(before.doc, after.doc));
    let at = Point::new(150.0, 101.6);
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&before, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    let old_markers = review_8655_markers(&tool, &before);
    let mut fresh = AnchorTool::new("scissors");
    let old_cut = scissors_cut_at(&d, rectangle, &fresh.pointer(&before, &PointerEvent::new(PointerKind::Down, at.x, at.y)));
    let new_cut = scissors_cut_at(&d, line, &fresh.pointer(&after, &PointerEvent::new(PointerKind::Down, at.x, at.y)));
    assert!(old_cut.distance(Point::new(150.0, 100.0)) < 1e-6, "CONTROL: selected rectangle beats nearer unselected line");
    assert!(new_cut.distance(Point::new(150.0, 102.0)) < 1e-6, "CONTROL: fresh selection changes the actual split owner");
    assert!(old_cut.distance(new_cut) > 1.0);
    let stale = review_8655_markers(&tool, &after);
    // test-lint: allow all-unguarded the selection switch may drop the marker, and no marker passes
    assert!(stale.iter().all(|p| p.distance(new_cut) < 1e-6), "no unchanged-key selection switch may show the old cut point: {stale:?}");
    tool.pointer(&after, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    let new_markers = review_8655_markers(&tool, &after);
    let actions = tool.pointer(&after, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert!(scissors_cut_at(&d, line, &actions).distance(new_cut) < 1e-6);
    assert_eq!(old_markers.len(), 1, "REGRESSION: valid first selection has feedback");
    assert!(old_markers[0].distance(old_cut) < 1e-6);
    assert_eq!(new_markers.len(), 1, "REGRESSION: a fresh hover uses the fresh selected owner");
    assert!(new_markers[0].distance(new_cut) < 1e-6);
}

#[test]
fn review_8655_scissors_feedback_clears_on_miss_alt_stale_and_leave() {
    let (d, _) = doc_with_rect();
    let selected = Selection::default();
    let paint = paint();
    let context = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &selected, &paint) };
    let at = Point::new(170.0, 201.0);
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&context, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    let valid = review_8655_markers(&tool, &context);
    // A context change must not keep a geometrically obsolete point visible before rehover.
    let stale = ToolContext { zoom: 2.0, smart_guides: false, snap_to_point: false, ..cx(&d, &selected, &paint) };
    assert!(tool.overlays(&stale).is_empty(), "CONTROL: stale zoom shows neither guides nor marker");
    tool.pointer(&context, &PointerEvent::new(PointerKind::Move, 20.0, 20.0));
    assert!(tool.pointer(&context, &PointerEvent::new(PointerKind::Down, 20.0, 20.0)).is_empty());
    assert!(tool.overlays(&context).is_empty(), "CONTROL: a true miss has no cut feedback");
    tool.pointer(&context, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    let alt = Mods { alt: true, ..Mods::default() };
    let event = PointerEvent::new(PointerKind::Down, at.x, at.y);
    let mut add = AnchorTool::new("addAnchor");
    assert_eq!(tool.pointer(&context, &event.with_mods(alt)), add.pointer(&context, &event), "CONTROL: Alt remains Add Anchor Point");
    assert!(tool.overlays(&context).is_empty(), "CONTROL: Alt has no Scissors marker");
    tool.pointer(&context, &PointerEvent::new(PointerKind::Move, at.x, at.y));
    tool.hover_ended(&context);
    assert!(tool.overlays(&context).is_empty(), "CONTROL: leaving clears the marker and guides");
    assert_eq!(valid.len(), 1, "REGRESSION: the initial valid cut needs visible feedback");
    assert!(valid[0].distance(Point::new(170.0, 200.0)) < 1e-6);
}

/// The solid nearest-point marks of a Scissors hover (the hollow cut mark is
/// [`review_8655_markers`]).
fn scissors_nearest_marks(tool: &AnchorTool, context: &ToolContext) -> Vec<Point> {
    tool.overlays(context)
        .into_iter()
        .filter_map(|overlay| match overlay {
            Overlay::Anchor { p, color, filled: true, size } if color == crate::draw2::FEEDBACK && size == 7.0 => Some(p),
            _ => None,
        })
        .collect()
}

/// [`doc_with_masked_square`] with the line from `from` to `to` as the art that the mask,
/// (400, 400)–(500, 500), clips: the document, the clipping path and the line.
fn masked_line(from: Point, to: Point) -> (vectorcraft_doc::Document, NodeId, NodeId) {
    let (mut d, _, clip, art) = doc_with_masked_square();
    let line = craft_geom::PathData::single(SubPath::polyline(&[from, to], false));
    *d.node_mut(art).unwrap() = vectorcraft_doc::Node::path(art, line, vectorcraft_doc::Appearance::default_art());
    (d, clip, art)
}

/// What a press of tool `id` at `p` does.
fn press(id: &str, c: &ToolContext, p: Point) -> Vec<Action> {
    AnchorTool::new(id).pointer(c, &PointerEvent::new(PointerKind::Down, p.x, p.y))
}

/// The Add, Delete and Anchor Point tools and Scissors take neither a corner nor an edge of the art
/// that a clipping mask hides, also while the clip group is selected; the Anchor Point tool's cursor
/// offers no edge there. The clipping path's own corner is taken.
#[test]
fn a_press_on_art_a_mask_hides_edits_nothing() {
    let (d, g, clip, _) = doc_with_masked_square();
    let p = paint();
    let mut group = Selection::default();
    group.add(g);
    for s in [Selection::default(), group] {
        let c = cx(&d, &s, &p);
        let unsnapped = ToolContext { smart_guides: false, snap_to_point: false, ..c };
        for at in [Point::new(350.0, 350.0), Point::new(350.0, 450.0)] {
            for id in ["addAnchor", "deleteAnchor", "scissors"] {
                assert_eq!(press(id, &c, at), vec![], "{id} at {at:?} with {:?} selected", s.objects);
            }
            assert_eq!(press("scissors", &unsnapped, at), vec![], "at {at:?}");
            assert!(matches!(AnchorTool::press_target(&c, at), State::Idle), "at {at:?} with {:?} selected", s.objects);
            assert_eq!(press_cursor(&c, at), Cursor::AnchorPoint, "at {at:?}");
            assert_eq!(super::super::hit_segment(&c, at, c.pick_tol()), None, "at {at:?}");
        }
        assert_eq!(press("deleteAnchor", &c, Point::new(400.0, 400.0)), vec![remove_anchor((clip, 0, 0))]);
    }
}

/// The art a mask hides is edited where it shows whole: in isolation mode, in Outline view and once
/// it is itself selected.
#[test]
fn hidden_art_is_edited_where_it_shows_whole() {
    let (d, g, _, art) = doc_with_masked_square();
    let (none, p) = (Selection::default(), paint());
    let mut picked = Selection::default();
    picked.add(art);
    let base = cx(&d, &none, &p);
    let isolated = ToolContext { isolation: Some(g), ..base };
    let outline = ToolContext { outline: true, ..base };
    let selected = ToolContext { selection: &picked, ..base };
    for (c, name) in [(isolated, "isolated"), (outline, "outline"), (selected, "selected")] {
        let (corner, edge) = (Point::new(350.0, 350.0), Point::new(350.0, 450.0));
        assert_eq!(press("deleteAnchor", &c, corner), vec![remove_anchor((art, 0, 0))], "{name}");
        assert_eq!(hit_owner_segment(&c, edge, c.pick_tol()).map(|(id, ..)| id), Some(art), "{name}");
        assert!(matches!(AnchorTool::press_target(&c, corner), State::Convert { id, .. } if id == art), "{name}");
        assert!(matches!(AnchorTool::press_target(&c, edge), State::Reshape { id, .. } if id == art), "{name}");
        assert_eq!(scissors_cut_at(&d, art, &press("scissors", &c, corner)), corner, "{name}");
    }
}

/// A press just outside a mask, within reach of a segment that runs out of it, adds an anchor or cuts
/// where the segment meets the mask's edge.
#[test]
fn a_press_beside_a_mask_takes_the_shown_part_of_a_segment() {
    let (d, _, art) = masked_line(Point::new(420.0, 450.0), Point::new(560.0, 450.0));
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let (at, edge) = (Point::new(502.0, 450.0), Point::new(500.0, 450.0));
    let (id, si, seg, t) = hit_owner_segment(&c, at, c.pick_tol()).unwrap();
    assert_eq!((id, si, seg), (art, 0, 0));
    let added = drawn::subpath(&d, art, 0).unwrap().segment(0).eval(t);
    assert!(added.distance(edge) < 1e-3, "{added:?}");
    let cut = scissors_cut_at(&d, art, &press("scissors", &c, at));
    assert!(cut.distance(edge) < 1e-3, "{cut:?}");
    // On the hidden part of the segment, with the shown part out of reach.
    let beyond = Point::new(504.0, 450.0);
    assert_eq!(press("addAnchor", &c, beyond), vec![]);
    assert!(press("scissors", &c, beyond).is_empty());
}

/// A segment that shows is taken past a nearer one of the same path that the mask hides.
#[test]
fn a_press_takes_a_shown_segment_past_a_nearer_hidden_one() {
    let (mut d, _, art) = masked_line(Point::ZERO, Point::ZERO);
    // The first segment runs out of the mask at (500, 451); the last one lies outside it at x = 502.
    let points = [(450.0, 451.0), (560.0, 451.0), (560.0, 430.0), (502.0, 430.0), (502.0, 470.0)].map(|(x, y)| Point::new(x, y));
    *d.node_mut(art).unwrap().path_data_mut().unwrap() = craft_geom::PathData::single(SubPath::polyline(&points, false));
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let at = Point::new(502.0, 450.0);
    assert_eq!(hit_owner_segment(&c, at, c.pick_tol()).map(|(id, si, seg, _)| (id, si, seg)), Some((art, 0, 0)));
    let cut = scissors_cut_at(&d, art, &press("scissors", &c, at));
    assert!(cut.distance(Point::new(500.0, 451.0)) < 1e-3, "{cut:?}");
}

/// An open end that a mask hides does not keep Scissors from the part of its path that shows, neither
/// under the pointer nor where the press snapped to another path's end at the same place.
#[test]
fn a_hidden_open_end_does_not_refuse_a_scissors_cut() {
    let (hidden_end, edge) = (Point::new(502.0, 450.0), Point::new(500.0, 450.0));
    let (mut d, _, art) = masked_line(Point::new(420.0, 450.0), hidden_end);
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let cut = scissors_cut_at(&d, art, &press("scissors", &c, hidden_end));
    assert!(cut.distance(edge) < 1e-3, "{cut:?}");

    let (layer, other) = (d.layers[0].id, d.alloc_id());
    let line = craft_geom::shapes::line(hidden_end, Point::new(502.0, 480.0));
    d.insert(Some(layer), 2, vectorcraft_doc::Node::path(other, line, vectorcraft_doc::Appearance::default_art())).unwrap();
    let c = ToolContext { smart_guides: false, snap_to_point: true, ..cx(&d, &s, &p) };
    let (at, cut, fallback) = AnchorTool::scissors_target(&c, Point::new(501.5, 450.0), hidden_end);
    assert!(fallback, "the snap to the other path's end gives way");
    assert_eq!(cut.map(|cut| cut.subpath()), Some((art, 0)));
    assert!(at.distance(edge) < 1e-3, "{at:?}");
}

/// The nearest-point highlight stays on the part of a segment that shows, and looks again when
/// Outline view shows the rest of it. The clipping path is locked, so its edge is no nearer cut.
#[test]
fn scissors_highlight_skips_what_a_mask_hides() {
    let (mut d, clip, _) = masked_line(Point::new(420.0, 450.0), Point::new(560.0, 450.0));
    d.node_mut(clip).unwrap().locked = true;
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { highlight_nearest_scissors_cut: true, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut tool = AnchorTool::new("scissors");
    let mut mark = |c: &ToolContext| {
        tool.pointer(c, &PointerEvent::new(PointerKind::Move, 540.0, 470.0));
        let marks = scissors_nearest_marks(&tool, c);
        let [mark] = marks[..] else { panic!("one mark: {marks:?}") };
        mark
    };
    let shown = mark(&c);
    assert!(shown.distance(Point::new(500.0, 450.0)) < 1e-3, "{shown:?}");
    let whole = mark(&ToolContext { outline: true, ..c });
    assert!(whole.distance(Point::new(540.0, 450.0)) < 1e-3, "{whole:?}");
}

/// The highlight goes to the mask's edge where the open end beside it takes every nearer click: 4.8 pt
/// of the line show, and the end takes the clicks within 4.5 pt.
#[test]
fn scissors_highlight_reaches_the_mask_edge_beside_an_open_end() {
    let (mut d, clip, _) = masked_line(Point::new(495.2, 450.0), Point::new(560.0, 450.0));
    d.node_mut(clip).unwrap().locked = true;
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { highlight_nearest_scissors_cut: true, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 480.0, 470.0));
    let marks = scissors_nearest_marks(&tool, &c);
    let [mark] = marks[..] else { panic!("one mark: {marks:?}") };
    assert!(mark.distance(Point::new(500.0, 450.0)) < 1e-3, "{mark:?}");
}

/// Where a mask hides a short stretch beside an open end, the end still takes the clicks on the start
/// of the next part that shows. The highlight goes just past the end's reach, whichever way the line
/// runs, and no farther along that part.
#[test]
fn scissors_highlight_past_a_hidden_stretch_starts_at_the_open_ends_reach() {
    use craft_geom::{PathData, Rect, shapes};
    let (end, other) = (Point::new(450.0, 450.0), Point::new(560.0, 450.0));
    for (from, to) in [(end, other), (other, end)] {
        let (mut d, clip, _) = masked_line(from, to);
        // The mask hides the line from 2 pt to 3 pt past its end.
        let mut mask: PathData = shapes::rectangle(Rect::new(400.0, 400.0, 452.0, 500.0));
        mask.subpaths.extend(shapes::rectangle(Rect::new(453.0, 400.0, 500.0, 500.0)).subpaths);
        let node = d.node_mut(clip).unwrap();
        *node.path_data_mut().unwrap() = mask;
        node.locked = true;
        let (s, p) = (Selection::default(), paint());
        let c = ToolContext { highlight_nearest_scissors_cut: true, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
        let mut tool = AnchorTool::new("scissors");
        tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 440.0, 470.0));
        let marks = scissors_nearest_marks(&tool, &c);
        let [mark] = marks[..] else { panic!("one mark: {marks:?}") };
        let past = mark.distance(end) - c.point_tol();
        assert!(past > 0.0 && past < c.tol(1.0), "{past} past the reach of the end, from {from:?}");
    }
}

/// The highlight is searched again when stroke trimming changes what a mask made from a stroke shows,
/// with the pointer, the view and the document as they were.
#[test]
fn scissors_highlight_follows_a_mask_that_trimming_changes() {
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let (d, a, b) = doc_with_stroke_lobe_clip();
    let (s, p) = (Selection::default(), paint());
    let c = ToolContext { highlight_nearest_scissors_cut: true, smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let on_edge = a.midpoint(b);
    let along = (b - a).normalize();
    let raw = on_edge + craft_geom::Vec2::new(along.y, -along.x) * 5.0;
    let mut tool = AnchorTool::new("scissors");
    let mut marks_edge = |trim: bool| {
        with_trim_inner_lobes(trim, || {
            tool.pointer(&c, &PointerEvent::new(PointerKind::Move, raw.x, raw.y));
            scissors_nearest_marks(&tool, &c).iter().any(|mark| mark.distance(on_edge) < 1e-3)
        })
    };
    assert!(marks_edge(false), "the edge shows");
    assert!(!marks_edge(true), "trimming hides the edge");
}

/// A direction handle's end keeps its press over an anchor that the mask of a selected clip group
/// hides, and leaves it to the clipping path's own corner.
#[test]
fn a_handle_end_beside_a_hidden_anchor_keeps_its_press() {
    use vectorcraft_doc::{Appearance, Node};
    let (mut d, g, clip, _) = doc_with_masked_square();
    let (layer, id) = (d.layers[0].id, d.alloc_id());
    let p = paint();
    for (corner, takes) in [(350.0, true), (400.0, false)] {
        let mut path = SubPath::polyline(&[Point::new(300.0, 300.0), Point::new(320.0, 300.0)], false);
        path.anchors[0].h_out = Point::new(corner + 2.0, corner);
        let _ = d.remove(id);
        d.insert(Some(layer), 2, Node::path(id, craft_geom::PathData::single(path), Appearance::default_art())).unwrap();
        let mut s = Selection::default();
        s.set([id, g]);
        let c = cx(&d, &s, &p);
        let target = AnchorTool::press_target(&c, Point::new(corner + 1.0, corner));
        if takes {
            assert!(matches!(target, State::Handle { id: taken, ai: 0, out: true, .. } if taken == id));
        } else {
            assert!(matches!(target, State::Convert { id: taken, ai: 0, .. } if taken == clip));
        }
    }
}

/// With Highlight Nearest Scissors Cut Point on, hovering off a path highlights the nearest
/// point that could be cut (solid), while a point the click would cut keeps its hollow mark.
/// At an open path's end, where the click is refused, nothing is marked, and with Alt held
/// nothing is marked either.
#[test]
fn scissors_pref_on_highlights_the_nearest_point() {
    let (d, _) = doc_with_rect();
    let selected = Selection::default();
    let paint = paint();
    let on = ToolContext { highlight_nearest_scissors_cut: true, smart_guides: false, snap_to_point: false, ..cx(&d, &selected, &paint) };
    let mut tool = AnchorTool::new("scissors");
    // On the path, the cut point keeps its hollow mark; there is no nearest mark.
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 150.0, 100.6));
    assert_eq!(review_8655_markers(&tool, &on).len(), 1);
    assert!(scissors_nearest_marks(&tool, &on).is_empty());
    // Off the path the nearest point is highlighted, and a press there cuts nothing.
    for (at, nearest) in [(Point::new(150.0, 92.0), Point::new(150.0, 100.0)), (Point::new(20.0, 20.0), Point::new(100.0, 100.0))] {
        tool.pointer(&on, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        let marks = scissors_nearest_marks(&tool, &on);
        assert_eq!(marks.len(), 1, "the nearest cut point is highlighted from {at:?}");
        assert!(marks[0].distance(nearest) < 1e-6, "from {at:?}: {marks:?}");
        assert!(review_8655_markers(&tool, &on).is_empty(), "no cut is under the pointer at {at:?}");
        assert!(tool.pointer(&on, &PointerEvent::new(PointerKind::Down, at.x, at.y)).is_empty(), "a press at {at:?} cuts nothing");
        tool.pointer(&on, &PointerEvent::new(PointerKind::Up, at.x, at.y));
    }
    // Just beyond an open line's end, the highlighted point is past the end's hit region.
    let (open_doc, _rect, open_selected) = scissors_crossing();
    let open_cx =
        ToolContext { highlight_nearest_scissors_cut: true, smart_guides: false, snap_to_point: false, ..cx(&open_doc, &open_selected, &paint) };
    let line_start = Point::new(145.0, 90.0);
    tool.pointer(&open_cx, &PointerEvent::new(PointerKind::Move, 140.5, 81.0));
    let marks = scissors_nearest_marks(&tool, &open_cx);
    assert_eq!(marks.len(), 1);
    // Not the end itself, and past its hit region, so a click there cuts on the line.
    assert!(marks[0].distance(line_start) > open_cx.point_tol() && marks[0].distance(line_start) < 6.0, "{marks:?}");
    // At the open end itself the click is refused, so nothing is marked.
    tool.pointer(&open_cx, &PointerEvent::new(PointerKind::Move, line_start.x, line_start.y));
    assert!(review_8655_markers(&tool, &open_cx).is_empty());
    assert!(scissors_nearest_marks(&tool, &open_cx).is_empty(), "a refused point within reach marks nothing");
    // Alt (Add Anchor Point) marks nothing.
    let alt = PointerEvent::new(PointerKind::Move, 150.0, 92.0).with_mods(Mods { alt: true, ..Mods::default() });
    tool.pointer(&on, &alt);
    assert!(scissors_nearest_marks(&tool, &on).is_empty());
    assert!(review_8655_markers(&tool, &on).is_empty());
}

/// Beyond an open line's end, the highlighted point is past the end anchor's hit region, so
/// a click on the highlighted point itself cuts there instead of being refused at the end.
#[test]
fn scissors_pref_on_nearest_point_is_past_an_open_ends_hit_region() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        0,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::line(Point::new(100.0, 300.0), Point::new(200.0, 300.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let selected = Selection::default();
    let paint = paint();
    let on = ToolContext { highlight_nearest_scissors_cut: true, smart_guides: false, snap_to_point: false, ..cx(&d, &selected, &paint) };
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 80.0, 300.0));
    let marks = scissors_nearest_marks(&tool, &on);
    assert_eq!(marks.len(), 1, "{marks:?}");
    let mark = marks[0];
    assert!(mark.distance(Point::new(100.0, 300.0)) > on.point_tol(), "the mark is past the end's hit region: {mark:?}");
    assert!(mark.y == 300.0 && mark.x > 100.0 && mark.x < 200.0, "the mark is on the line: {mark:?}");
    // Moving onto the highlighted point and clicking cuts exactly there.
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, mark.x, mark.y));
    let actions = tool.pointer(&on, &PointerEvent::new(PointerKind::Down, mark.x, mark.y));
    assert!(scissors_cut_at(&d, id, &actions).distance(mark) < 1e-6, "a click on the mark cuts there");
}

/// With grid snapping, a snapped point with no cut does not suppress the nearest mark when
/// the raw pointer has a valid (not refused) hit.
#[test]
fn scissors_pref_on_grid_snap_keeps_a_valid_raw_hit() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        0,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::line(Point::new(100.0, 106.0), Point::new(200.0, 106.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 10.0, subdivisions: 1 };
    let selected = Selection::default();
    let paint = paint();
    let on = ToolContext {
        highlight_nearest_scissors_cut: true,
        smart_guides: false,
        snap_to_point: false,
        snap_to_grid: true,
        force_snap_to_grid: false,
        ..cx(&d, &selected, &paint)
    };
    let mut tool = AnchorTool::new("scissors");
    // The grid snaps the pointer to (150, 110), which has no cut; the raw point does.
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 150.0, 108.5));
    let marks = scissors_nearest_marks(&tool, &on);
    assert_eq!(marks.len(), 1, "{marks:?}");
    let mark = marks[0];
    assert!(mark.distance(Point::new(150.0, 106.0)) < 1e-6, "{marks:?}");
    assert!(review_8655_markers(&tool, &on).is_empty());
    // Clicking the mark itself cuts there: outside the grid tolerance, it is not snapped away.
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, mark.x, mark.y));
    let actions = tool.pointer(&on, &PointerEvent::new(PointerKind::Down, mark.x, mark.y));
    assert!(scissors_cut_at(&d, id, &actions).distance(mark) < 1e-6, "a click on the mark cuts there");
}

/// With pixel and grid snapping both on, pixel snapping takes the click's precedence: a
/// whole-pixel cut between grid lines is highlighted even though the grid would move it.
#[test]
fn scissors_pref_on_pixel_snap_takes_precedence_over_grid() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        0,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::line(Point::new(100.0, 109.0), Point::new(200.0, 109.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 10.0, subdivisions: 1 };
    let selected = Selection::default();
    let paint = paint();
    let on = ToolContext {
        highlight_nearest_scissors_cut: true,
        smart_guides: false,
        snap_to_point: false,
        snap_to_pixel: true,
        snap_to_grid: true,
        force_snap_to_grid: false,
        ..cx(&d, &selected, &paint)
    };
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 150.0, 101.0));
    let marks = scissors_nearest_marks(&tool, &on);
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert!(marks[0].distance(Point::new(150.0, 109.0)) < 1e-6, "{marks:?}");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, marks[0].x, marks[0].y));
    let actions = tool.pointer(&on, &PointerEvent::new(PointerKind::Down, marks[0].x, marks[0].y));
    assert!(scissors_cut_at(&d, id, &actions).distance(marks[0]) < 1e-6, "a click on the mark cuts there");
}

/// With only pixel snapping on, the highlighted point is the whole-pixel cut near the
/// projection, not the segment midpoint, when the rounded projection leaves the segment.
#[test]
fn scissors_pref_on_pixel_snap_finds_a_pixel_cut_near_the_projection() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        0,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::line(Point::new(100.0, 100.0), Point::new(200.0, 150.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let selected = Selection::default();
    let paint = paint();
    let on = ToolContext {
        highlight_nearest_scissors_cut: true,
        smart_guides: false,
        snap_to_point: false,
        snap_to_pixel: true,
        snap_to_grid: false,
        ..cx(&d, &selected, &paint)
    };
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 141.0, 110.0));
    let marks = scissors_nearest_marks(&tool, &on);
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert!(marks[0].distance(Point::new(136.0, 118.0)) < 1e-6, "{marks:?}");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, marks[0].x, marks[0].y));
    let actions = tool.pointer(&on, &PointerEvent::new(PointerKind::Down, marks[0].x, marks[0].y));
    assert!(scissors_cut_at(&d, id, &actions).distance(marks[0]) < 1e-6, "a click on the mark cuts there");
}

/// On a short cubic whose controls bunch at one end, the highlighted point is the
/// arclength middle (the click-eligible interval's middle), not the parameter middle.
#[test]
fn scissors_pref_on_nearest_point_on_a_nonuniform_short_cubic() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    let sp = craft_geom::SubPath::new(
        vec![
            craft_geom::Anchor::with_handles(Point::new(100.0, 300.0), Point::new(100.0, 300.0), Point::new(100.0, 300.0)),
            craft_geom::Anchor::with_handles(Point::new(109.2, 300.0), Point::new(100.0, 300.0), Point::new(109.2, 300.0)),
        ],
        false,
    );
    d.insert(Some(d.layers[0].id), 0, vectorcraft_doc::Node::path(id, craft_geom::PathData::single(sp), vectorcraft_doc::Appearance::default_art()))
        .unwrap();
    let selected = Selection::default();
    let paint = paint();
    let on = ToolContext { highlight_nearest_scissors_cut: true, smart_guides: false, snap_to_point: false, ..cx(&d, &selected, &paint) };
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 80.0, 300.0));
    let marks = scissors_nearest_marks(&tool, &on);
    assert_eq!(marks.len(), 1, "{marks:?}");
    let mark = marks[0];
    assert!(mark.y == 300.0 && mark.x > 104.0 && mark.x < 105.2, "the mark is near the spatial middle: {mark:?}");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, mark.x, mark.y));
    let actions = tool.pointer(&on, &PointerEvent::new(PointerKind::Down, mark.x, mark.y));
    assert!(scissors_cut_at(&d, id, &actions).distance(mark) < 1e-6, "a click on the mark cuts there");
}

/// Under a forced grid, the highlighted point is one snapping leaves in place on the
/// segment, so a click on it cuts there.
#[test]
fn scissors_pref_on_nearest_point_under_a_forced_grid() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        0,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::line(Point::new(100.0, 300.0), Point::new(190.0, 300.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 10.0, subdivisions: 1 };
    let selected = Selection::default();
    let paint = paint();
    let on = ToolContext {
        highlight_nearest_scissors_cut: true,
        smart_guides: false,
        snap_to_point: false,
        snap_to_grid: true,
        ..cx(&d, &selected, &paint)
    };
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 80.0, 300.0));
    let marks = scissors_nearest_marks(&tool, &on);
    assert_eq!(marks.len(), 1, "{marks:?}");
    let mark = marks[0];
    assert!(
        mark.y == 300.0 && mark.x > 100.0 && mark.x < 190.0 && (mark.x / 10.0).fract().abs() < 1e-9,
        "the mark is a grid point on the segment: {mark:?}"
    );
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, mark.x, mark.y));
    let actions = tool.pointer(&on, &PointerEvent::new(PointerKind::Down, mark.x, mark.y));
    assert!(scissors_cut_at(&d, id, &actions).distance(mark) < 1e-6, "a click on the mark cuts there");
}

/// Under a forced grid, a diagonal's highlighted point is a grid point it crosses in its
/// interior, so a click on it cuts there.
#[test]
fn scissors_pref_on_nearest_point_on_a_diagonal_under_a_forced_grid() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        0,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::line(Point::new(100.0, 100.0), Point::new(190.0, 160.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 10.0, subdivisions: 1 };
    let selected = Selection::default();
    let paint = paint();
    let on = ToolContext {
        highlight_nearest_scissors_cut: true,
        smart_guides: false,
        snap_to_point: false,
        snap_to_grid: true,
        ..cx(&d, &selected, &paint)
    };
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 80.0, 100.0));
    let marks = scissors_nearest_marks(&tool, &on);
    assert_eq!(marks.len(), 1, "{marks:?}");
    let mark = marks[0];
    // A grid point, on the diagonal: (130, 120) or (160, 140).
    assert!((mark.x / 10.0).fract().abs() < 1e-9 && (mark.y / 10.0).fract().abs() < 1e-9, "the mark is a grid point: {mark:?}");
    assert!(((mark.x - 100.0) * 60.0 - (mark.y - 100.0) * 90.0).abs() < 1e-6, "the mark is on the diagonal: {mark:?}");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, mark.x, mark.y));
    let actions = tool.pointer(&on, &PointerEvent::new(PointerKind::Down, mark.x, mark.y));
    assert!(scissors_cut_at(&d, id, &actions).distance(mark) < 1e-6, "a click on the mark cuts there");
}

/// With many segments and the nearest path visited last, the hover search validates only a
/// few candidates — nearest first, stopping early — with and without Snap to Grid, and a
/// redraw of the same hover validates none. (Calls are counted, not timed.)
#[test]
fn scissors_pref_on_nearest_search_counts_validations() {
    let mut d = vectorcraft_doc::Document::new(800.0, 600.0);
    // The near line is inserted first (visited last); the many-segment path sits on top.
    let near = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        0,
        vectorcraft_doc::Node::path(
            near,
            craft_geom::shapes::line(Point::new(400.0, 400.0), Point::new(500.0, 400.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let far = d.alloc_id();
    let anchors: Vec<craft_geom::Anchor> =
        (0..=300).map(|i| craft_geom::Anchor::corner(Point::new(10.0 + i as f64 * 1.4, 40.0 + (i % 2) as f64 * 30.0))).collect();
    d.insert(
        Some(d.layers[0].id),
        1,
        vectorcraft_doc::Node::path(
            far,
            craft_geom::PathData::single(craft_geom::SubPath::new(anchors, false)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 10.0, subdivisions: 1 };
    let selected = Selection::default();
    let paint = paint();
    for grid in [false, true] {
        let on = ToolContext {
            highlight_nearest_scissors_cut: true,
            smart_guides: false,
            snap_to_point: false,
            snap_to_grid: grid,
            ..cx(&d, &selected, &paint)
        };
        let mut tool = AnchorTool::new("scissors");
        tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 450.0, 390.0));
        super::CLICK_CUTS_AT_CALLS.with(|calls| calls.set(0));
        let marks = scissors_nearest_marks(&tool, &on);
        assert_eq!(marks.len(), 1, "grid={grid}: {marks:?}");
        assert!(marks[0].distance(Point::new(450.0, 400.0)) < 1e-6, "grid={grid}: {marks:?}");
        let calls = super::CLICK_CUTS_AT_CALLS.with(|calls| calls.get());
        assert!(calls <= 4, "grid={grid}: the search validated {calls} candidates");
        // A redraw of the same hover reuses the kept result.
        super::CLICK_CUTS_AT_CALLS.with(|calls| calls.set(0));
        assert_eq!(scissors_nearest_marks(&tool, &on), marks);
        assert_eq!(super::CLICK_CUTS_AT_CALLS.with(|calls| calls.get()), 0, "grid={grid}: a redraw searches again");
    }
}

/// With Smart Guides and Snap to Pixel on, the search for the nearest cut gathers no guides for its
/// candidates: only the hover itself gathers the art, once.
#[test]
fn scissors_nearest_search_on_whole_pixels_gathers_no_guides() {
    let _held = hold_outside_inputs();
    let (d, _) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let on = ToolContext { highlight_nearest_scissors_cut: true, snap_to_pixel: true, ..cx(&d, &s, &p) };
    super::CLICK_CUTS_AT_CALLS.with(|calls| calls.set(0));
    crate::guides::DRAWING_GATHERS.with(|gathers| gathers.set(0));
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 250.0, 150.0));
    let marks = scissors_nearest_marks(&tool, &on);
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert!(marks[0].distance(Point::new(200.0, 150.0)) < 1e-6, "{marks:?}");
    assert!(super::CLICK_CUTS_AT_CALLS.with(|calls| calls.get()) > 0, "the search validated a candidate");
    assert_eq!(crate::guides::DRAWING_GATHERS.with(|gathers| gathers.get()), 1);
}

/// On a segment shorter than twice an end's hit region, the highlighted point is the
/// click-eligible middle, not an offset that lands inside the other end's region.
#[test]
fn scissors_pref_on_nearest_point_on_a_short_segment() {
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let id = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        0,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::line(Point::new(100.0, 300.0), Point::new(109.2, 300.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let selected = Selection::default();
    let paint = paint();
    let on = ToolContext { highlight_nearest_scissors_cut: true, smart_guides: false, snap_to_point: false, ..cx(&d, &selected, &paint) };
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, 80.0, 300.0));
    let marks = scissors_nearest_marks(&tool, &on);
    assert_eq!(marks.len(), 1, "{marks:?}");
    let mark = marks[0];
    assert!(mark.y == 300.0 && mark.x > 100.0 && mark.x < 109.2, "the mark is on the segment: {mark:?}");
    tool.pointer(&on, &PointerEvent::new(PointerKind::Move, mark.x, mark.y));
    let actions = tool.pointer(&on, &PointerEvent::new(PointerKind::Down, mark.x, mark.y));
    assert!(scissors_cut_at(&d, id, &actions).distance(mark) < 1e-6, "a click on the mark cuts there");
}

/// The successful point is owned by path.split's consumer, including endpoint rejection and
/// its canonical anchor threshold. Keep the emitted Down action itself unchanged.
fn review_8655_endpoint_action_controls() -> Vec<(usize, Vec<Point>, Point)> {
    let paint = paint();
    let (open_doc, rectangle, selected) = scissors_crossing();
    let open_cx = ToolContext { smart_guides: false, snap_to_point: false, ..cx(&open_doc, &selected, &paint) };
    let mut tool = AnchorTool::new("scissors");
    for (anchor, endpoint) in [(0, Point::new(145.0, 90.0)), (1, Point::new(165.0, 130.0))] {
        tool.pointer(&open_cx, &PointerEvent::new(PointerKind::Move, endpoint.x, endpoint.y));
        let endpoint_markers = review_8655_markers(&tool, &open_cx);
        let actions = tool.pointer(&open_cx, &PointerEvent::new(PointerKind::Down, endpoint.x, endpoint.y));
        let [Action::Exec(command, args)] = &actions[..] else { panic!("CONTROL: preserve the original endpoint Down action: {actions:?}") };
        assert_eq!(command, "path.split");
        assert_eq!(args["anchor"], anchor);
        let owner = NodeId(args["id"].as_u64().unwrap());
        assert_ne!(owner, rectangle);
        assert!(!open_doc.node(owner).unwrap().path_data().unwrap().subpaths[0].closed);
        assert_eq!(scissors_cut_at(&open_doc, owner, &actions), endpoint);
        assert!(endpoint_markers.is_empty(), "an open path's end point has no successful-cut marker");
        tool.pointer(&open_cx, &PointerEvent::new(PointerKind::Up, endpoint.x, endpoint.y));
    }
    let interior = Point::new(155.0, 110.0);
    tool.pointer(&open_cx, &PointerEvent::new(PointerKind::Move, interior.x, interior.y));
    let interior_markers = review_8655_markers(&tool, &open_cx);
    let actions = tool.pointer(&open_cx, &PointerEvent::new(PointerKind::Down, interior.x, interior.y));
    let [Action::Exec(_, args)] = &actions[..] else { panic!("CONTROL: interior open path emits split: {actions:?}") };
    assert!(args.get("segment").is_some());
    let owner = NodeId(args["id"].as_u64().unwrap());
    assert!(scissors_cut_at(&open_doc, owner, &actions).distance(interior) < 1e-6);

    let (mut d, other_rectangle) = doc_with_rect();
    // Keep the unrelated fixture rectangle away: its exact(100,100) anchor must not steal
    // the grid contact from the selected near-endpoint cubic.
    d.node_mut(other_rectangle).unwrap().transform(craft_geom::Affine::translate((0.0, 250.0)), true);
    d.grid = vectorcraft_doc::GridPrefs { spacing: 10.0, subdivisions: 1 };
    let start = Point::new(99.99995, 100.0);
    // Explicit collinear cubic handles make t linear; a handle-free rectangle's cubic t
    // would be about0.000408 here and would not exercise the consumer's1e-6 threshold.
    let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
        craft_geom::PathEl::MoveTo(start),
        craft_geom::PathEl::CurveTo(Point::new(133.33328333333333, 100.0), Point::new(166.66661666666666, 100.0), Point::new(199.99995, 100.0)),
        craft_geom::PathEl::LineTo(Point::new(199.99995, 200.0)),
        craft_geom::PathEl::LineTo(Point::new(99.99995, 200.0)),
        craft_geom::PathEl::ClosePath,
    ]));
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 1, vectorcraft_doc::Node::path(id, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let mut selected = Selection::default();
    selected.set([id]);
    let context = ToolContext { snap_to_grid: true, smart_guides: false, snap_to_point: false, ..cx(&d, &selected, &paint) };
    let raw = Point::new(100.1, 100.2);
    let mut tool = AnchorTool::new("scissors");
    tool.pointer(&context, &PointerEvent::new(PointerKind::Move, raw.x, raw.y));
    let markers = review_8655_markers(&tool, &context);
    let actions = tool.pointer(&context, &PointerEvent::new(PointerKind::Down, raw.x, raw.y));
    let [Action::Exec(command, args)] = &actions[..] else { panic!("CONTROL: near-end grid contact emits split: {actions:?}") };
    assert_eq!(command, "path.split");
    assert_eq!(args["id"], id.0);
    assert_eq!(args["segment"], 0);
    let t = args["t"].as_f64().unwrap();
    assert!(t > 0.0 && t <= 1e-6, "CONTROL: actual emitted t reaches the consumer's anchor canonicalization: {t}");
    let projected = scissors_cut_at(&d, id, &actions);
    assert!(projected.distance(Point::new(100.0, 100.0)) < 1e-6);
    assert!(projected.distance(start) > 1e-5, "CONTROL: raw curve evaluation differs from the committed canonical anchor");
    assert!(scissors_labels(&tool, &context).is_empty(), "grid contact adds no Smart Guide label");
    vec![(5, interior_markers, interior), (6, markers, start)]
}

/// The Anchor Point tool does not edit area type frames, so a selected area type frame's corner
/// over a selected curve's handle end leaves the press to the handle.
#[test]
fn an_area_frame_corner_over_a_handle_end_leaves_it_to_anchor_point() {
    use vectorcraft_doc::{NodeKind, TextKind, TextObject};
    let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut a0 = Anchor::corner(Point::new(100.0, 150.0));
    a0.h_out = Point::new(150.0, 150.0);
    let curve = craft_geom::PathData::single(craft_geom::SubPath::new(vec![a0, Anchor::corner(Point::new(200.0, 200.0))], false));
    d.insert(Some(l), 0, vectorcraft_doc::Node::path(id, curve, vectorcraft_doc::Appearance::default_art())).unwrap();
    let text = d.alloc_id();
    let mut area = TextObject::point(Point::new(0.0, 0.0), "Area", Default::default());
    area.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(151.0, 150.0, 250.0, 250.0)) };
    d.insert(Some(l), 1, vectorcraft_doc::Node::new(text, NodeKind::Text(Box::new(area)))).unwrap();
    let mut s = Selection::default();
    s.set([id, text]);
    s.anchors.insert(id, [(0, 0)].into());
    let p = paint();
    let c = cx(&d, &s, &p);
    let press = Point::new(150.6, 150.0);
    assert!(
        matches!(AnchorTool::press_target(&c, press), State::Handle { id: h, si: 0, ai: 0, out: true, .. } if h == id),
        "the Anchor Point tool takes the handle end"
    );
}

/// The hover object of the Scissors is the path that a click cuts, and none where the click cuts nothing.
#[test]
fn scissors_name_the_path_they_cut() {
    let (mut d, rect) = doc_with_rect();
    let line = d.alloc_id();
    let path = craft_geom::shapes::line(Point::new(300.0, 300.0), Point::new(400.0, 300.0));
    d.insert(Some(d.layers[0].id), 1, vectorcraft_doc::Node::path(line, path, vectorcraft_doc::Appearance::default_art())).unwrap();
    let (s, p) = (Selection::default(), paint());
    let c = cx(&d, &s, &p);
    let (none, alt) = (Mods::default(), Mods { alt: true, ..Mods::default() });
    for (at, want) in [
        (Point::new(130.0, 101.0), Some(rect)),
        (Point::new(330.0, 301.0), Some(line)),
        // An open end cannot be cut.
        (Point::new(300.0, 300.0), None),
        (Point::new(500.0, 520.0), None),
    ] {
        let mut t = AnchorTool::new("scissors");
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        assert_eq!(t.hover_object(&c, at, none).map(|h| h.id), want, "{at:?}");
        assert_eq!(t.hover_object(&c, at, alt), None, "Alt adds an anchor: {at:?}");
        t.hover_ended(&c);
        assert_eq!(t.hover_object(&c, at, none), None, "the pointer left the canvas: {at:?}");
    }
}

/// A path that the click no longer reaches is not named: a lower selection tolerance leaves out the segment,
/// and a smaller anchor size the anchor.
#[test]
fn scissors_name_no_path_after_their_reach_changed() {
    let (d, rect) = doc_with_rect();
    let (s, p) = (Selection::default(), paint());
    let base = || ToolContext { smart_guides: false, snap_to_point: false, ..cx(&d, &s, &p) };
    let c = base();
    let (near, small) = (ToolContext { selection_tolerance: 1.0, ..base() }, ToolContext { anchor_size: 1, ..base() });
    for (at, changed) in [(Point::new(150.0, 102.0), &near), (Point::new(96.0, 100.0), &small)] {
        let mut t = AnchorTool::new("scissors");
        t.pointer(&c, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        assert_eq!(t.hover_object(&c, at, Mods::default()).map(|h| h.id), Some(rect), "{at:?}");
        assert_eq!(t.hover_object(changed, at, Mods::default()), None, "the reach changed: {at:?}");
        let pressed = AnchorTool::new("scissors").pointer(changed, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert!(pressed.is_empty(), "the click cuts nothing: {at:?}");
        t.pointer(changed, &PointerEvent::new(PointerKind::Move, at.x, at.y));
        assert_eq!(t.hover_object(changed, at, Mods::default()), None, "hovered again: {at:?}");
    }
}

/// A fresh or invalidated cursor computes the drawing snap just as a press does.
#[test]
fn scissors_cursor_without_hover_uses_the_press_snap() {
    let (mut d, _) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 1.0, subdivisions: 1 };
    let id = d.alloc_id();
    d.insert(
        Some(d.layers[0].id),
        1,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::shapes::line(Point::new(100.6, 300.0), Point::new(200.4, 300.0)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let selected = Selection::default();
    let paint = paint();
    for grid in [false, true] {
        let c = ToolContext { smart_guides: false, snap_to_point: false, snap_to_grid: grid, snap_to_pixel: !grid, ..cx(&d, &selected, &paint) };
        for (at, expected) in [
            (Point::new(100.6, 300.0), Cursor::Scissors),
            (Point::new(99.6, 300.0), Cursor::ScissorsNotAllowed),
            (Point::new(200.4, 300.0), Cursor::Scissors),
            (Point::new(200.6, 300.0), Cursor::ScissorsNotAllowed),
            (Point::new(400.0, 400.0), Cursor::ScissorsNotAllowed),
        ] {
            for stale in [false, true] {
                let mut tool = AnchorTool::new("scissors");
                if stale {
                    let previous = ToolContext { snap_to_grid: false, snap_to_pixel: false, ..cx(&d, &selected, &paint) };
                    tool.pointer(&previous, &PointerEvent::new(PointerKind::Move, at.x, at.y));
                }
                assert_eq!(tool.cursor(&c, at, Mods::default()), expected, "grid={grid}, stale={stale}, {at:?}");
                let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
                let cuttable = match &actions[..] {
                    [Action::Exec(_, args)] => {
                        let cut = if let Some(ai) = args["anchor"].as_u64() {
                            ScissorsCut::Anchor { id, si: 0, ai: ai as usize }
                        } else {
                            ScissorsCut::Segment { id, si: 0, seg: args["segment"].as_u64().unwrap() as usize, t: args["t"].as_f64().unwrap() }
                        };
                        cut.point(&c).is_some()
                    }
                    [] => false,
                    _ => panic!("unexpected actions: {actions:?}"),
                };
                assert_eq!(cuttable, expected == Cursor::Scissors);
            }
        }
    }
}

#[test]
fn scissors_cut_location_rejects_stale_or_invalid_segment_hits() {
    let (d, id) = doc_with_rect();
    let selected = Selection::default();
    let paint = paint();
    let c = cx(&d, &selected, &paint);
    let sp = &d.node(id).unwrap().path_data().unwrap().subpaths[0];
    let hit = |id, si, seg, t| ScissorsCut::Segment { id, si, seg, t };
    for t in [0.0, 0.5e-6] {
        assert_eq!(hit(id, 0, 0, t).location(&c), Some(sp.anchors[0].p));
    }
    for t in [1.0 - 0.5e-6, 1.0] {
        assert_eq!(hit(id, 0, 0, t).location(&c), Some(sp.anchors[1].p));
    }
    assert_eq!(hit(id, 0, 0, 0.5).location(&c), Some(sp.segment(0).eval(0.5)));
    for invalid in [
        hit(NodeId(u64::MAX), 0, 0, 0.5),
        hit(id, usize::MAX, 0, 0.5),
        hit(id, 0, sp.segment_count(), 0.5),
        hit(id, 0, 0, -0.1),
        hit(id, 0, 0, 1.1),
        hit(id, 0, 0, f64::NAN),
    ] {
        assert!(invalid.location(&c).is_none());
    }
}

/// [`AnchorTool::scissors_canonical_end`] on subpath `si` of object `id`, when there is one.
fn canonical_end(cx: &ToolContext, id: NodeId, si: usize, p: Point) -> Option<ScissorsCut> {
    let sp = drawn::subpath(cx.doc, id, si)?;
    AnchorTool::scissors_canonical_end(cx, (id, si), &sp, p)
}

/// Every subpath treated as an open end at an art snap stays excluded when that
/// snap gives way. A separate nearby path can still receive the fallback cut.
#[test]
fn scissors_fallback_excludes_all_canonical_open_ends() {
    use craft_geom::kurbo::ParamCurveNearest;
    for end in [false, true] {
        for nearby in [false, true] {
            let (mut d, rectangle) = doc_with_rect();
            let empty = d.alloc_id();
            d.insert(
                Some(d.layers[0].id),
                1,
                vectorcraft_doc::Node::path(empty, craft_geom::PathData::default(), vectorcraft_doc::Appearance::default_art()),
            )
            .unwrap();
            let start = if end { -999_899.5 } else { 99.5 };
            let mut curve = craft_geom::SubPath::polyline(&[Point::new(start, 300.0), Point::new(start + 1_000_000.0, 300.0)], false);
            curve.anchors[0].h_out = Point::new(start + 1_000_000.0 / 3.0, 300.0);
            curve.anchors[1].h_in = Point::new(start + 2_000_000.0 / 3.0, 300.0);
            let near = curve.segment(0).nearest(Point::new(100.0, 300.0), 1e-6);
            assert!(if end { (1.0 - 1e-6..1.0).contains(&near.t) } else { near.t > 0.0 && near.t <= 1e-6 }, "fixture: end={end}, t={}", near.t);
            assert!(near.distance_sq <= 1e-12);
            let mut ends = Vec::new();
            for index in 0..2 {
                let id = d.alloc_id();
                d.insert(
                    Some(d.layers[0].id),
                    index + 2,
                    vectorcraft_doc::Node::path(id, craft_geom::PathData::single(curve.clone()), vectorcraft_doc::Appearance::default_art()),
                )
                .unwrap();
                ends.push(id);
            }
            let stub = d.alloc_id();
            d.insert(
                Some(d.layers[0].id),
                4,
                vectorcraft_doc::Node::path(
                    stub,
                    craft_geom::shapes::line(Point::new(100.0, 250.0), Point::new(100.0, 300.0)),
                    vectorcraft_doc::Appearance::default_art(),
                ),
            )
            .unwrap();
            let target = d.alloc_id();
            if nearby {
                d.insert(
                    Some(d.layers[0].id),
                    5,
                    vectorcraft_doc::Node::path(
                        target,
                        craft_geom::shapes::line(Point::new(80.0, 301.0), Point::new(200.0, 301.0)),
                        vectorcraft_doc::Appearance::default_art(),
                    ),
                )
                .unwrap();
            }
            let paint = paint();
            for selected in ends {
                let mut selection = Selection::default();
                selection.set([selected]);
                let c = cx(&d, &selection, &paint);
                let snap = Point::new(100.0, 300.0);
                assert!(canonical_end(&c, rectangle, 0, snap).is_none());
                assert!(canonical_end(&c, empty, 0, snap).is_none());
                assert!(canonical_end(&c, NodeId(u64::MAX), 0, snap).is_none());
                assert!(canonical_end(&c, selected, usize::MAX, snap).is_none());
                assert!(canonical_end(&c, d.layers[0].id, 0, snap).is_none());
                if nearby {
                    assert!(canonical_end(&c, target, 0, Point::new(100.0, 301.0)).is_none(), "an interior hit remains eligible");
                }
                let mut tool = AnchorTool::new("scissors");
                let raw = Point::new(if end { 98.5 } else { 101.5 }, 300.0);
                tool.pointer(&c, &PointerEvent::new(PointerKind::Move, raw.x, raw.y));
                assert!(tool.scissors_hover.as_ref().unwrap().shared.distance(Point::new(100.0, 300.0)) < 1e-6, "the stub end wins the art snap");
                assert_eq!(
                    tool.cursor(&c, raw, Mods::default()),
                    if nearby { Cursor::Scissors } else { Cursor::ScissorsNotAllowed },
                    "canonical ends must not supply a fallback cut: nearby={nearby}"
                );
                let markers = review_8655_markers(&tool, &c);
                let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, raw.x, raw.y));
                let [Action::Exec(command, args)] = &actions[..] else { panic!("missing split: {actions:?}") };
                assert_eq!(command, "path.split");
                if nearby {
                    assert_eq!(args["id"], target.0);
                    let cut = scissors_cut_at(&d, target, &actions);
                    assert!(cut.distance(Point::new(raw.x, 301.0)) < 1e-6);
                    assert!(markers.iter().any(|p| p.distance(cut) < 1e-6));
                } else {
                    assert_eq!(args["id"], selected.0);
                    let t = args["t"].as_f64().unwrap();
                    assert!(if end { t >= 1.0 - 1e-6 } else { t <= 1e-6 }, "the press still reports the canonical end: {t}");
                    assert!(markers.is_empty());
                }
            }
        }
    }
}

/// An end that is merely nearby does not displace a closer eligible segment.
#[test]
fn scissors_nearest_segment_stays_ahead_of_a_nonexact_end() {
    let (mut d, _) = doc_with_rect();
    d.grid = vectorcraft_doc::GridPrefs { spacing: 10.0, subdivisions: 1 };
    let id = d.alloc_id();
    let points = [Point::new(100.0, 301.0), Point::new(200.0, 301.0), Point::new(200.0, 304.0), Point::new(120.0, 304.0), Point::new(120.0, 302.0)];
    d.insert(
        Some(d.layers[0].id),
        1,
        vectorcraft_doc::Node::path(
            id,
            craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)),
            vectorcraft_doc::Appearance::default_art(),
        ),
    )
    .unwrap();
    let mut selected = Selection::default();
    selected.set([id]);
    let paint = paint();
    let c = ToolContext { smart_guides: false, snap_to_point: false, snap_to_grid: true, ..cx(&d, &selected, &paint) };
    let mut tool = AnchorTool::new("scissors");
    let raw = Point::new(120.2, 300.2);
    tool.pointer(&c, &PointerEvent::new(PointerKind::Move, raw.x, raw.y));
    assert_eq!(tool.cursor(&c, raw, Mods::default()), Cursor::Scissors, "the nearer segment must stay eligible");
    let markers = review_8655_markers(&tool, &c);
    let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, raw.x, raw.y));
    let cut = scissors_cut_at(&d, id, &actions);
    assert!(cut.distance(Point::new(120.0, 301.0)) < 1e-6);
    assert!(markers.iter().any(|p| p.distance(cut) < 1e-6));
}

/// Choosing a cut on a blend key drawn turned reads the key as often with forty subpaths of each
/// kind as with one: each read copies the whole key.
#[test]
fn scissors_read_a_turned_blend_key_as_often_whatever_its_subpaths() {
    use craft_geom::{PathData, SubPath};
    // Stored places; the blend turns the key about its center, (100, 100).
    let (end, raw) = (Point::new(100.0, 100.0), Point::new(102.0, 100.0));
    let reads = |count: u32| {
        let line = |a: Point, b: Point| SubPath::polyline(&[a, b], false);
        let mut subpaths = vec![line(Point::new(102.0, 70.0), Point::new(102.0, 130.0))];
        for i in 0..count {
            let y = 90.0 + 20.0 * f64::from(i) / f64::from(count);
            // One ends at `end`, one ends just short of it, and one is out of reach.
            subpaths.push(line(end, Point::new(70.0, y)));
            subpaths.push(line(Point::new(end.x - 5e-7, end.y), Point::new(70.0, y)));
            subpaths.push(line(Point::new(120.0, y), Point::new(130.0, y)));
        }
        let mut d = vectorcraft_doc::Document::new(500.0, 500.0);
        let id = d.alloc_id();
        let key = vectorcraft_doc::Node::path(id, PathData { subpaths }, vectorcraft_doc::Appearance::default_art());
        let m = add_turned_blend_key(&mut d, key);
        let (selected, paint) = (Selection::default(), paint());
        let c = ToolContext { smart_guides: true, snap_to_pixel: false, snap_to_grid: false, ..cx(&d, &selected, &paint) };
        // The snap is to the drawn end, which cannot be cut; the pointer is on the first subpath.
        let snapped = drawn::anchor(&d, id, 1, 0).unwrap().p;
        drawn::OBJECT_READS.set(0);
        let (at, cut, fallback) = AnchorTool::scissors_target(&c, m * raw, snapped);
        let reads = drawn::OBJECT_READS.get();
        assert!(fallback, "{count}: the snap gives way");
        assert_eq!(cut.map(|cut| cut.subpath()), Some((id, 0)), "{count}");
        assert!(at.distance(m * raw) < 1e-6, "{count}: {at:?}");
        reads
    };
    assert_eq!(reads(40), reads(1));
}

/// Repaints reuse cursor targets until the document changes, without changing hover feedback.
#[test]
fn scissors_cursor_keeps_targets_until_the_revision_changes() {
    let (d, rect) = doc_with_rect();
    let (selected, paint) = (Selection::default(), paint());
    let mut c = cx(&d, &selected, &paint);
    for hovered in [false, true] {
        let mut tool = AnchorTool::new("scissors");
        if hovered {
            tool.pointer(&c, &PointerEvent::new(PointerKind::Move, 204.0, 140.0));
        }
        // A different pointer position takes the no-current-hover branch in both cases.
        let at = Point::new(204.0, 160.0);
        let overlays = tool.overlays(&c);
        let hover = tool.scissors_hover.as_ref().map(|h| (h.raw, h.shared, h.snapped));
        assert!(!tool.scissors_cursor_snap.borrow().is_current(&c, &[]));
        for _ in 0..3 {
            assert_eq!(tool.cursor(&c, at, Mods::default()), Cursor::Scissors);
            assert!(tool.scissors_cursor_snap.borrow().is_current(&c, &[]));
            assert_eq!(tool.overlays(&c), overlays);
            assert_eq!(tool.scissors_hover.as_ref().map(|h| (h.raw, h.shared, h.snapped)), hover);
        }
        c.revision.1 += 1;
        assert!(!tool.scissors_cursor_snap.borrow().is_current(&c, &[]));
        let overlays = tool.overlays(&c);
        for at in [at, Point::new(400.0, 400.0), at] {
            let expected = if at.x < 300.0 { Cursor::Scissors } else { Cursor::ScissorsNotAllowed };
            assert_eq!(tool.cursor(&c, at, Mods::default()), expected);
            assert!(tool.scissors_cursor_snap.borrow().is_current(&c, &[]));
            assert_eq!(tool.overlays(&c), overlays);
            assert_eq!(tool.scissors_hover.as_ref().map(|h| (h.raw, h.shared, h.snapped)), hover);
        }
        let actions = tool.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        assert!(scissors_cut_at(&d, rect, &actions).distance(Point::new(200.0, 160.0)) < 1e-6);
    }
}
