use super::*;
use crate::testutil::*;
use crate::{Mods, PointerKind, ToolKey};
use craft_geom::{Rect, shapes};
use vectorcraft_doc::{Appearance, Node};

/// A live 100 × 100 rectangle at (100, 100) with corner radius `r`.
fn live_rect(r: f64, xf: Affine) -> (Document, NodeId) {
    live_shape(100.0, 100.0, r, xf)
}

/// A live `w` × `h` rectangle with corner radius `r`.
fn live_shape(w: f64, h: f64, r: f64, xf: Affine) -> (Document, NodeId) {
    let live = LiveShape::Rectangle { w, h, radii: [r; 4], kinds: Default::default(), radii_relative: false, xf };
    doc_with(live.to_path(), Some(live))
}

/// A document holding one path with its live shape.
fn doc_with(path: PathData, live: Option<LiveShape>) -> (Document, NodeId) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let mut n = Node::path(id, path, Appearance::default_art());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = live.map(Box::new);
    }
    d.insert(Some(l), 0, n).unwrap();
    (d, id)
}

/// A five-pointed star at (200, 200) of radii 60 and 30 (#511): a plain path.
fn star() -> (Document, NodeId) {
    doc_with(craft_geom::shapes::star(Point::new(200.0, 200.0), 60.0, 30.0, 5, 0.0), None)
}

fn selected(id: NodeId) -> Selection {
    let mut s = Selection::default();
    s.add(id);
    s
}

fn pts(w: &CornerWidgets) -> Vec<Point> {
    w.visible().collect()
}

fn radius(a: &Action) -> f64 {
    let Action::Preview(c, v) = a else { panic!("not a preview: {a:?}") };
    assert_eq!(c, "object.setLiveShape");
    v["radius"].as_f64().unwrap()
}

#[test]
fn widgets_sit_inside_each_corner() {
    let (d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let w = CornerWidgets::of(&d, &selected(id), 1.0, false).unwrap();
    assert_eq!(pts(&w), [Point::new(110.0, 110.0), Point::new(190.0, 110.0), Point::new(190.0, 190.0), Point::new(110.0, 190.0)]);
    // A larger radius moves them to the arc centres; zooming in keeps a 10 px minimum.
    let (d, id) = live_rect(20.0, Affine::translate((100.0, 100.0)));
    assert_eq!(pts(&CornerWidgets::of(&d, &selected(id), 1.0, false).unwrap())[0], Point::new(120.0, 120.0));
    assert_eq!(pts(&CornerWidgets::of(&d, &selected(id), 4.0, false).unwrap())[2], Point::new(180.0, 180.0));
    // Hidden when the shape is tiny on screen and without a single selection; a plain path
    // shows them with Direct Selection only.
    assert!(CornerWidgets::of(&d, &selected(id), 0.2, true).is_none());
    let (d, id) = doc_with_rect();
    assert!(CornerWidgets::of(&d, &selected(id), 1.0, false).is_none());
    assert_eq!(pts(&CornerWidgets::of(&d, &selected(id), 1.0, true).unwrap())[0], Point::new(110.0, 110.0));
    assert!(CornerWidgets::of(&d, &Selection::default(), 1.0, true).is_none());
}

/// A sheared rectangle's corners are measured on its outline in the document (#12608), so its widgets are those
/// of a path with that outline: hidden while a side is too short on screen. With enough room, all four widgets
/// are at least one hit reach apart.
#[test]
fn a_sheared_rectangles_corner_widgets_hide_until_there_is_room_for_the_inset() {
    let shear = Affine::new([1.0, 0.0, 1.0, 0.1, 0.0, 0.0]);
    let (d, id) = live_rect(0.0, shear);
    let s = selected(id);
    assert!(CornerWidgets::of(&d, &s, 0.25, true).is_none());
    let outline = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).transformed(shear);
    let (p, path_id) = doc_with(outline.clone(), Some(LiveShape::Path { base: outline, radii: vec![], kinds: vec![], radii_relative: false }));
    for zoom in [0.35, 2.0] {
        let shown = |d: &Document, id| CornerWidgets::of(d, &selected(id), zoom, true).map(|w| pts(&w));
        assert_eq!(shown(&d, id), shown(&p, path_id), "at zoom {zoom}");
    }

    let zoom = 2.0;
    let points = pts(&CornerWidgets::of(&d, &s, zoom, true).unwrap());
    assert_eq!(points.len(), 4);
    let reach = HIT_REACH_PX / zoom;
    for (i, at) in points.iter().enumerate() {
        for other in &points[i + 1..] {
            assert!(at.distance(*other) >= reach, "widgets at {at:?} and {other:?} are closer than the hit reach");
        }
    }

    let (d, id) = live_rect(0.0, Affine::new([1.0, 0.0, 0.1, 0.1, 0.0, 0.0]));
    assert!(CornerWidgets::of(&d, &selected(id), 1.0, true).is_none(), "a side of the sheared outline is too short");
}

#[test]
fn corner_widgets_hide_when_the_transform_determinant_overflows() {
    // The shear keeps LiveCorners from folding the scale into the rectangle's dimensions.
    let xf = Affine::new([1e200, 0.0, 1e110, 1e110, 0.0, 0.0]);
    let (d, id) = live_rect(0.0, xf);
    assert!(CornerWidgets::of(&d, &selected(id), 1.0, true).is_none());
}

#[test]
fn selection_corner_widgets_remain_after_rounding_a_sheared_rectangle() {
    let shear = Affine::translate((100.0, 100.0)) * Affine::new([2.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
    let (mut d, id) = live_rect(0.0, shear);
    let s = selected(id);
    let before = CornerWidgets::of(&d, &s, 1.0, false).unwrap();
    assert_eq!(before.corners().len(), 4);
    let NodeKind::Path { path, live, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("not a path") };
    vectorcraft_doc::corners::set_corners(path, live, &[0, 1, 2, 3].into_iter().collect(), Some(15.0), None);
    assert!(matches!(live.as_deref(), Some(LiveShape::Rectangle { .. })));
    let after = CornerWidgets::of(&d, &s, 1.0, false).unwrap();
    assert_eq!(after.corners(), before.corners());
    assert_eq!(pts(&after).len(), 4);
}

#[test]
fn a_corner_rounded_past_half_a_side_keeps_its_widget_apart() {
    let live = LiveShape::Rectangle {
        w: 100.0,
        h: 100.0,
        radii: [0.0, 0.0, 90.0, 0.0],
        kinds: Default::default(),
        radii_relative: false,
        xf: Affine::translate((100.0, 100.0)),
    };
    let (d, id) = doc_with(live.to_path(), Some(live));
    let s = selected(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let points = pts(&CornerWidgets::for_tool(&cx, true).unwrap());
    assert_eq!(points.len(), 4);
    let hit_reach = cx.tol(5.0);
    for (i, &a) in points.iter().enumerate() {
        for &b in &points[i + 1..] {
            assert!(a.distance(b) >= hit_reach, "widgets at {a:?} and {b:?} are closer than the hit reach of {hit_reach}");
        }
    }
}

#[test]
fn dragging_a_widget_inward_rounds_all_corners_in_one_step() {
    let (d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let s = selected(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    for mut t in [crate::create("selection"), crate::create("directSelection")] {
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 190.0, 191.0)).is_empty());
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 175.0, 176.0));
        assert_eq!(a[0], Action::Begin("Corner Radius".into()));
        assert!((radius(&a[1]) - 15.0).abs() < 1e-9);
        assert!(matches!(&a[1], Action::Preview(_, v) if v["id"] == id.0));
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text == "Radius: 15.00 pt")));
        let quiet = ToolContext { measurement_labels: false, ..crate::testutil::cx(&d, &s, &p) };
        assert!(!t.overlays(&quiet).iter().any(|o| matches!(o, Overlay::Measure { .. })));
        // Past the middle the corner is fully round; back outside it is square.
        assert_eq!(radius(&t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 100.0, 100.0))[0]), 50.0);
        assert_eq!(radius(&t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 260.0, 260.0))[0]), 0.0);
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 260.0, 260.0)), vec![Action::Commit]);
    }
}

/// #938: with two rectangles selected, both show their widgets, and a drag on either rounds
/// the corners of both in one step; with Direct Selection, each its shown corners.
#[test]
fn widgets_of_several_selected_paths_drag_together() {
    let (mut d, a) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let live = LiveShape::Rectangle {
        w: 100.0,
        h: 100.0,
        radii: [0.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: Affine::translate((300.0, 100.0)),
    };
    let b = d.alloc_id();
    let mut n = Node::path(b, live.to_path(), Appearance::default_art());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = Some(Box::new(live));
    }
    let l = d.layers[0].id;
    d.insert(Some(l), 1, n).unwrap();
    let mut s = selected(a);
    s.add(b);
    assert_eq!(pts(&CornerWidgets::of(&d, &s, 1.0, false).unwrap()).len(), 8);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = crate::create("selection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 390.0, 191.0));
    let preview = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 375.0, 176.0));
    assert!((radius(&preview[1]) - 15.0).abs() < 1e-9);
    let Action::Preview(_, v) = &preview[1] else { panic!() };
    assert_eq!(v["items"], json!([{"id": a.0}, {"id": b.0}]));
    // Direct Selection with one anchor of the first: every widget shows, and a drag edits its
    // corner and the whole second.
    s.anchors.insert(a, [(0, 2)].into());
    let w = CornerWidgets::of(&d, &s, 1.0, true).unwrap();
    assert_eq!(w.corners(), [0, 1, 2, 3, 0, 1, 2, 3]);
    assert_eq!(w.picked(), [2, 0, 1, 2, 3]);
    assert_eq!(w.command("radius", json!(5.0)), json!({"items": [{"id": a.0, "corners": [2]}, {"id": b.0}], "radius": 5.0}));
}

/// #442: on a 200 × 80 rectangle the widgets sit at the centres of the corners as drawn, also
/// with a radius past half the shorter side; a drag past fully round stops every corner there
/// and outlines them in red.
#[test]
fn widgets_of_a_non_square_rectangle_follow_the_drawn_corners() {
    let (d, id) = live_shape(200.0, 80.0, 60.0, Affine::translate((100.0, 100.0)));
    let s = selected(id);
    let w = CornerWidgets::of(&d, &s, 1.0, false).unwrap();
    let centres = [Point::new(140.0, 140.0), Point::new(260.0, 140.0), Point::new(260.0, 140.0), Point::new(140.0, 140.0)];
    assert_eq!(pts(&w), centres);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let red = |t: &dyn crate::Tool| {
        t.overlays(&cx).into_iter().find_map(|o| match o {
            Overlay::Path { path, color, .. } if color == crate::builder::HIGHLIGHT_RED => Some(path),
            _ => None,
        })
    };
    let mut t = crate::create("selection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 140.0, 140.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 200.0));
    assert_eq!(radius(&a[1]), 40.0);
    // The four arcs, each a quarter circle of radius 40 starting on a side.
    let arcs = red(t.as_ref()).expect("the limit shows");
    let starts: Vec<_> = arcs.elements().iter().filter_map(|e| if let craft_geom::PathEl::MoveTo(p) = e { Some(*p) } else { None }).collect();
    assert_eq!(starts, [Point::new(260.0, 100.0), Point::new(300.0, 140.0), Point::new(140.0, 180.0), Point::new(100.0, 140.0)]);
    // Back below the limit, the outline goes.
    assert_eq!(radius(&t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 130.0, 130.0))[0]), 30.0);
    assert!(red(t.as_ref()).is_none());
}

/// #442: a rectangle saved stretched (an uneven scale in its transform, before #291) shows its
/// widgets and drags its radius in document units, as `object.setLiveShape` sets it.
#[test]
fn a_stretched_rectangle_drags_its_radius_in_document_units() {
    // 50 × 80 with 10 pt corners stretched 4 × 1: drawn 200 × 80, a mean radius of 20.
    let (d, id) = live_shape(50.0, 80.0, 10.0, Affine::translate((100.0, 100.0)) * Affine::scale_non_uniform(4.0, 1.0));
    let s = selected(id);
    let w = CornerWidgets::of(&d, &s, 1.0, false).unwrap();
    assert_eq!(pts(&w)[0], Point::new(120.0, 120.0));
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 120.0, 120.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 110.0, 110.0));
    assert!((radius(&a[1]) - 10.0).abs() < 1e-9, "{a:?}");
}

#[test]
fn drag_follows_a_rotated_shape_and_a_click_does_nothing() {
    // Rotated 90°: the shape's top-left corner is at document (200, 100).
    let xf = Affine::translate((200.0, 100.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2);
    let (d, id) = live_rect(10.0, xf);
    let s = selected(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let w = CornerWidgets::of(&d, &s, 1.0, false).unwrap();
    assert!(pts(&w)[0].distance(Point::new(190.0, 110.0)) < 1e-9);
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 190.0, 110.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 180.0, 120.0));
    assert!((radius(&a[1]) - 20.0).abs() < 1e-9);
    // A click without a drag leaves the shape (and the undo history) alone.
    let mut t = crate::create("selection");
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 190.0, 110.0)).is_empty());
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 190.0, 110.0)).is_empty());
}

/// Direct Selection: a click on a widget (no drag) selects its corner, as a click on the
/// corner's anchor does, so the next drag on that widget rounds that corner alone; Shift
/// toggles the corner, except while every corner is selected (#5188, see
/// `a_shift_click_on_a_widget_of_a_whole_path_picks_its_corner`). The Selection tool's click
/// still does nothing.
#[test]
fn a_click_on_a_widget_with_direct_selection_selects_its_corner() {
    let (d, id) = live_rect(10.0, Affine::translate((100.0, 100.0)));
    let s = selected(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    let w = pts(&CornerWidgets::of(&d, &s, 1.0, true).unwrap())[2];
    // The bottom-right corner of a rounded rectangle is drawn with two anchors.
    let anchors: Vec<(usize, usize)> = LiveCorners::of(d.node(id).unwrap()).unwrap().anchors_of(&[2].into()).into_iter().collect();
    assert_eq!(anchors.len(), 2);
    let mut t = crate::create("directSelection");
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, w.x, w.y)).is_empty());
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, w.x, w.y));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": anchors, "mode": "set"}))]);
    // With that corner selected, its widget alone is picked, and a drag on it rounds it alone
    // (`direct_selected_corners_are_picked_and_round_alone`).
    let mut part = selected(id);
    part.anchors.insert(id, anchors.iter().copied().collect());
    assert_eq!(CornerWidgets::of(&d, &part, 1.0, true).unwrap().picked(), [2]);
    // A Shift-click on it then deselects it.
    let shift = Mods { shift: true, ..Mods::default() };
    let one = crate::testutil::cx(&d, &part, &p);
    t.pointer(&one, &PointerEvent::new(PointerKind::Down, w.x, w.y).with_mods(shift));
    let a = t.pointer(&one, &PointerEvent::new(PointerKind::Up, w.x, w.y).with_mods(shift));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": anchors, "mode": "toggle"}))]);
    let mut t = crate::create("selection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, w.x, w.y));
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, w.x, w.y)).is_empty());
}

/// #5188: while every corner of a path is selected (the path selected whole), a Shift-click on a
/// widget picks that corner alone, as the first click of "click one widget, then Shift-click the
/// others" does, rather than deselecting it and leaving the others. Once some corners are picked,
/// Shift-clicks toggle.
#[test]
fn a_shift_click_on_a_widget_of_a_whole_path_picks_its_corner() {
    let (d, id) = live_rect(10.0, Affine::translate((100.0, 100.0)));
    let p = paint();
    let lc = LiveCorners::of(d.node(id).unwrap()).unwrap();
    let anchors = |k: usize| -> Vec<(usize, usize)> { lc.anchors_of(&[k].into()).into_iter().collect() };
    let shift = Mods { shift: true, ..Mods::default() };
    let click = |s: &Selection, at: Point| {
        let cx = crate::testutil::cx(&d, s, &p);
        let mut t = crate::create("directSelection");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(shift));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(shift))
    };
    let pick = |k: usize, mode: &str| vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": anchors(k), "mode": mode}))];
    // Selected whole: every widget shows; a Shift-click on one picks its corner alone.
    let whole = selected(id);
    let w = pts(&CornerWidgets::of(&d, &whole, 1.0, true).unwrap());
    assert_eq!(w.len(), 4);
    assert_eq!(click(&whole, w[2]), pick(2, "set"));
    // Every anchor direct-selected is every corner selected too.
    let mut every = selected(id);
    every.anchors.insert(id, (0..4).flat_map(anchors).collect());
    assert_eq!(click(&every, w[1]), pick(1, "set"));
    // Two corners picked: every widget still shows; a Shift-click on a picked one deselects that
    // corner, and on one not picked adds it (#1232).
    let mut two = selected(id);
    two.anchors.insert(id, [0, 2].into_iter().flat_map(anchors).collect());
    let shown = pts(&CornerWidgets::of(&d, &two, 1.0, true).unwrap());
    assert_eq!(shown, w);
    assert_eq!(click(&two, w[0]), pick(0, "toggle"));
    assert_eq!(click(&two, w[1]), pick(1, "toggle"));
}

/// #1232: a Shift-click on the widget of a rounded corner picked by one of its two anchors takes
/// the corner out whole (that anchor), and on a corner not picked puts both anchors in, so it never
/// swaps one anchor for the other and leaves the corner picked.
#[test]
fn a_shift_click_toggles_a_rounded_corner_whole() {
    let (d, id) = live_rect(10.0, Affine::translate((100.0, 100.0)));
    let p = paint();
    let lc = LiveCorners::of(d.node(id).unwrap()).unwrap();
    let anchors = |k: usize| -> Vec<(usize, usize)> { lc.anchors_of(&[k].into()).into_iter().collect() };
    // One anchor of corner 0 and one of corner 2.
    let (first, second) = (anchors(0)[0], anchors(2)[1]);
    let mut s = selected(id);
    s.anchors.insert(id, [first, second].into());
    let cx = cx(&d, &s, &p);
    let w = pts(&CornerWidgets::for_tool(&cx, true).unwrap());
    let shift = Mods { shift: true, ..Mods::default() };
    let click = |at: Point| {
        let mut t = crate::create("directSelection");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(shift));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(shift))
    };
    let toggle = |a: Vec<(usize, usize)>| vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": a, "mode": "toggle"}))];
    assert_eq!(click(w[2]), toggle(vec![second]));
    assert_eq!(click(w[1]), toggle(anchors(1)));
}

/// #5188: an anchor selected that is no corner (here half way along a side) shows every widget
/// but selects no corner, so a Shift-click on a widget adds its corner to that selection.
#[test]
fn a_shift_click_on_a_widget_adds_to_anchors_that_are_no_corner() {
    let corners = [(100.0, 100.0), (150.0, 100.0), (200.0, 100.0), (200.0, 200.0), (100.0, 200.0)].map(|(x, y)| Point::new(x, y));
    let (d, id) = doc_with(PathData::single(craft_geom::SubPath::polyline(&corners, true)), None);
    let p = paint();
    let mut s = selected(id);
    s.anchors.insert(id, [(0, 1)].into());
    let cx = cx(&d, &s, &p);
    let widgets = CornerWidgets::for_tool(&cx, true).unwrap();
    assert_eq!(widgets.corners().len(), 4, "no corner selected: every widget shows");
    let at = pts(&widgets)[0];
    let lc = LiveCorners::of(d.node(id).unwrap()).unwrap();
    let corner = *lc.all().iter().next().unwrap();
    let anchors: Vec<(usize, usize)> = lc.anchors_of(&[corner].into()).into_iter().collect();
    let shift = Mods { shift: true, ..Mods::default() };
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(shift));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(shift));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": anchors, "mode": "toggle"}))]);
    // A plain click picks the corner alone: no corner was selected to keep (#1232).
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, at.x, at.y));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": anchors, "mode": "set"}))]);
}

/// Two live 100 × 100 rectangles with square corners, at (100, 100) and (300, 100).
fn two_rects() -> (Document, NodeId, NodeId) {
    let (mut d, a) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let live = LiveShape::Rectangle {
        w: 100.0,
        h: 100.0,
        radii: [0.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: Affine::translate((300.0, 100.0)),
    };
    let b = d.alloc_id();
    let mut n = Node::path(b, live.to_path(), Appearance::default_art());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = Some(Box::new(live));
    }
    let l = d.layers[0].id;
    d.insert(Some(l), 1, n).unwrap();
    (d, a, b)
}

/// #1232: with some corners picked, a press on a widget that is not picked edits its corner alone:
/// a drag rounds it and an Alt-click cycles its kind, the picked corners are left as they are, and
/// the press picks nothing. With Shift the press adds its corner to the picked ones. A drag on a
/// picked widget edits the picked corners alone. A plain click on a widget not picked picks its
/// corner alone, and on a picked one keeps the picks, so a double-click on a picked widget opens
/// Corners for every picked corner.
#[test]
fn a_press_on_a_widget_not_picked_edits_its_corner_alone() {
    let (d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    // The top-left and bottom-right corners picked.
    let mut s = selected(id);
    s.anchors.insert(id, [(0, 0), (0, 2)].into());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let preview = |at: (f64, f64), to: (f64, f64), mods: Mods| {
        let mut t = crate::create("directSelection");
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.0, at.1).with_mods(mods)).is_empty());
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, to.0, to.1).with_mods(mods));
        assert_eq!(a[0], Action::Begin("Corner Radius".into()));
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, to.0, to.1).with_mods(mods)), vec![Action::Commit], "one undo step");
        a[1].clone()
    };
    let (plain, shift) = (Mods::default(), Mods { shift: true, ..Mods::default() });
    // The top-right widget (not picked) dragged in: corner 1 alone rounds.
    assert_eq!(
        preview((190.0, 110.0), (175.0, 125.0), plain),
        Action::Preview("object.setLiveShape".into(), json!({"id": id.0, "radius": 15.0, "corners": [1]}))
    );
    // Shift-dragged in: corners 0, 1 and 2 round.
    assert_eq!(
        preview((190.0, 110.0), (175.0, 125.0), shift),
        Action::Preview("object.setLiveShape".into(), json!({"id": id.0, "radius": 15.0, "corners": [0, 1, 2]}))
    );
    // The top-left widget (picked) dragged in: corners 0 and 2 alone.
    assert_eq!(
        preview((110.0, 110.0), (125.0, 125.0), plain),
        Action::Preview("object.setLiveShape".into(), json!({"id": id.0, "radius": 15.0, "corners": [0, 2]}))
    );
    // With three picked, the fourth widget's Shift-drag edits every corner, named one by one:
    // without `corners`, the command would edit the three the selection picks.
    let mut three = selected(id);
    three.anchors.insert(id, [(0, 0), (0, 1), (0, 2)].into());
    let cx3 = crate::testutil::cx(&d, &three, &p);
    let mut t = crate::create("directSelection");
    t.pointer(&cx3, &PointerEvent::new(PointerKind::Down, 110.0, 190.0).with_mods(shift));
    let a = t.pointer(&cx3, &PointerEvent::new(PointerKind::Drag, 125.0, 175.0).with_mods(shift));
    assert_eq!(a[1], Action::Preview("object.setLiveShape".into(), json!({"id": id.0, "radius": 15.0, "corners": [0, 1, 2, 3]})));
    // An Alt-click on the bottom-left widget (not picked) cycles the kind of 3 alone.
    let alt = Mods { alt: true, ..Mods::default() };
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 190.0).with_mods(alt));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 110.0, 190.0).with_mods(alt));
    assert_eq!(a, vec![Action::Exec("object.setLiveShape".into(), json!({"id": id.0, "kind": "invertedRound", "corners": [3]}))]);
    // With Shift, the Alt-click cycles the kind of corners 0, 2 and 3.
    let shift_alt = Mods { shift: true, ..alt };
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 190.0).with_mods(shift_alt));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 110.0, 190.0).with_mods(shift_alt));
    assert_eq!(a, vec![Action::Exec("object.setLiveShape".into(), json!({"id": id.0, "kind": "invertedRound", "corners": [0, 2, 3]}))]);
    // A double-click on it opens Corners for its corner alone, which its first click picks.
    let a = crate::create("directSelection").pointer(&cx, &PointerEvent::new(PointerKind::DoubleClick, 110.0, 190.0));
    assert_eq!(a, vec![Action::Dialog(DIALOG.into(), json!({"id": id.0, "corners": [3]}))]);
    // A plain click on it (no drag) picks its corner alone.
    let bottom_left: Vec<(usize, usize)> = LiveCorners::of(d.node(id).unwrap()).unwrap().anchors_of(&[3].into()).into_iter().collect();
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 190.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 110.0, 190.0));
    assert_eq!(a, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": bottom_left, "mode": "set"}))]);
    // A plain click on the picked top-left widget keeps both picks, so a double-click there, whose
    // first click is such a click, opens Corners for both.
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 110.0));
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 110.0, 110.0)).is_empty());
    let a = crate::create("directSelection").pointer(&cx, &PointerEvent::new(PointerKind::DoubleClick, 110.0, 110.0));
    assert_eq!(a, vec![Action::Dialog(DIALOG.into(), json!({"id": id.0, "corners": [0, 2]}))]);
}

/// #1232, #2898: Up while a widget not picked is pressed changes its corner's kind alone;
/// with Shift held on the press, it includes the picked corners.
#[test]
fn an_arrow_while_a_widget_not_picked_is_pressed_edits_its_corner_alone() {
    let (d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let mut s = selected(id);
    s.anchors.insert(id, [(0, 0), (0, 2)].into());
    let p = paint();
    let cx = cx(&d, &s, &p);
    for (mods, corners) in [(Mods::default(), json!([1])), (Mods { shift: true, ..Mods::default() }, json!([0, 1, 2]))] {
        let mut t = crate::create("directSelection");
        assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 190.0, 110.0).with_mods(mods)).is_empty());
        let a = t.key(&cx, ToolKey::Up, Mods::default());
        let Action::Preview(command, params) = &a[1] else { panic!("not a preview: {a:?}") };
        assert_eq!(command, "object.setLiveShape");
        assert_eq!(params["corners"], corners);
        assert_eq!(params["kind"], "invertedRound");
        assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 190.0, 110.0).with_mods(mods)), vec![Action::Commit]);
    }
}

/// #1232: over a widget whose corner is not picked, the end of a selected anchor's direction
/// handle takes the press, the cursor and the double-click; here the handle of a curve's first
/// anchor ends on the rectangle's top-left widget. A picked widget there still takes them.
#[test]
fn a_handle_end_over_a_widget_not_picked_takes_the_press() {
    let (mut d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let line = d.alloc_id();
    let (a, b) = (Point::new(150.0, 150.0), Point::new(250.0, 150.0));
    let anchors = vec![craft_geom::Anchor::with_handles(a, a, Point::new(110.0, 110.0)), craft_geom::Anchor::with_handles(b, b, b)];
    let path = PathData::single(craft_geom::SubPath::new(anchors, false));
    let l = d.layers[0].id;
    d.insert(Some(l), 1, Node::path(line, path, Appearance::default_art())).unwrap();
    let p = paint();
    let pressed = |s: &Selection| {
        let cx = crate::testutil::cx(&d, s, &p);
        let mut t = crate::create("directSelection");
        let cursor = t.cursor(&cx, Point::new(110.0, 110.0), Mods::default());
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 110.0));
        let corner = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 125.0, 125.0)).contains(&Action::Begin("Corner Radius".into()));
        let double = crate::create("directSelection").pointer(&cx, &PointerEvent::new(PointerKind::DoubleClick, 110.0, 110.0));
        (corner, cursor == crate::Cursor::CornerRadius, double.iter().any(|a| matches!(a, Action::Dialog(k, _) if k == DIALOG)))
    };
    // The bottom-right corner picked and the curve's first anchor selected: the top-left widget is
    // not picked, and the handle end takes the press, the cursor and the double-click.
    let mut s = selected(id);
    s.add(line);
    s.anchors.insert(id, [(0, 2)].into());
    s.anchors.insert(line, [(0, 0)].into());
    assert_eq!(pressed(&s), (false, false, false));
    // The top-left corner picked: its widget takes them.
    s.anchors.insert(id, [(0, 0)].into());
    assert_eq!(pressed(&s), (true, true, true));
}

/// #1232: over a widget whose corner is not picked, an anchor no farther from the pointer than the
/// widget's center takes the press, the cursor and the double-click; here the end of a line that is
/// not selected, pressed off the widget's center or on it. One farther than the center, though
/// within point tolerance, leaves them to the widget.
#[test]
fn a_nearer_anchor_over_a_widget_not_picked_takes_the_press() {
    for (end, at, widget) in
        [((113.0, 113.0), (112.0, 112.0), false), ((110.0, 110.0), (110.0, 110.0), false), ((109.0, 109.0), (112.0, 112.0), true)]
    {
        let (mut d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
        let line = d.alloc_id();
        let path = PathData::single(craft_geom::SubPath::polyline(&[Point::new(end.0, end.1), Point::new(150.0, 160.0)], false));
        let l = d.layers[0].id;
        d.insert(Some(l), 1, Node::path(line, path, Appearance::default_art())).unwrap();
        let p = paint();
        let mut s = selected(id);
        s.anchors.insert(id, [(0, 2)].into());
        let cx = crate::testutil::cx(&d, &s, &p);
        let at = Point::new(at.0, at.1);
        let mut t = crate::create("directSelection");
        let cursor = t.cursor(&cx, at, Mods::default()) == crate::Cursor::CornerRadius;
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        let corner = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 125.0, 125.0)).contains(&Action::Begin("Corner Radius".into()));
        let double = crate::create("directSelection").pointer(&cx, &PointerEvent::new(PointerKind::DoubleClick, at.x, at.y));
        let dialog = double.iter().any(|a| matches!(a, Action::Dialog(k, _) if k == DIALOG));
        assert_eq!((corner, cursor, dialog), (widget, widget, widget), "line end at {end:?}, pressed at {at:?}");
    }
}

/// #1232: corners are picked across paths. With a corner of one rectangle picked and the other
/// rectangle selected whole, a Shift-click on a widget of either toggles that corner and keeps the
/// rest of the selection: on the whole rectangle it deselects the corner and leaves the other
/// three selected. A Shift-drag on a widget not picked edits it with every picked corner of both,
/// and a plain drag edits its corner alone.
#[test]
fn widgets_are_picked_across_paths() {
    let (d, a, b) = two_rects();
    let mut s = selected(a);
    s.add(b);
    s.anchors.insert(a, [(0, 0)].into());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let w = CornerWidgets::for_tool(&cx, true).unwrap();
    assert_eq!(w.corners(), [0, 1, 2, 3, 0, 1, 2, 3]);
    assert_eq!(w.picked(), [0, 0, 1, 2, 3]);
    let shift = Mods { shift: true, ..Mods::default() };
    let click = |at: Point| {
        let mut t = crate::create("directSelection");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y).with_mods(shift));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, at.x, at.y).with_mods(shift))
    };
    // The second rectangle's top-right widget (picked, the rectangle selected whole).
    assert_eq!(
        click(Point::new(390.0, 110.0)),
        vec![Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": b.0, "anchors": [[0, 1]]}], "mode": "toggle"}))]
    );
    // The first rectangle's top-right widget (not picked).
    assert_eq!(
        click(Point::new(190.0, 110.0)),
        vec![Action::Exec("select.anchors".into(), json!({"id": a.0, "anchors": [[0, 1]], "mode": "toggle"}))]
    );
    // Shift-dragging the first rectangle's bottom-left widget (not picked) edits it with the picks.
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 190.0).with_mods(shift));
    let out = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 125.0, 175.0).with_mods(shift));
    assert_eq!(
        out[1],
        Action::Preview("object.setLiveShape".into(), json!({"items": [{"id": a.0, "corners": [0, 3]}, {"id": b.0}], "radius": 15.0}))
    );
    // Dragged without Shift, it edits its corner alone and leaves the second rectangle as it is.
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 190.0));
    let out = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 125.0, 175.0));
    assert_eq!(out[1], Action::Preview("object.setLiveShape".into(), json!({"id": a.0, "corners": [3], "radius": 15.0})));
    // Both selected whole: a Shift-click still picks that corner alone (#5188).
    let both = {
        let mut s = selected(a);
        s.add(b);
        s
    };
    let cxb = crate::testutil::cx(&d, &both, &p);
    let mut t = crate::create("directSelection");
    t.pointer(&cxb, &PointerEvent::new(PointerKind::Down, 390.0, 110.0).with_mods(shift));
    let out = t.pointer(&cxb, &PointerEvent::new(PointerKind::Up, 390.0, 110.0).with_mods(shift));
    assert_eq!(out, vec![Action::Exec("select.anchors".into(), json!({"id": b.0, "anchors": [[0, 1]], "mode": "set"}))]);
}

/// #1232: a selected path whose widgets are all hidden (its sides too short on screen) still counts
/// when deciding whether every corner is picked. With one corner of a small rectangle picked and a
/// larger one selected whole, a click on the larger one's widget keeps the picks and a Shift-click
/// deselects that corner, so the small rectangle's pick stays.
#[test]
fn a_path_with_hidden_widgets_keeps_its_picks() {
    let (mut d, big) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let live = LiveShape::Rectangle {
        w: 20.0,
        h: 20.0,
        radii: [0.0; 4],
        kinds: Default::default(),
        radii_relative: false,
        xf: Affine::translate((300.0, 100.0)),
    };
    let small = d.alloc_id();
    let mut n = Node::path(small, live.to_path(), Appearance::default_art());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = Some(Box::new(live));
    }
    let l = d.layers[0].id;
    d.insert(Some(l), 1, n).unwrap();
    let mut s = selected(big);
    s.add(small);
    s.anchors.insert(small, [(0, 0)].into());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let w = CornerWidgets::for_tool(&cx, true).unwrap();
    assert_eq!(w.paths.len(), 1, "the small rectangle shows no widget");
    let press = |mods: Mods| {
        let mut t = crate::create("directSelection");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 190.0, 110.0).with_mods(mods));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 190.0, 110.0).with_mods(mods))
    };
    assert!(press(Mods::default()).is_empty());
    assert_eq!(
        press(Mods { shift: true, ..Mods::default() }),
        vec![Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": big.0, "anchors": [[0, 1]]}], "mode": "toggle"}))]
    );
}

/// #1232: a path whose picked corners are all hidden (wider than the angle preference) is left
/// out of a drag that starts on another path; the drag edits only corners that are picked or
/// pressed.
#[test]
fn a_path_with_no_picked_widget_showing_is_left_out_of_a_drag() {
    let (d, a, b) = two_rects();
    let mut s = selected(a);
    s.add(b);
    // One anchor of a picked; b selected whole.
    s.anchors.insert(a, [(0, 0)].into());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut w = CornerWidgets::for_tool(&cx, true).unwrap();
    // Drop the picked flag of a's widgets as if they were all hidden, keeping one unpicked shown.
    w.paths[0].widgets.retain(|w| !w.picked);
    assert_eq!(w.command("radius", json!(5.0)), json!({"id": b.0, "radius": 5.0}));
}

#[test]
fn direct_selected_corners_are_picked_and_round_alone() {
    let (d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    // Direct Selection picked the bottom-right anchor.
    let mut s = selected(id);
    s.anchors.insert(id, [(0, 2)].into());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let w = CornerWidgets::of(&d, &s, 1.0, true).unwrap();
    assert_eq!(w.picked(), [2]);
    let states: Vec<_> = w.visible_on().map(|(_, at, picked)| (at, picked)).collect();
    let at = |x, y| Point::new(x, y);
    assert_eq!(states, [(at(110.0, 110.0), false), (at(190.0, 110.0), false), (at(190.0, 190.0), true), (at(110.0, 190.0), false)]);
    assert!(over_widget(&cx, Point::new(110.0, 110.0), true), "the other corners' widgets show and can be pressed (#1232)");
    // The Selection tool still shows the picked corners' widgets alone.
    let selection = CornerWidgets::of(&d, &s, 1.0, false).unwrap();
    assert_eq!(pts(&selection), [Point::new(190.0, 190.0)]);
    assert!(!over_widget(&cx, Point::new(110.0, 110.0), false));
    let mut t = crate::create("directSelection");
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 190.0, 191.0)).is_empty());
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 175.0, 176.0));
    assert_eq!(a[0], Action::Begin("Corner Radius".into()));
    assert_eq!(a[1], Action::Preview("object.setLiveShape".into(), json!({"id": id.0, "radius": 15.0, "corners": [2]})));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 175.0, 176.0)), vec![Action::Commit]);
}

/// #2332: one corner rounded alone goes past half the side, until its cut reaches the
/// neighbouring anchors (the whole side of a square), or a rounded neighbour's cut.
#[test]
fn a_corner_rounded_alone_rounds_up_to_its_neighbours() {
    for (top_right, max) in [(0.0, 100.0), (30.0, 70.0)] {
        let live = LiveShape::Rectangle {
            w: 100.0,
            h: 100.0,
            radii: [0.0, top_right, 0.0, 0.0],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate((100.0, 100.0)),
        };
        let (d, id) = doc_with(live.to_path(), Some(live));
        // Direct Selection picked the bottom-right anchor.
        let mut s = selected(id);
        s.anchors.insert(id, [(0, if top_right > 0.0 { 3 } else { 2 })].into());
        let p = paint();
        let cx = cx(&d, &s, &p);
        assert_eq!(CornerWidgets::of(&d, &s, 1.0, true).unwrap().picked(), [2]);
        let mut t = crate::create("directSelection");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 190.0, 190.0));
        assert!((radius(&t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 130.0, 130.0))[1]) - 60.0).abs() < 1e-9);
        assert!(!t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { .. })), "60 is below the limit");
        assert_eq!(radius(&t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 0.0, 0.0))[0]), max);
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { .. })), "the limit shows");
    }
}

/// With relative radii a corner draws no larger than its own maximum (half the side of a square),
/// and a drag on the widget beside a picked corner stops there, with or without a rounded
/// neighbor, and the limit shows.
#[test]
fn a_drag_beside_a_relative_corner_stops_at_the_corners_largest_radius() {
    for top_right in [0.0, 0.6] {
        let live = LiveShape::Rectangle {
            w: 100.0,
            h: 100.0,
            radii: [0.0, top_right, 0.0, 0.0],
            kinds: Default::default(),
            radii_relative: true,
            xf: Affine::translate((100.0, 100.0)),
        };
        let max = path_corners_max(&live, 2);
        let (d, id) = doc_with(live.to_path(), Some(live));
        // The top-right corner is picked; the press is on the bottom-right widget, not picked.
        let mut s = selected(id);
        s.anchors.insert(id, [(0, 1)].into());
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = crate::create("directSelection");
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 190.0, 190.0));
        let r = radius(&t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 0.0, 0.0))[1]);
        assert!(r <= max + 1e-9, "the drag stops at the corner's largest radius {max}, not {r}");
        assert!(r >= max - 1e-9, "the drag reaches the corner's largest radius {max}, not {r}");
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { .. })), "the limit shows");
    }
}

/// With relative radii on two squares of different sizes, a drag to the larger corner's limit
/// draws the smaller square's red cut at that corner's own largest radius, as the preview does.
#[test]
fn the_limit_outline_of_a_smaller_relative_corner_stops_at_its_largest_radius() {
    let square = |side: f64, at: f64| LiveShape::Rectangle {
        w: side,
        h: side,
        radii: [0.0; 4],
        kinds: Default::default(),
        radii_relative: true,
        xf: Affine::translate((at, at)),
    };
    let (large, small) = (square(200.0, 20.0), square(120.0, 300.0));
    let small_max = path_corners_max(&small, 0);
    let (mut d, big) = doc_with(large.to_path(), Some(large));
    let little = d.alloc_id();
    let mut n = Node::path(little, small.to_path(), Appearance::default_art());
    if let NodeKind::Path { live: slot, .. } = &mut n.kind {
        *slot = Some(Box::new(small));
    }
    d.insert(Some(d.layers[0].id), 0, n).unwrap();
    // The larger square's bottom-right corner and the smaller one's top-left corner are picked.
    let mut s = selected(big);
    s.add(little);
    s.anchors.insert(big, [(0, 2)].into());
    s.anchors.insert(little, [(0, 0)].into());
    let p = paint();
    let cx = cx(&d, &s, &p);
    let mut t = crate::create("directSelection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 210.0, 210.0));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, -300.0, -300.0));
    assert!(radius(&a[1]) > small_max, "the drag goes past the smaller corner's largest radius");
    let red = t
        .overlays(&cx)
        .into_iter()
        .find_map(|o| match o {
            Overlay::Path { path, color, .. } if color == crate::builder::HIGHLIGHT_RED => Some(path),
            _ => None,
        })
        .expect("the limit shows");
    // The smaller square's cut ends at its largest radius along its sides, and no farther.
    let on_small: Vec<Point> = red.elements().iter().filter_map(|e| e.end_point()).filter(|p| p.x >= 300.0 - 1e-9 && p.y >= 300.0 - 1e-9).collect();
    assert!(!on_small.is_empty(), "the smaller corner is at its limit");
    assert!(on_small.iter().all(|p| p.x <= 300.0 + small_max + 1e-6 && p.y <= 300.0 + small_max + 1e-6), "{on_small:?}");
    assert!(on_small.iter().any(|p| p.x >= 300.0 + small_max - 1e-6), "the cut reaches the largest radius: {on_small:?}");
    assert!(on_small.iter().any(|p| p.y >= 300.0 + small_max - 1e-6), "the cut reaches the largest radius: {on_small:?}");
}

/// The largest radius corner `index` of a live shape's uncut outline draws on its own.
fn path_corners_max(live: &LiveShape, index: usize) -> f64 {
    let LiveShape::Rectangle { w, h, .. } = live else { panic!("not a rectangle: {live:?}") };
    let base = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, *w, *h));
    craft_geom::corners::path_corners(&base).into_iter().find(|c| c.index == index).map(|c| c.max_radius()).unwrap_or(0.0)
}

#[test]
fn alt_click_cycles_the_kind_and_double_click_opens_the_dialog() {
    let (d, id) = live_rect(10.0, Affine::translate((100.0, 100.0)));
    let p = paint();
    let alt = Mods { alt: true, ..Mods::default() };
    let whole = selected(id);
    let mut part = selected(id);
    part.anchors.insert(id, [(0, 0), (0, 7)].into());
    for (s, extra) in [(&whole, json!({})), (&part, json!({"corners": [0]}))] {
        let cx = cx(&d, s, &p);
        let mut want = json!({"id": id.0, "kind": "invertedRound"});
        want.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        for tool in ["selection", "directSelection"] {
            let mut t = crate::create(tool);
            assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 110.0, 110.0).with_mods(alt)).is_empty());
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 110.0, 110.0).with_mods(alt));
            assert_eq!(a, vec![Action::Exec("object.setLiveShape".into(), want.clone())], "{tool}");
        }
    }
    // With Direct Selection, a double-click on a widget opens Corners for the shown corners;
    // elsewhere it doesn't.
    let cx1 = cx(&d, &part, &p);
    let a = crate::create("directSelection").pointer(&cx1, &PointerEvent::new(PointerKind::DoubleClick, 110.0, 110.0));
    assert_eq!(a, vec![Action::Dialog(DIALOG.into(), json!({"id": id.0, "corners": [0]}))]);
    let cx2 = cx(&d, &whole, &p);
    let a = crate::create("directSelection").pointer(&cx2, &PointerEvent::new(PointerKind::DoubleClick, 190.0, 110.0));
    assert_eq!(a, vec![Action::Dialog(DIALOG.into(), json!({"id": id.0, "corners": [0, 1, 2, 3]}))]);
    // With the Selection tool, it shows the Transform panel instead, on any of the widgets.
    for at in [(110.0, 110.0), (190.0, 110.0), (190.0, 190.0), (110.0, 190.0)] {
        let a = crate::create("selection").pointer(&cx2, &PointerEvent::new(PointerKind::DoubleClick, at.0, at.1));
        assert_eq!(a, vec![Action::Panel("transform".into())], "{at:?}");
    }
    // With the shape widgets hidden, the same double-click isolates the shape, as off the widgets.
    let mut hidden = cx(&d, &whole, &p);
    hidden.shape_widgets = false;
    let a = crate::create("selection").pointer(&hidden, &PointerEvent::new(PointerKind::DoubleClick, 190.0, 110.0));
    assert_eq!(a, vec![Action::Exec("object.isolate".into(), json!({"id": id.0}))]);
    // Off the widgets, the Selection tool's double-click isolates the shape (Double Click To
    // Isolate) instead.
    let a = crate::create("selection").pointer(&cx2, &PointerEvent::new(PointerKind::DoubleClick, 150.0, 150.0));
    assert_eq!(a, vec![Action::Exec("object.isolate".into(), json!({"id": id.0}))]);
}

/// Hide Corner Widget for angles greater than (#394): a rectangle's right angles hide below
/// 90°; sheared, only its acute corners keep their widgets.
#[test]
fn corners_wider_than_the_preference_hide_their_widgets() {
    let (d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let w = CornerWidgets::of(&d, &selected(id), 1.0, false).unwrap();
    assert_eq!(w.clone().within_angle(177.0).map(|w| w.corners()), Some(vec![0, 1, 2, 3]));
    assert_eq!(w.clone().within_angle(90.0).map(|w| w.corners()), Some(vec![0, 1, 2, 3]));
    assert!(w.within_angle(89.0).is_none());
    // Sheared by 30°: 60° at the top-left and bottom-right corners, 120° at the others.
    let shear = Affine::translate((100.0, 100.0)) * Affine::new([1.0, 0.0, 30f64.to_radians().tan(), 1.0, 0.0, 0.0]);
    let (d, id) = live_rect(0.0, shear);
    let w = CornerWidgets::of(&d, &selected(id), 1.0, false).unwrap();
    assert_eq!(w.clone().within_angle(100.0).map(|w| w.corners()), Some(vec![0, 2]));
    let s = selected(id);
    let p = paint();
    let c = ToolContext { corner_widget_max_angle: 100.0, ..cx(&d, &s, &p) };
    assert!(over_widget(&c, pts(&w)[0], false));
    assert!(!over_widget(&c, pts(&w)[1], false), "the 120° corner's widget is hidden");
}

#[test]
fn widgets_off_or_elsewhere_keep_the_tools_behaviour() {
    let (d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let s = selected(id);
    let p = paint();
    let mut c = cx(&d, &s, &p);
    assert!(over_widget(&c, Point::new(110.0, 110.0), false));
    assert!(!over_widget(&c, Point::new(150.0, 150.0), false));
    c.corner_widgets = false;
    assert!(!over_widget(&c, Point::new(110.0, 110.0), true));
    // With the widgets hidden, a drag from the same spot moves the object.
    let mut t = crate::create("selection");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, 110.0, 110.0));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 130.0, 110.0));
    assert_eq!(a[0], Action::Begin("Move".into()));
}

/// With Show Shape Widgets off, a live rectangle's widgets hide from the Selection tool and the
/// shape tools, and a drag from one moves the object; Direct Selection still shows and drags them
/// while Show Corner Widget is on.
#[test]
fn hidden_shape_widgets_leave_direct_selections_corners() {
    let (d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let s = selected(id);
    let p = paint();
    let c = ToolContext { shape_widgets: false, ..cx(&d, &s, &p) };
    let at = Point::new(110.0, 110.0);
    assert!(CornerWidgets::for_tool(&c, false).is_none());
    assert!(!over_widget(&c, at, false) && double_click(&c, at, false).is_none());
    assert!(CornerWidgets::for_tool(&c, true).is_some_and(|w| w.visible().count() == 4));
    assert!(over_widget(&c, at, true));
    let mut t = crate::create("selection");
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    assert_eq!(t.pointer(&c, &PointerEvent::new(PointerKind::Drag, 130.0, 110.0))[0], Action::Begin("Move".into()));
    // Show Corner Widget off hides Direct Selection's too.
    let off = ToolContext { corner_widgets: false, ..c };
    assert!(CornerWidgets::for_tool(&off, true).is_none());
}

/// #511: Direct Selection shows a widget in each of a star's ten corners (the Selection tool
/// none: a star isn't a live shape); dragging a tip's inward rounds them all as one step.
#[test]
fn a_star_shows_widgets_in_every_corner_with_direct_selection() {
    let (d, id) = star();
    let s = selected(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    assert!(CornerWidgets::for_tool(&cx, false).is_none());
    let w = CornerWidgets::for_tool(&cx, true).expect("widgets on a plain path");
    assert_eq!(w.corners(), (0..10).collect::<Vec<_>>());
    // The top tip's widget sits 10 √2 px down its bisector.
    let tip = pts(&w)[0];
    assert!(tip.distance(Point::new(200.0, 140.0 + 10.0 * 2f64.sqrt())) < 1e-9, "{tip:?}");
    let mut t = crate::create("directSelection");
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, tip.x, tip.y)).is_empty());
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, tip.x, tip.y + 10.0));
    assert_eq!(a[0], Action::Begin("Corner Radius".into()));
    // The widget follows the arc's centre: r / sin(angle / 2) along the bisector.
    let c = craft_geom::corners::path_corners(&star_path(&d, id))[0];
    let want = 10.0 * (c.angle_deg() / 2.0).to_radians().sin();
    assert!((radius(&a[1]) - want).abs() < 1e-9, "{a:?} want {want}");
    assert!(matches!(&a[1], Action::Preview(_, v) if v["id"] == id.0 && v.get("corners").is_none()), "every corner: {a:?}");
    // The Selection tool drags the star instead.
    let mut t = crate::create("selection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, tip.x, tip.y));
    assert_eq!(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, tip.x, tip.y + 10.0))[0], Action::Begin("Move".into()));
}

fn star_path(d: &Document, id: NodeId) -> PathData {
    let Some(NodeKind::Path { path, .. }) = d.node(id).map(|n| &n.kind) else { panic!("not a path") };
    path.clone()
}

/// #511: a Direct-Selected anchor of the star picks its corner's widget alone, and the
/// preference hides the star's wide inner corners (about 125°) below their angle.
#[test]
fn star_corners_follow_the_anchors_and_the_angle_preference() {
    let (d, id) = star();
    let mut s = selected(id);
    s.anchors.insert(id, [(0, 3)].into());
    let p = paint();
    let c = cx(&d, &s, &p);
    let w = CornerWidgets::for_tool(&c, true).unwrap();
    assert_eq!(w.picked(), [3]);
    let mut t = crate::create("directSelection");
    let at = pts(&w)[3];
    t.pointer(&c, &PointerEvent::new(PointerKind::Down, at.x, at.y));
    let a = t.pointer(&c, &PointerEvent::new(PointerKind::Drag, at.x + 20.0, at.y + 20.0));
    assert!(matches!(&a[1], Action::Preview(_, v) if v["corners"] == json!([3])), "{a:?}");
    // Corners wider than 90° hide: the five tips keep theirs.
    let whole = selected(id);
    let c = ToolContext { corner_widget_max_angle: 90.0, ..cx(&d, &whole, &p) };
    let w = CornerWidgets::for_tool(&c, true).unwrap();
    assert_eq!(w.corners(), [0, 2, 4, 6, 8]);
    assert_eq!(w.command("radius", json!(4.0))["corners"], json!([0, 2, 4, 6, 8]));
}

/// A live polygon shows its widgets to the Selection tool too; past every corner's limit the
/// cuts outline in red.
#[test]
fn a_live_polygon_rounds_with_either_tool() {
    let live =
        LiveShape::Polygon { radius: 80.0, sides: 6, xf: Affine::translate((200.0, 200.0)), radii: vec![], kinds: vec![], radii_relative: false };
    let (d, id) = doc_with(live.to_path(), Some(live));
    let s = selected(id);
    let p = paint();
    let cx = cx(&d, &s, &p);
    for any_path in [false, true] {
        assert_eq!(CornerWidgets::for_tool(&cx, any_path).unwrap().corners().len(), 6);
    }
    let tip = pts(&CornerWidgets::for_tool(&cx, false).unwrap())[0];
    let mut t = crate::create("selection");
    t.pointer(&cx, &PointerEvent::new(PointerKind::Down, tip.x, tip.y));
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 200.0, 300.0));
    // A hexagon's 120° corners stop where their cuts meet: 40 · tan 60°.
    assert!((radius(&a[1]) - 40.0 * 3f64.sqrt()).abs() < 1e-9, "{a:?}");
    let red = t
        .overlays(&cx)
        .into_iter()
        .any(|o| matches!(o, Overlay::Path { color, path, .. } if color == crate::builder::HIGHLIGHT_RED && path.elements().len() == 12));
    assert!(red, "six arcs at the limit");
}

/// A rounded polygon corner whose tangent points stay within half of each side keeps its widget
/// at the arc center, where a press starts a radius drag.
#[test]
fn a_large_round_on_a_polygon_keeps_its_widget_at_the_arcs_center() {
    use craft_geom::ParamCurve;
    let live =
        LiveShape::Polygon { radius: 80.0, sides: 6, xf: Affine::translate((200.0, 200.0)), radii: vec![], kinds: vec![], radii_relative: false };
    let (mut d, id) = doc_with(live.to_path(), Some(live));
    if let Some(NodeKind::Path { path, live, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
        vectorcraft_doc::corners::set_corners(path, live, &[1].into(), Some(50.0), None);
    }
    let s = selected(id);
    let w = CornerWidgets::of(&d, &s, 1.0, true).unwrap();
    let at = pts(&w)[1];
    let (_, cut) = w.hovered_cut(&d, at, 0.5).unwrap();
    let arc: Vec<Point> = cut.segments().flat_map(|seg| [seg.eval(0.0), seg.eval(0.5), seg.eval(1.0)]).collect();
    assert_eq!(arc.len(), 3, "one arc");
    for p in arc {
        assert!((p.distance(at) - 50.0).abs() < 0.1, "{p:?} is the radius from the widget at {at:?}");
    }
    let p = paint();
    let mut t = crate::create("directSelection");
    let cx = cx(&d, &s, &p);
    assert!(t.pointer(&cx, &PointerEvent::new(PointerKind::Down, at.x, at.y)).is_empty());
    let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, at.x - 6.0, at.y + 6.0));
    assert_eq!(a[0], Action::Begin("Corner Radius".into()), "the press is on the widget");
}

/// On a hexagon rounded until every arc has the same center, the widgets stay apart, so each one can be picked and
/// dragged.
#[test]
fn fully_rounded_polygon_corner_widgets_can_be_picked_and_dragged_individually() {
    let center = Point::new(200.0, 200.0);
    let live = LiveShape::Polygon {
        radius: 80.0,
        sides: 6,
        xf: Affine::translate(center.to_vec2()),
        radii: vec![1.0; 6],
        kinds: vec![],
        radii_relative: true,
    };
    let (d, id) = doc_with(live.to_path(), Some(live));
    let whole = selected(id);
    let p = paint();
    let whole_cx = cx(&d, &whole, &p);
    let widgets = CornerWidgets::for_tool(&whole_cx, true).unwrap();
    let points = pts(&widgets);
    assert_eq!(points.len(), 6);
    let reach = whole_cx.tol(HIT_REACH_PX);
    for (i, at) in points.iter().enumerate() {
        for other in &points[i + 1..] {
            assert!(at.distance(*other) >= reach, "widgets at {at:?} and {other:?} are closer than the hit reach");
        }
    }
    for at in [points[0], points[3]] {
        let mut tool = crate::create("directSelection");
        assert!(tool.pointer(&whole_cx, &PointerEvent::new(PointerKind::Down, at.x, at.y)).is_empty());
        let end = at + (at - center).normalize() * (2.0 * reach);
        let actions = tool.pointer(&whole_cx, &PointerEvent::new(PointerKind::Drag, end.x, end.y));
        assert_eq!(actions.first(), Some(&Action::Begin("Corner Radius".into())));
    }

    let lc = LiveCorners::of(d.node(id).unwrap()).unwrap();
    let mut partial = selected(id);
    partial.anchors.insert(id, lc.anchors_of(&[0].into()));
    let partial_cx = cx(&d, &partial, &p);
    let widgets = CornerWidgets::for_tool(&partial_cx, true).unwrap();
    assert_eq!(widgets.picked(), [0]);
    for corner in [1, 3] {
        let (at, picked) =
            widgets.visible_on().zip(widgets.corners()).find_map(|((_, at, picked), k)| (k == corner).then_some((at, picked))).unwrap();
        assert!(!picked);
        let mut tool = crate::create("directSelection");
        let down = PointerEvent::new(PointerKind::Down, at.x, at.y);
        assert!(tool.pointer(&partial_cx, &down).is_empty());
        let actions = tool.pointer(&partial_cx, &PointerEvent::new(PointerKind::Up, at.x, at.y));
        let anchors: Vec<_> = lc.anchors_of(&[corner].into()).into_iter().collect();
        assert_eq!(actions, vec![Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": anchors, "mode": "set"}))]);

        assert!(tool.pointer(&partial_cx, &down).is_empty());
        let end = at + (at - center).normalize() * (2.0 * reach);
        let actions = tool.pointer(&partial_cx, &PointerEvent::new(PointerKind::Drag, end.x, end.y));
        assert_eq!(actions.first(), Some(&Action::Begin("Corner Radius".into())));
        assert!(radius(&actions[1]) < lc.drawn_radius(corner));
        assert!(matches!(&actions[1], Action::Preview(_, v) if v["id"] == id.0 && v["corners"] == json!([corner])), "{actions:?}");
    }
}

/// Rounding all six corners together moves each widget inward smoothly and leaves room to press it at the limit.
#[test]
fn a_hexagon_corner_widget_moves_continuously_as_the_corners_round() {
    let center = Point::new(200.0, 200.0);
    let zoom = 1.0;
    let widget = |fraction| {
        let live = LiveShape::Polygon {
            radius: 80.0,
            sides: 6,
            xf: Affine::translate(center.to_vec2()),
            radii: vec![fraction; 6],
            kinds: vec![],
            radii_relative: true,
        };
        let (d, id) = doc_with(live.to_path(), Some(live));
        let widgets = CornerWidgets::of(&d, &selected(id), zoom, true).unwrap();
        *widgets.widget(0, 0).unwrap()
    };
    let first = widget(0.0);
    let vertex = first.geometry.xf * first.geometry.vertex;
    let mut previous = first.at;
    let mut previous_arc = vertex;
    let tolerance = 1e-6;
    let steps = 100;
    for i in 1..=steps {
        let fraction = f64::from(i) / f64::from(steps);
        // The arc center follows the bisector from the vertex to the hexagon's center.
        let arc = vertex + (center - vertex) * fraction;
        let at = widget(fraction).at;
        assert!(at.distance(vertex) + tolerance >= previous.distance(vertex), "the widget moved toward the vertex at {fraction}");
        assert!(at.distance(previous) <= arc.distance(previous_arc) + tolerance, "the widget moved farther than the arc center at {fraction}");
        previous = at;
        previous_arc = arc;
    }
    assert!(previous.distance(vertex) > first.at.distance(vertex), "rounding the hexagon moved the widget away from its vertex");
    assert!(previous.distance(center) >= HIT_REACH_PX / zoom, "at full rounding the widget is within hit reach of the hexagon's center");
}

/// A pen path's corners show widgets, curved ones too (#1144); its ends don't.
#[test]
fn a_pen_path_shows_widgets_on_its_corners_only() {
    let mut sp = craft_geom::SubPath::polyline(
        &[Point::new(100.0, 100.0), Point::new(300.0, 100.0), Point::new(300.0, 300.0), Point::new(100.0, 300.0)],
        false,
    );
    sp.anchors[2].h_out = Point::new(250.0, 350.0);
    let (d, id) = doc_with(PathData::single(sp), None);
    let s = selected(id);
    let p = paint();
    let w = CornerWidgets::for_tool(&cx(&d, &s, &p), true).unwrap();
    assert_eq!(w.corners(), [1, 2]);
    assert_eq!(pts(&w)[0], Point::new(290.0, 110.0));
}

/// The bounds of the cut `w` gives for the pointer at `at`, rounded to 1e-6.
fn hovered_bounds(w: &CornerWidgets, d: &Document, at: Point) -> Option<(NodeId, [f64; 4])> {
    let (id, cut) = w.hovered_cut(d, at, 5.0)?;
    let b = craft_geom::Shape::bounding_box(&cut);
    Some((id, [b.x0, b.y0, b.x1, b.y1].map(|v| (v * 1e6).round() / 1e6)))
}

/// #1232: the pointer within a press's reach of a widget gives the cut of the corner that widget
/// controls, for each corner of a rounded rectangle, the first one included; nothing away from
/// the widgets.
#[test]
fn a_widget_under_the_pointer_gives_its_corners_cut() {
    let (d, id) = live_rect(20.0, Affine::translate((100.0, 100.0)));
    let w = CornerWidgets::of(&d, &selected(id), 1.0, false).unwrap();
    assert_eq!(pts(&w), [Point::new(120.0, 120.0), Point::new(180.0, 120.0), Point::new(180.0, 180.0), Point::new(120.0, 180.0)]);
    let cuts = [[100.0, 100.0, 120.0, 120.0], [180.0, 100.0, 200.0, 120.0], [180.0, 180.0, 200.0, 200.0], [100.0, 180.0, 120.0, 200.0]];
    for (at, cut) in pts(&w).into_iter().zip(cuts) {
        assert_eq!(hovered_bounds(&w, &d, at + Vec2::new(3.0, -3.0)), Some((id, cut)), "{at:?}");
    }
    assert_eq!(hovered_bounds(&w, &d, Point::new(127.0, 120.0)), None, "past a press's reach");
    assert_eq!(hovered_bounds(&w, &d, Point::new(150.0, 150.0)), None);
}

/// #1232: a square corner has no cut to give, and a plain path cut in one corner gives that
/// corner's cut from its own widget, with the corners Direct Selection shows, for each corner
/// kind.
#[test]
fn a_square_corner_gives_no_cut_and_a_plain_paths_corner_gives_its_own() {
    let (d, id) = live_rect(0.0, Affine::translate((100.0, 100.0)));
    let w = CornerWidgets::of(&d, &selected(id), 1.0, false).unwrap();
    assert_eq!(hovered_bounds(&w, &d, Point::new(110.0, 110.0)), None);
    for kind in [CornerKind::Round, CornerKind::InvertedRound, CornerKind::Chamfer] {
        let (mut d, id) = doc_with_rect();
        if let Some(NodeKind::Path { path, live, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
            vectorcraft_doc::corners::set_corners(path, live, &[2].into(), Some(30.0), Some(kind));
        }
        let w = CornerWidgets::of(&d, &selected(id), 1.0, true).unwrap();
        assert_eq!(w.corners(), [0, 1, 2, 3], "{kind:?}");
        assert_eq!(hovered_bounds(&w, &d, Point::new(110.0, 110.0)), None, "{kind:?}: the square top-left corner");
        let at = pts(&w)[2];
        assert_eq!(hovered_bounds(&w, &d, at), Some((id, [170.0, 170.0, 200.0, 200.0])), "{kind:?}");
    }
}

/// #1232: a live polygon's widget gives its corner's cut, and a widget hidden by Hide Corner
/// Widget for angles greater than gives none at its place.
#[test]
fn a_polygons_widget_gives_its_cut_and_a_hidden_widget_gives_none() {
    let live =
        LiveShape::Polygon { radius: 80.0, sides: 6, xf: Affine::translate((200.0, 200.0)), radii: vec![], kinds: vec![], radii_relative: false };
    let (mut d, id) = doc_with(live.to_path(), Some(live));
    if let Some(NodeKind::Path { path, live, .. }) = d.node_mut(id).map(|n| &mut n.kind) {
        vectorcraft_doc::corners::set_corners(path, live, &[0].into(), Some(10.0), None);
    }
    let w = CornerWidgets::of(&d, &selected(id), 1.0, false).unwrap();
    let at = pts(&w)[0];
    let (got, b) = hovered_bounds(&w, &d, at).unwrap();
    assert_eq!(got, id);
    // The arc of a 10 pt radius at a 120° corner spans 10 pt between its ends.
    let (wide, high) = (b[2] - b[0], b[3] - b[1]);
    assert!((wide.max(high) - 10.0).abs() < 1e-6, "{b:?}");
    let centre = Point::new((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
    assert!(centre.distance(at) < 15.0, "{b:?} {at:?}");
    // Sheared by 30°: the rectangle's 120° corners (1 and 3) hide above 100°.
    let shear = Affine::translate((100.0, 100.0)) * Affine::new([1.0, 0.0, 30f64.to_radians().tan(), 1.0, 0.0, 0.0]);
    let (d, id) = live_rect(10.0, shear);
    let all = CornerWidgets::of(&d, &selected(id), 1.0, false).unwrap();
    let shown = all.clone().within_angle(100.0).unwrap();
    assert_eq!(shown.corners(), [0, 2]);
    assert!(hovered_bounds(&shown, &d, pts(&all)[0]).is_some());
    assert!(hovered_bounds(&all, &d, pts(&all)[1]).is_some(), "shown, the 120° corner has a cut");
    assert_eq!(hovered_bounds(&shown, &d, pts(&all)[1]), None, "hidden, it gives none");
}
